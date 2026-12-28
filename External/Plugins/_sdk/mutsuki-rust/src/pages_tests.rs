//! 分批的边界：切在哪里、游标什么时候失效、装不下的怎么报。留着的列表是全进程共用的，份数又有限，
//! 用到的测试轮流来。

use serde::Serialize;
use serde_json::{json, Value};

use super::*;

static TURN: Mutex<()> = Mutex::new(());

fn my_turn() -> std::sync::MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Serialize)]
struct Item {
    path: String,
    note: String,
}

fn items(count: usize, note: usize) -> Vec<Item> {
    let item = |at| Item {
        path: format!("文件夹/{at}.png"),
        note: "a".repeat(note),
    };
    (0..count).map(item).collect()
}

fn page(root: &str, cursor: Option<&Value>, max_bytes: usize, limit: usize) -> Page {
    let mut page = json!({ "maxBytes": max_bytes, "limit": limit });
    if let Some(cursor) = cursor {
        page["cursor"] = cursor.clone();
    }
    let payload = json!({ "repoRoot": root, "page": page });
    Page::of("filesystem.listFiles", &payload)
        .expect("page 看得懂")
        .expect("请求写了 page")
}

fn nobody_lists() -> Result<Vec<Item>, String> {
    panic!("后面的批不该再列一遍")
}

/// 一批批取到完，交回每批的路径。
fn take_all(root: &str, list: Vec<Item>, max_bytes: usize, limit: usize) -> Vec<Vec<String>> {
    let mut answer = page(root, None, max_bytes, limit)
        .answer(|| Ok(list))
        .expect("第一批");
    let mut batches = Vec::new();
    loop {
        let entries = answer["entries"].as_array().expect("有 entries").iter();
        let path = |entry: &Value| entry["path"].as_str().unwrap_or_default().to_string();
        batches.push(entries.map(path).collect::<Vec<_>>());
        let Some(cursor) = answer.get("nextCursor").cloned() else {
            return batches;
        };
        answer = page(root, Some(&cursor), max_bytes, limit)
            .answer(nobody_lists)
            .expect("下一批");
    }
}

#[test]
fn a_request_without_a_page_is_answered_whole() {
    let none = |payload: Value| Page::of("filesystem.listFiles", &payload).expect("看得懂");
    assert!(none(json!({ "repoRoot": "/a" })).is_none());
    assert!(none(json!({ "repoRoot": "/a", "page": null })).is_none());
}

#[test]
fn every_item_comes_once_in_order_and_each_batch_stays_within_its_bytes() {
    let _turn = my_turn();
    let one = wire::item_size(&items(1, 100)[0]).expect("量得出");
    for (count, max_bytes, limit, expected) in [
        (0, 10_000, 10, vec![0]),
        (10, usize::MAX, 10, vec![10]),
        (10, usize::MAX, 9, vec![9, 1]),
        (4, one * 2, 100, vec![2, 2]),
        (4, one * 2 - 1, 100, vec![1, 1, 1, 1]),
        (4, one * 3, 100, vec![3, 1]),
        (3, 1, 100, vec![1, 1, 1]),
    ] {
        let root = format!("/cuts/{count}/{max_bytes}/{limit}");
        let batches = take_all(&root, items(count, 100), max_bytes, limit);
        let sizes = batches.iter().map(Vec::len).collect::<Vec<_>>();
        assert_eq!(sizes, expected, "{root}");
        let wanted = items(count, 0).into_iter().map(|item| item.path);
        assert_eq!(batches.concat(), wanted.collect::<Vec<_>>());
    }
}

#[test]
fn a_batch_as_big_as_the_host_may_ask_for_still_fits_the_wire() {
    let _turn = my_turn();
    let batch = page("/most", None, usize::MAX, usize::MAX)
        .answer(|| Ok(items(200_000, 0)))
        .expect("第一批");
    let sent = batch["entries"].as_array().map(Vec::len);
    assert!(sent > Some(10_000) && sent <= Some(MAX_PAGE_ITEMS));
    assert!(wire::item_size(&batch).is_ok());
}

#[test]
fn an_item_that_can_never_be_sent_is_named() {
    let _turn = my_turn();
    let mut list = items(3, 10);
    list[1].note = "a".repeat(5 * 1024 * 1024);
    // 装第一批时就看得到，不用等到轮到它。
    let error = page("/big", None, usize::MAX, 10)
        .answer(|| Ok(list))
        .expect_err("第二项装不下");
    assert!(
        error.contains("文件夹/1.png") && error.contains("字节"),
        "{error}"
    );

    let mut deep = json!(1);
    for _ in 0..60 {
        deep = json!([deep]);
    }
    let deep = vec![json!({ "path": "深", "value": deep })];
    let error = page("/deep", None, 1000, 10)
        .answer(|| Ok(deep))
        .expect_err("太深");
    assert!(
        error.contains("「深」") && error.contains("64 层"),
        "{error}"
    );
}

