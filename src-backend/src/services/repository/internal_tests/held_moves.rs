//! 认出整个文件夹搬走以后、写进去以前，有人在程序里或磁盘上又动了它：素材编号、标签和文件夹编号都不能丢。

use super::grouping::open;
use super::moved_files::{body, Library};
use super::*;
use serde_json::json;
use std::cell::Cell;

/// 能按内容认的、小文件、内容重复的，里层也有。
const NAMES: [&str; 6] = [
    "甲.png",
    "乙.png",
    "小.txt",
    "一样.png",
    "里/一样.png",
    "里/丙.png",
];

fn library(name: &str) -> Library {
    let content = |name: &str| match name {
        "甲.png" => body(1),
        "乙.png" => body(2),
        "里/丙.png" => body(4),
        "小.txt" => b"small".to_vec(),
        _ => body(3),
    };
    let paths = NAMES.map(|name| (format!("旧/{name}"), content(name)));
    let files = paths
        .iter()
        .map(|(path, body)| (path.as_str(), body.clone()));
    let library = Library::new(name, &files.collect::<Vec<_>>());
    let request = json!({ "repoId": library.repo_id, "path": "旧", "tags": ["规则"] });
    let request = serde_json::from_value(request).expect("request");
    library.state.set_folder_tags(request).expect("rule");
    for name in NAMES {
        tag(&library, &format!("旧/{name}"), "原来的");
    }
    library
}

fn tag(library: &Library, path: &str, tag: &str) {
    let id = library.asset(path).expect("asset");
    let mut connection = open(&library.state, &library.repo_id);
    let tx = connection.transaction().expect("tx");
    asset_store::replace_tags(&tx, &id, &[tag.to_string()]).expect("tag");
    asset_store::bump_asset_version(&tx, &id, &now_rfc3339()).expect("version");
    tx.commit().expect("commit");
}

fn tags(library: &Library, path: &str) -> Vec<String> {
    open(&library.state, &library.repo_id)
        .prepare(
            "SELECT tag FROM tags JOIN assets USING (asset_id)
             WHERE path = ?1 AND status != 'deleted'",
        )
        .expect("tags")
        .query_map([path], |row| row.get(0))
        .expect("tags")
        .collect::<Result<_, _>>()
        .expect("tags")
}

/// 文件夹上「收进来就加这些标签」的规则，跟着文件夹编号走。
fn rule(library: &Library, path: &str) -> Vec<String> {
    library
        .state
        .folder_tags(&library.repo_id, path)
        .expect("rule")
}

fn deleted(library: &Library) -> i64 {
    let sql = "SELECT COUNT(*) FROM assets WHERE status = 'deleted'";
    open(&library.state, &library.repo_id)
        .query_row(sql, [], |row| row.get(0))
        .expect("count")
}

/// 整库同步，每次拿写锁以前先做一件事，参数是第几次。
fn sync_while(library: &Library, meddle: impl Fn(usize)) -> SyncResult {
    sync_state_while(&library.state, library, meddle)
}

fn sync_state_while(
    state: &RepositoryState,
    library: &Library,
    meddle: impl Fn(usize),
) -> SyncResult {
    let step = Cell::new(0);
    let locked = |work: &mut dyn FnMut() -> Result<(), String>| {
        step.set(step.get() + 1);
        meddle(step.get());
        work()
    };
    let request = SyncRequest {
        repo_id: library.repo_id.clone(),
    };
    state
        .sync_repository_in_steps(request, &locked, &NeverCancelled)
        .expect("sync")
}

/// 三遍都在写搬家时拿走一个再放回来，整组一直留着。每遍三段：收拾断掉的操作、写搬家、收尾。
fn sync_held(state: &RepositoryState, library: &Library) -> SyncResult {
    let away = library.folder.with_file_name("away.png");
    let moved = library.folder.join("新/甲.png");
    let held = Cell::new(0);
    let result = sync_state_while(state, library, |step| match step % 3 {
        WRITING_MOVES => {
            fs::rename(&moved, &away).expect("away");
            held.set(held.get() + 1);
        }
        0 => fs::rename(&away, &moved).expect("back"),
        _ => {}
    });
    assert_eq!(held.get(), 3);
    result
}

