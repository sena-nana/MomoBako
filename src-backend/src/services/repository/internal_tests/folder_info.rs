//! 文件夹说明、图标和颜色的测试：跟着文件夹改名，用户的盖在来源的上面，撤销以后回到来源的。

use std::panic::{catch_unwind, AssertUnwindSafe};

use super::super::folder_info::replace_source;
use super::grouping::open;
use super::operation::Bench;
use super::*;
use crate::services::repository::test_support::set_operation_crash;

fn info(bench: &Bench, path: &str) -> FolderInfo {
    let mut infos = bench.state.list_folder_info(&bench.repo_id).expect("infos");
    infos.remove(path).unwrap_or_default()
}

fn note(bench: &Bench, path: &str, note: &str) -> Result<FolderInfo, String> {
    bench.state.set_folder_info(FolderInfoRequest {
        repo_id: bench.repo_id.clone(),
        path: path.to_string(),
        note: Some(note.to_string()),
        ..FolderInfoRequest::default()
    })
}

#[test]
fn notes_follow_the_folder_and_can_be_undone() {
    let bench = Bench::new("folder-notes");
    note(&bench, "图", "原图都在这里").expect("写");
    let request = FolderInfoRequest {
        repo_id: bench.repo_id.clone(),
        path: "图".to_string(),
        icon: Some("star".to_string()),
        color: Some("red".to_string()),
        ..FolderInfoRequest::default()
    };
    let changed = bench.state.set_folder_info(request).expect("图标");
    assert_eq!(changed.note.as_deref(), Some("原图都在这里"));
    bench.rename("图", "画").expect("rename");
    assert_eq!(info(&bench, "画"), changed);
    assert_eq!(info(&bench, "图"), FolderInfo::default());
    // 最外层也能写。
    note(&bench, "", "整个库的说明").expect("最外层");
    assert_eq!(info(&bench, "").note.as_deref(), Some("整个库的说明"));
    assert!(note(&bench, "没有这个", "甲").is_err());

    for _ in 0..4 {
        assert!(bench.undo().failures.is_empty());
    }
    let left = bench.state.list_folder_info(&bench.repo_id).expect("infos");
    assert_eq!(left, BTreeMap::new());
    for _ in 0..4 {
        assert!(bench.redo().failures.is_empty());
    }
    assert_eq!(info(&bench, "画"), changed);
}

/// 来源给的显示着，用户写的盖住它；写成空的是盖成没有；来源换了，用户没盖的那几样跟着换。
#[test]
fn a_user_value_covers_the_one_from_the_source() {
    let bench = Bench::new("folder-source");
    note(&bench, "图", "先占一行").expect("写");
    let sync = |folders: &[(&str, &str)]| {
        let folders = folders.iter().map(|(path, text)| {
            let info = SourceFolderInfo {
                id: None,
                note: Some(text.to_string()),
                icon: Some("book".to_string()),
                color: None,
            };
            (path.to_string(), info)
        });
        let mut connection = open(&bench.state, &bench.repo_id);
        let (repo, _) = open_repository(&bench.state, &bench.repo_id).expect("repo");
        let tx = connection.transaction().expect("tx");
        replace_source(&tx, &repo.library, &folders.collect()).expect("source");
        tx.commit().expect("commit");
    };
    let source = |text: &str| sync(&[("图", text)]);
    source("来源的说明");
    let shown = info(&bench, "图");
    assert_eq!(shown.note.as_deref(), Some("先占一行"));
    assert_eq!(shown.icon.as_deref(), Some("book"));
    // 写得和来源一样，就是不盖了。
    note(&bench, "图", "来源的说明").expect("一样");
    source("来源又改了");
    assert_eq!(info(&bench, "图").note.as_deref(), Some("来源又改了"));
    assert_eq!(note(&bench, "图", "").expect("盖掉").note, None);
    source("第三次");
    assert_eq!(info(&bench, "图").note, None);
    assert!(bench.undo().failures.is_empty(), "同步换了来源的不挡着撤销");
    assert_eq!(info(&bench, "图").note.as_deref(), Some("第三次"));

    // 来源里去掉了的跟着没有，用户写的留着；没有写过的那一行整行不留。
    note(&bench, "图", "我写的").expect("写");
    sync(&[("图", "还在"), ("", "最外层的")]);
    assert_eq!(info(&bench, "").note.as_deref(), Some("最外层的"));
    sync(&[]);
    let left = info(&bench, "图");
    assert_eq!((left.note.as_deref(), left.icon), (Some("我写的"), None));
    let infos = bench.state.list_folder_info(&bench.repo_id).expect("infos");
    assert_eq!(infos.len(), 1);
}

