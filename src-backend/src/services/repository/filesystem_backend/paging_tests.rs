//! 向来源分批取：游标怎么走、什么时候算插件出错、丢了怎么从头来；平列表拼树；仓库状态怎么拆批。

use std::{
    cell::RefCell,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

use serde_json::{json, Value};

use super::*;

const METHOD: &str = "filesystem.listFiles";

/// 照剧本一次次答复的插件，记下每次请求的游标。
struct Script {
    answers: RefCell<Vec<Result<Value, String>>>,
    cursors: RefCell<Vec<Value>>,
}

fn path_of(entry: &Value) -> Option<&str> {
    entry["path"].as_str()
}

impl Script {
    fn new(answers: Vec<Result<Value, String>>) -> Self {
        Self {
            answers: RefCell::new(answers),
            cursors: RefCell::default(),
        }
    }

    fn list(&self, stop: &dyn CancellationCheck) -> Result<Listed<Value>, String> {
        let request = json!({ "repoRoot": "/来源" });
        list(
            "momobako.test",
            METHOD,
            &request,
            stop,
            path_of,
            |request| {
                assert_eq!(request["repoRoot"], "/来源");
                assert_eq!(request["page"]["maxBytes"], PAGE_BYTES);
                let cursor = request["page"]["cursor"].clone();
                self.cursors.borrow_mut().push(cursor);
                self.answers.borrow_mut().remove(0)
            },
        )
    }

    fn paths(&self) -> Result<Vec<String>, String> {
        let Listed::Pages(entries) = self.list(&NeverCancelled)? else {
            panic!("应当是分批的");
        };
        let path = |entry: &Value| entry["path"].as_str().unwrap_or_default().to_string();
        Ok(entries.iter().map(path).collect())
    }
}

fn page(paths: &[&str], next: Option<&str>) -> Result<Value, String> {
    let entries = paths.iter().map(|path| json!({ "path": path }));
    let mut page = json!({ "entries": entries.collect::<Vec<_>>() });
    if let Some(next) = next {
        page["nextCursor"] = json!(next);
    }
    Ok(page)
}

#[test]
fn batches_are_joined_in_order_and_repeats_are_dropped() {
    let script = Script::new(vec![
        page(&["a", "b"], Some("一")),
        page(&["b", "c"], Some("二")),
        page(&["d"], None),
    ]);
    let paths = script.paths().expect("收齐");
    assert_eq!(paths, ["a", "b", "c", "d"]);
    assert_eq!(
        script.cursors.take(),
        [Value::Null, json!("一"), json!("二")]
    );
}

/// 不认识 `page` 的旧插件整份交回，原样收下。
#[test]
fn an_old_plugin_that_answers_whole_is_taken_as_it_is() {
    for whole in [
        json!([{ "path": "a" }, { "path": "a" }]),
        json!({ "tagGroups": [] }),
    ] {
        let script = Script::new(vec![Ok(whole.clone())]);
        match script.list(&NeverCancelled).expect("收下") {
            Listed::Whole(answer) => assert_eq!(answer, whole),
            Listed::Pages(_) => panic!("没有分批"),
        }
    }
}

#[test]
fn a_plugin_that_never_gets_anywhere_is_an_error() {
    for (answers, reason) in [
        (
            vec![page(&["a"], Some("一")), page(&["b"], Some("一"))],
            "没有前进",
        ),
        (
            vec![page(&["a"], Some("一")), page(&["a"], Some("二"))],
            "没有新内容",
        ),
        (vec![page(&[], Some("一"))], "没有新内容"),
        (
            vec![page(&["a"], Some("一")), Ok(json!([]))],
            "不是分批的答复",
        ),
    ] {
        let error = Script::new(answers).paths().expect_err("接不下去");
        assert!(error.contains(reason) && error.contains(METHOD), "{error}");
    }
    let count = std::cell::Cell::new(0);
    let endless = list(
        "momobako.test",
        METHOD,
        &json!({}),
        &NeverCancelled,
        path_of,
        |_| {
            count.set(count.get() + 1);
            page(&[&count.get().to_string()], Some(&count.get().to_string()))
        },
    );
    assert!(endless.is_err_and(|error| error.contains("批数太多")));
    assert_eq!(count.get(), MAX_PAGES);
}

/// 哪一批失败了，前面收到的都不算；两批之间可以取消。
#[test]
fn nothing_is_handed_over_before_the_last_batch() {
    let script = Script::new(vec![page(&["a"], Some("一")), Err("断了".into())]);
    assert_eq!(script.paths(), Err("断了".to_string()));

    struct After(AtomicUsize);
    impl CancellationCheck for After {
        fn is_cancelled(&self) -> bool {
            self.0.fetch_add(1, Ordering::Relaxed) > 0
        }
    }
    let script = Script::new(vec![page(&["a"], Some("一")), page(&["b"], None)]);
    let stopped = script.list(&After(AtomicUsize::new(0)));
    assert_eq!(stopped.err().as_deref(), Some(CANCELLED));
    assert_eq!(script.cursors.borrow().len(), 1);
}

#[test]
fn a_lost_listing_starts_over_a_few_times_only() {
    let tries = std::cell::Cell::new(0);
    let run = |lost: usize, error: &str| {
        tries.set(0);
        from_the_start(|| {
            tries.set(tries.get() + 1);
            if tries.get() > lost {
                Ok(tries.get())
            } else {
                Err(error.to_string())
            }
        })
    };
    let gone = format!("{PAGE_LOST}：不在了");
    assert_eq!(run(2, &gone), Ok(3));
    assert_eq!(run(9, &gone), Err(gone.clone()));
    assert_eq!(tries.get(), sync_run::MAX_ROUNDS);
    assert!(run(1, "别的错").is_err());
    assert_eq!(tries.get(), 1);
}

/// 两处同时要同一份时轮流取，要别的不用等；等的时候可以取消。
#[test]
fn the_same_listing_is_read_by_one_at_a_time() {
    let turn = Turn::take("同一份".into(), &NeverCancelled).expect("先来的");
    drop(Turn::take("别的".into(), &NeverCancelled).expect("不用等"));
    struct Stopped;
    impl CancellationCheck for Stopped {
        fn is_cancelled(&self) -> bool {
            true
        }
    }
    std::thread::scope(|scope| {
        let stopped = scope.spawn(|| Turn::take("同一份".into(), &Stopped).is_err());
        assert!(stopped.join().expect("不等了"));
    });
    // 同一个线程里又要同一份，不会等自己，也不会替外面的那次让出位置。
    drop(Turn::take("同一份".into(), &NeverCancelled).expect("里面那次"));
    assert!(BUSY.lock().expect("锁").contains_key("同一份"));
    let released = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| {
            let _turn = Turn::take("同一份".into(), &NeverCancelled).expect("轮到了");
            assert!(released.load(Ordering::SeqCst));
        });
        std::thread::sleep(Duration::from_millis(50));
        released.store(true, Ordering::SeqCst);
        drop(turn);
        waiting.join().expect("等到了");
    });
}