/// 第二次拿写锁正是写搬家的那一段：第一次是收拾断掉的操作，整个搬走的文件夹没有旁边要记。
const WRITING_MOVES: usize = 2;

/// 途中贴了标签：不用留，这一遍就搬过去，新标签也在。
#[test]
fn tagging_while_a_folder_moves_keeps_everything() {
    for name in NAMES {
        let library = library("held-tagged");
        let ids = NAMES.map(|name| library.asset(&format!("旧/{name}")));
        let folders = ["旧", "旧/里"].map(|path| library.folder_id(path));
        library.rename("旧", "新");
        let result = sync_while(&library, |step| {
            if step == WRITING_MOVES {
                tag(&library, &format!("旧/{name}"), "刚贴的");
            }
        });
        assert_eq!((result.created_assets, result.deleted_assets), (0, 0));
        assert_eq!(NAMES.map(|name| library.asset(&format!("新/{name}"))), ids);
        assert_eq!(["新", "新/里"].map(|path| library.folder_id(path)), folders);
        assert_eq!(rule(&library, "新"), ["规则"]);
        for other in NAMES {
            let expected = if other == name {
                "刚贴的"
            } else {
                "原来的"
            };
            assert_eq!(tags(&library, &format!("新/{other}")), [expected]);
        }
        library.finish();
    }
}

/// 途中删掉了新位置上的一个：这一遍留着，下一遍其余的照样跟过去，只有删掉的那个不见了。
#[test]
fn deleting_one_while_a_folder_moves_keeps_the_rest() {
    for gone in NAMES {
        let library = library("held-deleted");
        let ids = NAMES.map(|name| library.asset(&format!("旧/{name}")));
        let folders = ["旧", "旧/里"].map(|path| library.folder_id(path));
        library.rename("旧", "新");
        let result = sync_while(&library, |step| {
            if step == WRITING_MOVES {
                fs::remove_file(library.folder.join("新").join(gone)).expect("delete");
            }
        });
        assert_eq!((result.created_assets, result.deleted_assets), (0, 1));
        for (name, id) in NAMES.iter().zip(ids) {
            let path = format!("新/{name}");
            let expected = id.filter(|_| *name != gone);
            assert_eq!(library.asset(&path), expected, "{path}，删掉 {gone}");
            assert!(*name == gone || tags(&library, &path) == ["原来的"]);
        }
        assert_eq!(["新", "新/里"].map(|path| library.folder_id(path)), folders);
        assert_eq!(rule(&library, "新"), ["规则"]);
        assert_eq!(deleted(&library), 1);
        library.finish();
    }
}

/// 三遍都碰上有人在动：什么也不标、不发编号，不算完整同步过；下一次同步认得出来。
#[test]
fn a_folder_held_in_every_round_waits_for_the_next_sync() {
    let library = library("held-always");
    let ids = NAMES.map(|name| library.asset(&format!("旧/{name}")));
    let folders = ["旧", "旧/里"].map(|path| library.folder_id(path));
    let connection = open(&library.state, &library.repo_id);
    let forget = "UPDATE repositories SET first_synced_at = NULL";
    connection.execute(forget, []).expect("forget");
    library.rename("旧", "新");
    let result = sync_held(&library.state, &library);
    assert_eq!((result.created_assets, result.deleted_assets), (0, 0));
    assert_eq!(NAMES.map(|name| library.asset(&format!("旧/{name}"))), ids);
    assert_eq!(["旧", "旧/里"].map(|path| library.folder_id(path)), folders);
    assert_eq!(
        ["新", "新/里"].map(|path| library.folder_id(path)),
        [None, None]
    );
    let key = library_of(&library.state, &library.repo_id);
    assert!(!was_synced(&connection, &key).expect("synced"));

    library.sync();
    assert_eq!(NAMES.map(|name| library.asset(&format!("新/{name}"))), ids);
    assert_eq!(["新", "新/里"].map(|path| library.folder_id(path)), folders);
    assert_eq!(rule(&library, "新"), ["规则"]);
    assert!(NAMES
        .iter()
        .all(|name| tags(&library, &format!("新/{name}")) == ["原来的"]));
    assert_eq!(deleted(&library), 0);
    assert!(was_synced(&connection, &key).expect("synced"));
    drop(connection);
    library.finish();
}