/// 在程序里删掉、又从回收站清掉的文件夹，之后同名的是新的一个；没清掉以前撤得回来，在外面不见的回来了还是它。
#[test]
fn a_purged_folder_does_not_come_back_as_a_new_one_of_the_same_name() {
    let bench = Bench::new("folder-purged");
    let place = OrderContainer::Folder("图".to_string());
    let sync = || {
        let request = SyncRequest {
            repo_id: bench.repo_id.clone(),
        };
        bench.state.sync_repository(request).expect("sync");
    };
    note(&bench, "图", "原图").expect("写");
    note(&bench, "图/内", "里面的").expect("写");
    bench
        .state
        .set_manual_order(ManualOrderRequest {
            repo_id: bench.repo_id.clone(),
            container: place,
            on: true,
            sort: Vec::new(),
            seed: None,
        })
        .expect("手动");
    let (outer, inner) = (info(&bench, "图"), info(&bench, "图/内"));
    assert!(outer.manual_order);

    // 外面不见了又回来的。
    fs::rename(bench.folder.join("图"), bench.root.join("拔走的盘")).expect("gone");
    sync();
    assert_eq!(info(&bench, "图"), FolderInfo::default());
    fs::rename(bench.root.join("拔走的盘"), bench.folder.join("图")).expect("back");
    sync();
    assert_eq!(info(&bench, "图"), outer);

    bench.delete(&["图"], None).expect("删");
    assert_eq!(info(&bench, "图"), FolderInfo::default());
    assert!(bench.undo().failures.is_empty());
    assert_eq!(
        (info(&bench, "图"), info(&bench, "图/内")),
        (outer.clone(), inner)
    );

    // 清掉以后，同名的从头来。
    bench.delete(&["图"], None).expect("删");
    bench.trash("empty", None).expect("清空");
    fs::create_dir_all(bench.folder.join("图/内")).expect("新建");
    fs::write(bench.folder.join("图/新.png"), "新的").expect("新文件");
    sync();
    let infos = bench.state.list_folder_info(&bench.repo_id).expect("infos");
    assert_eq!(infos, BTreeMap::new());
}

/// 只清掉回收站里的一项时，别的还在回收站里的文件夹不受影响。
#[test]
fn purging_one_folder_leaves_the_others_recognizable() {
    let bench = Bench::new("folder-purged-one");
    note(&bench, "图/内", "里面的").expect("写");
    note(&bench, "别处", "别处的").expect("写");
    bench.delete(&["图/内"], None).expect("删");
    bench.delete(&["别处"], None).expect("删");
    let trashed = load_trash_manifest(&bench.folder)
        .expect("manifest")
        .entries;
    let inner = trashed.iter().find(|entry| entry.original_path == "图/内");
    let inner = inner.expect("在回收站").trash_path.clone();
    bench
        .delete(&[&inner], Some("permanentDelete"))
        .expect("清掉一项");
    fs::create_dir_all(bench.folder.join("图/内")).expect("新建");
    let request = SyncRequest {
        repo_id: bench.repo_id.clone(),
    };
    bench.state.sync_repository(request).expect("sync");
    assert_eq!(info(&bench, "图/内"), FolderInfo::default());
    bench.trash("restoreAll", None).expect("放回");
    assert_eq!(info(&bench, "别处").note.as_deref(), Some("别处的"));
}