fn node(path: &str) -> FileTreeNode {
    FileTreeNode {
        path: path.into(),
        label: path.rsplit('/').next().unwrap_or_default().into(),
        file_count: 0,
        children: Vec::new(),
    }
}

#[test]
fn a_flat_tree_is_put_back_together_in_order() {
    let flat = ["乙", "乙/2", "乙/2/x", "乙/1", "甲"].map(node).to_vec();
    let tree = tree_from_flat(flat).expect("拼得起来");
    let shape = |nodes: &[FileTreeNode]| {
        nodes
            .iter()
            .map(|node| node.label.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(shape(&tree), ["乙", "甲"]);
    assert_eq!(shape(&tree[0].children), ["2", "1"]);
    assert_eq!(shape(&tree[0].children[0].children), ["x"]);

    let mut path = String::from("0");
    let mut deep = vec![node(&path)];
    for level in 1..200 {
        path = format!("{path}/{level}");
        deep.push(node(&path));
    }
    let mut tree = tree_from_flat(deep).expect("多深都行");
    let mut levels = 0;
    while let Some(node) = tree.pop() {
        (levels, tree) = (levels + 1, node.children);
    }
    assert_eq!(levels, 200);
}

#[test]
fn a_folder_without_its_parent_is_an_error() {
    let error = tree_from_flat(vec![node("a"), node("b/c")]).expect_err("上级没列");
    assert!(error.contains("b/c"), "{error}");
    assert!(
        tree_from_flat(vec![node("a/b"), node("a")]).is_err(),
        "上级要在前面"
    );
}

#[test]
fn a_state_is_split_by_bytes_and_items_and_comes_back_whole() {
    let small = json!({
        "directoryMetadataByPath": { "a": { "protected": true } },
        "quickAccess": [], "tagGroups": [{ "name": "二" }, { "name": "一" }],
    });
    let parts = state_parts(&small).expect("拆得开");
    assert_eq!(parts.len(), 1);
    let back = gather_state(parts.into_iter().flatten().collect());
    let mut back = back.expect("拼得回");
    // 空的列表不出现，读回来就是空的。
    back["quickAccess"] = json!([]);
    assert_eq!(back, small);
    assert_eq!(
        state_parts(&json!({ "tagGroups": [] })).map(|parts| parts.len()),
        Some(1)
    );

    let text = "a".repeat(1000);
    let many = json!({ "tagGroups": vec![json!({ "name": text }); 5000] });
    let parts = state_parts(&many).expect("拆得开");
    assert_eq!(parts.len(), 3);
    for part in &parts {
        assert!(serde_json::to_vec(part).expect("编码").len() < PAGE_BYTES + 200_000);
    }
    let back = gather_state(parts.into_iter().flatten().collect());
    assert_eq!(back, Ok(many));
    let many = json!({ "tagGroups": vec![json!(1); PAGE_ITEMS + 1] });
    assert_eq!(state_parts(&many).map(|parts| parts.len()), Some(2));

    let one = json!({ "tagGroups": [{ "name": "a".repeat(5 * 1024 * 1024) }] });
    assert!(state_parts(&one).is_none(), "有一条自己就装不下");
}

/// 同一个列表里有的带键、有的不带：哪种先来都报错，不崩，也不悄悄少几条。
#[test]
fn a_state_list_with_mixed_keys_is_an_error() {
    let plain = json!({ "list": "tagGroups", "value": 1 });
    let keyed = json!({ "list": "tagGroups", "key": "甲", "value": 2 });
    for mixed in [json!([plain, keyed]), json!([keyed, plain])] {
        let entries = serde_json::from_value(mixed).expect("条目");
        let error = gather_state(entries).expect_err("混着的");
        assert!(error.contains("tagGroups"), "{error}");
    }
}