#[test]
fn a_cursor_is_lost_when_its_listing_is() {
    let _turn = my_turn();
    let lost = |root: &str, cursor: &Value| {
        let error = page(root, Some(cursor), 1, 1).answer(nobody_lists);
        let error = error.expect_err("游标失效");
        assert!(error.starts_with(PAGE_LOST), "{error}");
    };
    let start = |root: &str| {
        let answer = page(root, None, 1, 1).answer(|| Ok(items(3, 0)));
        answer.expect("第一批")["nextCursor"].clone()
    };
    // 认不出来的、换了参数的、同一个请求又从头开始的。
    let cursor = start("/lost");
    lost("/lost", &json!("别的进程-1:2"));
    lost("/lost", &json!("没有位置"));
    lost("/another", &cursor);
    let again = start("/lost");
    lost("/lost", &cursor);
    // 交完了的。
    let next = page("/lost", Some(&again), usize::MAX, 10).answer(nobody_lists);
    assert!(next.expect("剩下的")["nextCursor"].is_null());
    lost("/lost", &again);
}

/// 八处轮着取各自的列表，谁也不挤掉谁。
#[test]
fn eight_listings_can_be_taken_side_by_side() {
    let _turn = my_turn();
    kept().clear();
    let start = |at: usize| page(&format!("/side-{at}"), None, 1, 1).answer(|| Ok(items(3, 0)));
    let mut cursors = (0..8)
        .map(|at| start(at).expect("第一批")["nextCursor"].clone())
        .collect::<Vec<_>>();
    for _ in 0..2 {
        for (at, cursor) in cursors.iter_mut().enumerate() {
            let next = page(&format!("/side-{at}"), Some(cursor), 1, 1).answer(nobody_lists);
            *cursor = next.expect("还在")["nextCursor"].clone();
        }
    }
    assert!(cursors.iter().all(Value::is_null), "都取完了");
}

#[test]
fn directory_pages_stop_when_full_and_say_where_to_go_on() {
    let page = directory_page(items(5, 0), 10, 40).expect("一页");
    assert_eq!(page["totalEntries"], 40);
    assert!(page.get("nextOffset").is_none(), "没有少交");
    let page = directory_page(items(5, 1024 * 1024), 10, 40).expect("一页");
    assert_eq!(page["entries"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        (&page["totalEntries"], &page["nextOffset"]),
        (&json!(40), &json!(11))
    );
}

#[test]
fn a_flat_tree_lists_parents_first_and_keeps_the_order() {
    struct Node(&'static str, Vec<Node>);
    let tree = vec![
        Node(
            "a",
            vec![
                Node("a/x", vec![Node("a/x/1", vec![])]),
                Node("a/y", vec![]),
            ],
        ),
        Node("b", vec![]),
    ];
    let flat = flatten_tree(tree, |node| std::mem::take(&mut node.1));
    let paths = flat.iter().map(|node| node.0).collect::<Vec<_>>();
    assert_eq!(paths, ["a", "a/x", "a/x/1", "a/y", "b"]);
}

#[test]
fn only_a_few_listings_are_kept_and_not_for_long() {
    let _turn = my_turn();
    for at in 0..KEEP_AT_MOST + 3 {
        keep(Listing {
            id: format!("crowd-{at}"),
            subject: 0,
            touched: Instant::now(),
            items: Box::new(items(2, 0)),
        });
        assert!(kept().len() <= KEEP_AT_MOST);
        std::thread::sleep(Duration::from_millis(1));
        // 第一份一直有人取，挤掉的是别的。
        let first = kept().iter().position(|listing| listing.id == "crowd-0");
        kept()[first.expect("还在")].touched = Instant::now();
    }
    let left = kept()
        .iter()
        .map(|kept| kept.id.clone())
        .collect::<Vec<_>>();
    let newest = (4..KEEP_AT_MOST + 3).map(|at| format!("crowd-{at}"));
    let expected = std::iter::once("crowd-0".to_string()).chain(newest);
    assert_eq!(left, expected.collect::<Vec<_>>());
    let mut aside = vec![Listing {
        id: "old".into(),
        subject: 0,
        touched: Instant::now(),
        items: Box::new(items(2, 0)),
    }];
    std::thread::sleep(Duration::from_millis(5));
    drop_older(&mut aside, Duration::from_secs(60));
    assert_eq!(aside.len(), 1);
    drop_older(&mut aside, Duration::from_millis(1));
    assert!(aside.is_empty());
}