/// 挂载的 Eagle 资源库：在 Eagle 里改名、挪动、互换名字以后同步，用户写的说明跟着文件夹走。
#[test]
fn notes_in_a_mounted_eagle_library_follow_a_rename_in_eagle() {
    let (state, root, mounted, _) = create_test_state("folder-eagle-rename");
    let write = |path: &Path, value: serde_json::Value| {
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(path, value.to_string()).expect("json");
    };
    let folders = |folders: serde_json::Value| {
        write(
            &mounted.join("metadata.json"),
            serde_json::json!({ "folders": folders }),
        );
    };
    for (id, name, inside) in [("A1", "一", vec!["f-a"]), ("B1", "二", vec!["f-b", "f-a"])] {
        let item = mounted.join(format!("images/{id}.info"));
        write(
            &item.join("metadata.json"),
            serde_json::json!({ "id": id, "name": name, "ext": "txt", "folders": inside }),
        );
        fs::write(item.join(format!("{name}.txt")), name.repeat(3)).expect("file");
    }
    let named = |a: &str, b: &str, empty: &str| {
        serde_json::json!([
            { "id": "f-a", "name": a, "children": [{ "id": "f-in", "name": empty }] },
            { "id": "f-b", "name": b },
        ])
    };
    folders(named("甲", "乙", "空的"));
    // 和真的清单一样，只是调用由测试接着。
    write_test_plugin_archive_with_manifest(
        &runtime_plugins_dir(&state.root).join("source-eagle-library.momoplug"),
        test_plugin_manifest_json(
            "momobako.source.eagle-library",
            "Eagle Library Source",
            serde_json::json!({
                "kind": "eagle-library",
                "category": "source",
                "type": { "layer": "source", "kind": "eagle-library" },
                "capabilities": ["browse", "read", "write", "sync"],
                "permissions": ["filesystem:read", "filesystem:write"],
                "source": "builtin"
            }),
        ),
    );
    let repo_id = create_source_repository(
        &state,
        &mounted,
        "momobako.source.eagle-library",
        serde_json::json!({}),
    );
    let sync = || {
        let request = SyncRequest {
            repo_id: repo_id.clone(),
        };
        state.sync_repository(request).expect("sync");
    };
    sync();
    for (path, note) in [("甲", "甲的"), ("乙", "乙的"), ("甲/空的", "空的那个")] {
        let request = FolderInfoRequest {
            repo_id: repo_id.clone(),
            path: path.to_string(),
            note: Some(note.to_string()),
            ..FolderInfoRequest::default()
        };
        state.set_folder_info(request).expect("写");
    }
    let notes = || {
        let infos = state.list_folder_info(&repo_id).expect("infos").into_iter();
        infos
            .map(|(path, info)| (path, info.note.unwrap_or_default()))
            .collect::<Vec<_>>()
    };
    let expected = |rows: [(&str, &str); 3]| {
        let mut rows = rows.map(|(path, note)| (path.to_string(), note.to_string()));
        rows.sort();
        Vec::from(rows)
    };
    folders(named("新甲", "乙", "还是空的"));
    sync();
    assert_eq!(
        notes(),
        expected([
            ("新甲", "甲的"),
            ("乙", "乙的"),
            ("新甲/还是空的", "空的那个")
        ])
    );
    folders(named("乙", "新甲", "还是空的"));
    sync();
    assert_eq!(
        notes(),
        expected([
            ("乙", "甲的"),
            ("新甲", "乙的"),
            ("乙/还是空的", "空的那个")
        ])
    );
    // 挪到另一个里面。
    folders(serde_json::json!([
        { "id": "f-a", "name": "乙" },
        { "id": "f-b", "name": "新甲", "children": [{ "id": "f-in", "name": "空的" }] },
    ]));
    sync();
    assert_eq!(
        notes(),
        expected([("乙", "甲的"), ("新甲", "乙的"), ("新甲/空的", "空的那个")])
    );
    fs::remove_dir_all(root).expect("cleanup");
}

/// 从回收站清掉、磁盘上删完了还没记进库就断电：下次打开或者同步时接着忘掉，同名的新文件夹不带旧说明；
/// 断在动手以前、东西还在回收站里的，说明还在。
#[test]
fn a_purge_cut_short_still_forgets_the_folder() {
    let crashes = |act: &mut dyn FnMut()| {
        set_operation_crash(Some(("purged", 0)));
        let crashed = catch_unwind(AssertUnwindSafe(act)).is_err();
        set_operation_crash(None);
        assert!(crashed);
    };
    for (whole, by_sync) in [(true, true), (true, false), (false, true), (false, false)] {
        let bench = Bench::new("folder-purge-cut");
        note(&bench, "图", "原图").expect("写");
        note(&bench, "别处", "别处的").expect("写");
        bench.delete(&["图"], None).expect("删");
        if !whole {
            bench.delete(&["别处"], None).expect("删");
        }
        crashes(&mut || {
            let done = match whole {
                true => bench.trash("empty", None),
                false => {
                    let path = bench.in_trash("图");
                    bench.delete(&[&path], Some("permanentDelete"))
                }
            };
            done.expect("清");
        });
        if !by_sync {
            bench
                .state
                .recover_operations(&bench.repo_id, &Alone)
                .expect("recover");
        }
        fs::create_dir_all(bench.folder.join("图")).expect("新建");
        fs::write(bench.folder.join("图/新.png"), "新的").expect("新文件");
        let request = SyncRequest {
            repo_id: bench.repo_id.clone(),
        };
        bench.state.sync_repository(request).expect("sync");
        assert_eq!(
            info(&bench, "图"),
            FolderInfo::default(),
            "{whole} {by_sync}"
        );
        if !whole {
            bench.trash("restoreAll", None).expect("放回");
        }
        assert_eq!(info(&bench, "别处").note.as_deref(), Some("别处的"));
        let left = open(&bench.state, &bench.repo_id).query_row(
            "SELECT COUNT(*) FROM trash_purges",
            [],
            |row| row.get::<_, i64>(0),
        );
        assert_eq!(left.expect("purges"), 0);
    }
}

/// 开发中的同一个版本建的库没有后来加的几张表，打开时补上。
#[test]
fn a_library_without_the_later_tables_gets_them() {
    let bench = Bench::new("folder-later-tables");
    let tables = ["purged_folders", "eagle_items", "trash_purges"];
    for table in tables {
        open(&bench.state, &bench.repo_id)
            .execute(&format!("DROP TABLE {table}"), [])
            .expect("drop");
    }
    bench.delete(&["图"], None).expect("删");
    bench.trash("empty", None).expect("清空");
}