/// 移过去以后又复制回原处：原来的那个还是它，新位置上的是新来的。
#[test]
fn a_file_copied_back_is_not_moved() {
    let library = Library::new(
        "held-copied-back",
        &[("a.png", body(1)), ("b.png", body(2))],
    );
    let id = library.asset("a.png");
    tag(&library, "a.png", "原来的");
    library.rename("a.png", "去/a.png");
    sync_while(&library, |step| {
        // 旁边还有别的文件，多一段记文件夹，写搬家往后挪一段。
        if step == WRITING_MOVES + 1 {
            let copied = library.folder.join("去/a.png");
            fs::copy(copied, library.folder.join("a.png")).expect("back");
        }
    });
    assert_eq!(library.asset("a.png"), id);
    assert_eq!(tags(&library, "a.png"), ["原来的"]);
    let copy = library.asset("去/a.png");
    assert!(copy.is_some() && copy != id);
    assert_eq!(deleted(&library), 0);
    library.finish();
}

/// 三遍都留着以后监听才报来搬家：碰着它们的先不写，别的照收；下一次整库同步还认得出来。
#[test]
fn changes_reported_for_a_held_move_are_left_alone() {
    let library = library("held-reported");
    let ids = NAMES.map(|name| library.asset(&format!("旧/{name}")));
    let folder = library.folder_id("旧");
    library.rename("旧", "层/新");
    let moved = library.folder.join("层/新/甲.png");
    let away = library.folder.with_file_name("away.png");
    // 外面多一层新文件夹，来的路径可能只写到那一层。
    sync_while(&library, |step| match step % 3 {
        WRITING_MOVES => fs::rename(&moved, &away).expect("away"),
        0 => fs::rename(&away, &moved).expect("back"),
        _ => {}
    });
    fs::write(library.folder.join("别的.png"), body(9)).expect("other");
    library.sync_paths(&["旧", "层", "层/新", "层/新/小.txt", "别的.png"]);
    assert!(library.asset("别的.png").is_some());
    assert_eq!(NAMES.map(|name| library.asset(&format!("旧/{name}"))), ids);
    assert_eq!(library.folder_id("层/新"), None);

    library.sync();
    assert_eq!(
        NAMES.map(|name| library.asset(&format!("层/新/{name}"))),
        ids
    );
    assert_eq!(library.folder_id("层/新"), folder);
    // 都写完了，之后的变化照常处理。
    fs::remove_file(library.folder.join("层/新/小.txt")).expect("remove");
    library.sync_paths(&["层/新/小.txt"]);
    assert_eq!(library.asset("层/新/小.txt"), None);
    library.finish();
}

/// 后台线程自己接着做整库同步：有没有新报来的变化都一样，标签和编号都跟过去。
#[test]
fn the_worker_finishes_held_moves_by_itself() {
    use crate::services::runtime::start_structure_refresh_worker;
    use std::time::Instant;

    for reported in [false, true] {
        let library = library("held-worker");
        let ids = NAMES.map(|name| library.asset(&format!("旧/{name}")));
        let folders = ["旧", "旧/里"].map(|path| library.folder_id(path));
        library.rename("旧", "新");
        let state = Arc::new(RepositoryState::from_root(library.state.root.clone()));
        sync_held(&state, &library);
        let worker = start_structure_refresh_worker(state.clone(), Arc::default(), Arc::default());
        let worker = worker.expect("worker");
        if reported {
            let request = RepositoryStructureRefreshRequest {
                repo_id: library.repo_id.clone(),
                reason: "watcher".into(),
                paths: changed_paths(&["旧", "新", "新/小.txt", "新/里"]),
            };
            worker.send(request).expect("send");
        }
        let started = Instant::now();
        while library.folder_id("新").is_none() && started.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(20));
        }
        // 占得到就是都处理完了。
        while state.enter_changed_paths(&library.repo_id).is_none() {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(NAMES.map(|name| library.asset(&format!("新/{name}"))), ids);
        assert_eq!(["新", "新/里"].map(|path| library.folder_id(path)), folders);
        assert_eq!(tags(&library, "新/小.txt"), ["原来的"]);
        assert_eq!(deleted(&library), 0);
        assert!(state.held_moves_due().is_empty());
        drop(worker);
        library.finish();
    }
}

