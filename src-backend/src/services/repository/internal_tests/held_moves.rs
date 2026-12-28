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
    let step = Cell::new(0);
    let locked = |work: &mut dyn FnMut() -> Result<(), String>| {
        step.set(step.get() + 1);
        meddle(step.get());
        work()
    };
    let request = SyncRequest {
        repo_id: library.repo_id.clone(),
    };
    library
        .state
        .sync_repository_in_steps(request, &locked, &NeverCancelled)
        .expect("sync")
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
    let away = library.folder.with_file_name("away.png");
    let moved = library.folder.join("新/甲.png");
    let held = Cell::new(0);
    let result = sync_while(&library, |step| {
        // 每遍两段：收拾断掉的操作、写搬家，再一段收尾。写搬家时有一个不在，别的时候都在。
        match step % 3 {
            WRITING_MOVES => {
                fs::rename(&moved, &away).expect("away");
                held.set(held.get() + 1);
            }
            0 => fs::rename(&away, &moved).expect("back"),
            _ => {}
        }
    });
    assert_eq!(held.get(), 3);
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