/// 调到真就算用户取消了。
#[derive(Default)]
struct Switch(std::sync::atomic::AtomicBool);

impl CancellationCheck for Switch {
    fn is_cancelled(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl Switch {
    fn cancel(&self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// 没做完的一次同步怎么停在认搬家以前。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stop {
    Cancelled,
    /// 列文件时整个文件夹打不开。
    NotListed,
}

/// 第一段写完就取消，或者让列文件失败。
fn stop_early(state: &RepositoryState, library: &Library, stop: Stop) {
    let away = library.folder.with_file_name("library-away");
    let switch = Switch::default();
    let locked = |work: &mut dyn FnMut() -> Result<(), String>| {
        work()?;
        match stop {
            Stop::Cancelled => switch.cancel(),
            Stop::NotListed => fs::rename(&library.folder, &away).expect("away"),
        }
        Ok(())
    };
    let request = SyncRequest {
        repo_id: library.repo_id.clone(),
    };
    let result = state.sync_repository_in_steps(request, &locked, &switch);
    if stop == Stop::NotListed {
        fs::rename(&away, &library.folder).expect("back");
    }
    assert!(result.is_err(), "{stop:?}");
}

/// 留着以后又有一次同步没做到认搬家就停了：留着的还算数，报来的变化不写，下次做完的同步照样认得出来。
#[test]
fn a_sync_that_stops_early_keeps_what_is_held() {
    for stops in [
        &[Stop::Cancelled][..],
        &[Stop::NotListed],
        &[Stop::NotListed, Stop::Cancelled],
    ] {
        let library = library("held-stopped");
        let ids = NAMES.map(|name| library.asset(&format!("旧/{name}")));
        let folders = ["旧", "旧/里"].map(|path| library.folder_id(path));
        library.rename("旧", "新");
        sync_held(&library.state, &library);
        for stop in stops {
            stop_early(&library.state, &library, *stop);
        }
        library.sync_paths(&["新/小.txt"]);
        assert_eq!(library.asset("新/小.txt"), None, "{stops:?}");
        assert_eq!(library.folder_id("新"), None, "{stops:?}");
        assert_eq!(NAMES.map(|name| library.asset(&format!("旧/{name}"))), ids);

        library.sync();
        assert_eq!(NAMES.map(|name| library.asset(&format!("新/{name}"))), ids);
        assert_eq!(["新", "新/里"].map(|path| library.folder_id(path)), folders);
        assert_eq!(tags(&library, "新/小.txt"), ["原来的"]);
        assert_eq!(deleted(&library), 0);
        library.finish();
    }
}

/// 失败了隔一会儿自己再来，取消了、移除了的不来。
#[test]
fn only_a_failed_sync_is_repeated() {
    let wait = Duration::from_millis(1_100);
    for stop in [Stop::NotListed, Stop::Cancelled] {
        let library = library("held-repeated");
        library.rename("旧", "新");
        sync_held(&library.state, &library);
        stop_early(&library.state, &library, stop);
        assert!(library.state.held_moves_due().is_empty(), "还没到时候");
        std::thread::sleep(wait);
        let due = library.state.held_moves_due();
        assert_eq!(due.len(), usize::from(stop == Stop::NotListed), "{stop:?}");
        library
            .state
            .stop_removed_follow_ups(&HashSet::from([library.repo_id.as_str()]));
        assert_eq!(library.state.held_moves_due(), due, "还登记着的不管");
        library.state.stop_removed_follow_ups(&HashSet::new());
        assert!(library.state.held_moves_due().is_empty());
        library.finish();
    }
}

/// 自己重做的正在跑，用户打开这个库并到一起；又关掉时两边都停。
#[test]
fn cancelling_a_joined_repeat_stops_it() {
    let library = library("held-joined");
    library.rename("旧", "新");
    sync_held(&library.state, &library);
    let state = &library.state;
    let switch = Switch::default();
    let request = SyncRequest {
        repo_id: library.repo_id.clone(),
    };
    let pass = state
        .enter_changed_paths(&library.repo_id)
        .expect("nobody else");
    std::thread::scope(|scope| {
        let opened = scope.spawn(|| {
            let locked = |_: &mut dyn FnMut() -> Result<(), String>| panic!("不该自己跑");
            state.sync_repository_in_steps(request, &locked, &switch)
        });
        let steps = Cell::new(0);
        // 占着写锁的第一段里取消，等那边放手了再接着做。
        let opened = Cell::new(Some(opened));
        let locked = |work: &mut dyn FnMut() -> Result<(), String>| {
            steps.set(steps.get() + 1);
            if let Some(opened) = opened.take() {
                switch.cancel();
                assert!(opened.join().expect("joined").is_err());
            }
            work()
        };
        let repeated = state.sync_held_moves(&library.repo_id, &pass, &locked);
        assert_eq!(repeated.expect("held").unwrap_err(), CANCELLED);
        assert_eq!(steps.get(), 1);
    });
    drop(pass);
    library.sync_paths(&["新/小.txt"]);
    assert_eq!(library.folder_id("新"), None);
    assert!(state.held_moves_due().is_empty());
    library.finish();
}

/// 取消以前监听就攒着变化：放手以后不引出整库同步，碰着留着的搬家的不写，别的照写；用户再同步才认出来。
#[test]
fn waiting_changes_do_not_bring_a_cancelled_sync_back() {
    use crate::services::runtime::start_structure_refresh_worker;

    let library = library("held-waiting");
    let ids = NAMES.map(|name| library.asset(&format!("旧/{name}")));
    let folders = ["旧", "旧/里"].map(|path| library.folder_id(path));
    library.rename("旧", "新");
    let state = Arc::new(RepositoryState::from_root(library.state.root.clone()));
    sync_held(&state, &library);
    let worker = start_structure_refresh_worker(state.clone(), Arc::default(), Arc::default());
    let worker = worker.expect("worker");
    fs::write(library.folder.join("别的.png"), body(9)).expect("other");
    let switch = Switch::default();
    let locked = |work: &mut dyn FnMut() -> Result<(), String>| {
        let request = RepositoryStructureRefreshRequest {
            repo_id: library.repo_id.clone(),
            reason: "watcher".into(),
            paths: changed_paths(&["旧", "新", "新/小.txt", "别的.png"]),
        };
        worker.send(request).expect("send");
        // 攒够了时候，只等这次同步放手。
        std::thread::sleep(Duration::from_millis(700));
        switch.cancel();
        work()
    };
    let request = SyncRequest {
        repo_id: library.repo_id.clone(),
    };
    let stopped = state.sync_repository_in_steps(request, &locked, &switch);
    assert_eq!(stopped.unwrap_err(), CANCELLED);

    let started = std::time::Instant::now();
    while library.asset("别的.png").is_none() && started.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(library.asset("别的.png").is_some());
    // 再过一阵也没有自己来：整库同步的话就认出搬家了。
    std::thread::sleep(Duration::from_millis(1_500));
    assert_eq!(NAMES.map(|name| library.asset(&format!("旧/{name}"))), ids);
    assert_eq!(library.folder_id("新"), None);
    assert_eq!(library.asset("新/小.txt"), None);

    sync_state_while(&state, &library, |_| {});
    assert_eq!(NAMES.map(|name| library.asset(&format!("新/{name}"))), ids);
    assert_eq!(["新", "新/里"].map(|path| library.folder_id(path)), folders);
    drop(worker);
    library.finish();
}
