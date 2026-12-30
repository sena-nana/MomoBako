//! 操作做完以后文件夹改了名、挪了位置，或者记录有缺：东西还能回到该回的地方，认的还是原来那个素材。

use super::grouping::open;
use super::operation::{apply, Bench};
use super::operation_changes::{reasons, After};
use super::*;
use crate::services::repository::test_support::interrupt_operation;

impl Bench {
    /// 删掉的 `original` 从回收站手动放回。
    fn restore(&self, original: &str) {
        let place = self.in_trash(original);
        self.trash("restore", Some(&place)).expect("restore");
    }

    fn folder_id(&self, path: &str) -> Option<String> {
        folders::folder_id_at(
            &open(&self.state, &self.repo_id),
            &library_of(&self.state, &self.repo_id),
            path,
        )
        .expect("folder id")
    }

    fn sync(&self) {
        self.state
            .sync_repository(SyncRequest {
                repo_id: self.repo_id.clone(),
            })
            .expect("sync");
    }

    /// 从库里读一个数或一段字。
    fn read<T: rusqlite::types::FromSql>(&self, sql: &str) -> T {
        open(&self.state, &self.repo_id)
            .query_row(sql, [], |row| row.get(0))
            .expect(sql)
    }

    /// `original` 这个素材现在记在哪、是什么状态。
    fn asset(&self, original: &str) -> (String, String) {
        open(&self.state, &self.repo_id)
            .query_row(
                "SELECT path, status FROM assets WHERE asset_id = ?1",
                [self.id(original)],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("asset")
    }
}

/// 删了以后文件夹改名、挪走，在程序里外都一样：撤删除、手动放回都放到它现在的位置，标签还在。
#[test]
fn deleted_things_follow_their_folder() {
    type Act = fn(&Bench);
    let ways: [(&str, &str, Act); 3] = [
        ("改名", "图片", |bench| {
            bench.rename("图", "图片").expect("rename");
        }),
        ("挪走", "别处/图", |bench| {
            bench.relocate(&["图"], "别处").expect("move");
        }),
        ("在外面改名", "外面改的", |bench| {
            let folder = bench.folder.join("外面改的");
            fs::rename(bench.folder.join("图"), folder).expect("rename");
            bench.sync();
        }),
    ];
    for (way, folder, act) in ways {
        for deleted in ["a.png", "内"] {
            for by_hand in [false, true] {
                let case = format!("{way} {deleted} 手动：{by_hand}");
                let bench = Bench::new("operation-folder-moved");
                // 在外面改名要靠够大的文件才认得出来。
                bench.put("图/大.txt", &"大".repeat(4096));
                let inner = bench.folder_id("图/内");
                let original = format!("图/{deleted}");
                bench.delete(&[&original], None).expect("delete");
                let deletion = bench.operations()[0].clone();
                act(&bench);
                // 原来的名字给了一个新文件夹，也不会放错。
                bench.put("图/新来的.txt", "新来的");
                if by_hand {
                    bench.restore(&original);
                } else {
                    assert_eq!(bench.back(&deletion).failures, [], "{case}");
                }
                let files = bench.files();
                for name in ["a.png", "内/c.png"] {
                    let content = format!("图/{name}");
                    assert_eq!(
                        files.get(&format!("{folder}/{name}")),
                        Some(&content),
                        "{case}"
                    );
                    assert!(!files.contains_key(&content), "{case}");
                }
                bench.assert_consistent(&case);
                assert_eq!(bench.asset("图/a.png").1, "synced", "{case}");
                assert_eq!(bench.asset("图/内/c.png").1, "synced", "{case}");
                assert_eq!(bench.folder_id(&format!("{folder}/内")), inner, "{case}");

                // 再反过来做一遍也找得到。
                let (id, back, forth) = match by_hand {
                    true => {
                        let restoring = bench.operations().pop().expect("放回");
                        (restoring, OperationAction::Undo, OperationAction::Redo)
                    }
                    false => (deletion, OperationAction::Redo, OperationAction::Undo),
                };
                for action in [back, forth] {
                    let done = apply(&bench.state, &bench.repo_id, action, Some(&id)).expect(&case);
                    assert_eq!((done.changed, &done.failures[..]), (1, &[][..]), "{case}");
                    bench.assert_consistent(&case);
                }
                assert_eq!(bench.files(), files, "{case}");
            }
        }
    }
}

/// 原来的文件夹已经没了，按它最后的名字建回来；复制来的撤了再重做，也跟着文件夹走。
#[test]
fn a_folder_that_is_gone_is_made_again() {
    let bench = Bench::new("operation-folder-gone");
    bench.delete(&["图/a.png"], None).expect("delete");
    bench.rename("图", "图片").expect("rename");
    bench.delete(&["图片"], None).expect("delete folder");
    let deletion = bench.operations()[0].clone();
    assert_eq!(bench.back(&deletion).failures, []);
    assert_eq!(bench.files()["图片/a.png"], "图/a.png");
    bench.assert_consistent("单独放回");
    // 文件夹整个放回时和它并到一起。
    bench.trash("restoreAll", None).expect("restore");
    let files = bench.files();
    for name in ["a.png", "b.png", "内/c.png"] {
        assert_eq!(files[&format!("图片/{name}")], format!("图/{name}"));
    }
    bench.assert_consistent("文件夹也放回");

    let bench = Bench::new("operation-copy-followed");
    bench.copy(&["图/a.png"], "别处");
    let copy = bench.operations()[0].clone();
    assert_eq!(bench.undo().failures, []);
    bench.rename("别处", "他处").expect("rename");
    let action = OperationAction::Redo;
    let redone = apply(&bench.state, &bench.repo_id, action, Some(&copy)).expect("redo");
    assert_eq!(redone.failures, []);
    assert_eq!(bench.files()["他处/a.png"], "图/a.png");
    assert!(!bench.folder.join("别处").exists());
}

/// 先删里面的一个，再删文件夹，上级又改了名：全部放回还在一起，撤、重做也不分开。
#[test]
fn things_deleted_one_after_another_come_back_together() {
    let bench = Bench::new("operation-folder-nested");
    bench.relocate(&["图"], "别处").expect("move");
    bench.delete(&["别处/图/内/c.png"], None).expect("delete");
    bench.delete(&["别处/图/内"], None).expect("delete");
    bench.delete(&["别处/图"], None).expect("delete");
    bench.rename("别处", "集").expect("rename");
    let deleted = bench.files();
    bench.trash("restoreAll", None).expect("restore");
    let files = bench.files();
    for name in ["a.png", "b.png", "内/c.png"] {
        assert_eq!(files[&format!("集/图/{name}")], format!("图/{name}"));
    }
    assert!(!bench.folder.join("别处").exists());
    bench.assert_consistent("全部放回");
    assert_eq!(bench.asset("图/内/c.png").1, "synced");
    let undone = bench.undo();
    assert_eq!((undone.changed, &undone.failures[..]), (3, &[][..]));
    assert_eq!(bench.files(), deleted);
    assert_eq!(bench.redo().failures, []);
    assert_eq!(bench.files(), files);
    bench.assert_consistent("重做放回");
}

/// 删了整个文件夹、新建同名的再改名，程序里外都一样：旧的放回来还接得上自己的标签，新的带着自己的走。
#[test]
fn a_new_folder_of_the_same_name_leaves_old_records_behind() {
    for outside in [false, true] {
        for by_hand in [false, true] {
            let case = format!("在外面改名：{outside} 手动：{by_hand}");
            let bench = Bench::new("operation-same-name");
            let inner = bench.folder_id("图/内");
            bench.delete(&["图"], None).expect("delete");
            let deletion = bench.operations()[0].clone();
            // 新的里面也删过一个，它跟着新的走。
            bench.put("图/大.txt", &"大".repeat(4096));
            bench.put("图/新的.txt", "新的");
            let newer: String =
                bench.read("SELECT asset_id FROM assets WHERE path = '图/新的.txt'");
            bench.delete(&["图/新的.txt"], None).expect("delete");
            if outside {
                fs::rename(bench.folder.join("图"), bench.folder.join("照片")).expect("rename");
                bench.sync();
            } else {
                bench.rename("图", "照片").expect("rename");
            }
            assert_eq!(bench.asset("图/a.png").0, "图/a.png", "{case}");
            let place = bench.read::<String>(&format!(
                "SELECT path FROM assets WHERE asset_id = '{newer}'"
            ));
            assert_eq!(place, "照片/新的.txt", "{case}");
            if by_hand {
                bench.restore("图");
            } else {
                assert_eq!(bench.back(&deletion).failures, [], "{case}");
            }
            let files = bench.files();
            assert!(files.contains_key("照片/大.txt"), "{case}");
            for name in ["图/a.png", "图/b.png", "图/内/c.png"] {
                assert_eq!(files.get(name).map(String::as_str), Some(name), "{case}");
                assert_eq!(bench.asset(name), (name.into(), "synced".into()), "{case}");
            }
            bench.assert_consistent(&case);
            assert_eq!(bench.folder_id("图/内"), inner, "{case}");
            // 编号换过了，再收回去、再放回来也认得是它。
            let id = match by_hand {
                true => bench.operations().pop().expect("放回"),
                false => deletion,
            };
            let there_and_back = match by_hand {
                true => [OperationAction::Undo, OperationAction::Redo],
                false => [OperationAction::Redo, OperationAction::Undo],
            };
            for action in there_and_back {
                let done = apply(&bench.state, &bench.repo_id, action, Some(&id)).expect(&case);
                assert_eq!(done.failures, [], "{case}");
            }
            assert_eq!(bench.files(), files, "{case}");
            bench.assert_consistent(&case);
        }
    }
}

/// 回收站里写的「原来的位置」和放回去的地方是同一个，素材也认得。
#[test]
fn the_trash_shows_where_things_go_back_to() {
    let bench = Bench::new("operation-trash-home");
    bench.delete(&["图/a.png"], None).expect("delete");
    bench.rename("图", "图片").expect("rename");
    let request = FileBrowserRequest {
        repo_id: bench.repo_id.clone(),
        directory_path: Some("图".to_string()),
        include_tree: Some(false),
        special_location: Some("trash".to_string()),
        offset: None,
        limit: None,
        sort: None,
    };
    let entries = bench
        .state
        .load_file_browser(request)
        .expect("trash")
        .entries;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].metadata["originalPath"], "图片/a.png");
    assert_eq!(entries[0].metadata["title"], "图/a.png");
    assert_eq!(entries[0].asset_id.as_deref(), Some(bench.id("图/a.png")));
}

/// 回收站里已经彻底没了的重做不成，不挡住后面能重做的。
#[test]
fn a_hopeless_redo_steps_out_of_the_way() {
    let bench = Bench::new("operation-redo-hopeless");
    bench.import("别处");
    bench.rename("图/a.png", "新名.png").expect("rename");
    bench.undo();
    bench.undo();
    bench.trash("empty", None).expect("empty");
    let hopeless = bench.redo();
    assert_eq!(hopeless.changed, 0);
    assert_eq!(reasons(&hopeless), ["已经彻底删掉，回不来"; 3]);
    let redone = bench.redo();
    assert_eq!((redone.changed, redone.failures.len()), (1, 0));
    assert!(bench.files().contains_key("图/新名.png"));
}

/// 一项也没重做成：没开始就取消的、目标被占的，记录都还在，之后还能重做。
#[test]
fn a_redo_that_did_nothing_can_be_tried_again() {
    let bench = Bench::new("operation-redo-nothing");
    let before = bench.files();
    bench.rename("图/a.png", "新名.png").expect("rename");
    let after = bench.files();
    bench.undo();
    let request = OperationRequest {
        repo_id: bench.repo_id.clone(),
        action: OperationAction::Redo,
        operation_id: None,
    };
    bench
        .state
        .apply_operation(request, &Alone, &After(0.into()), &mut |_| Ok(()))
        .expect_err("取消");
    assert_eq!(bench.files(), before);

    let taken = bench.folder.join("图/新名.png");
    fs::write(&taken, "占着").expect("write");
    assert_eq!(reasons(&bench.redo()), ["目标位置已有同名文件"]);
    fs::remove_file(taken).expect("让开");
    let redone = bench.redo();
    assert_eq!((redone.changed, redone.failures.len()), (1, 0));
    assert_eq!(bench.files(), after);
    bench.assert_consistent("重做");

    // 已经作废的，按编号重做没成，也不会又排进能重做的里。
    let renamed = bench.operations()[0].clone();
    bench.undo();
    bench.rename("图/b.png", "别的.png").expect("rename");
    fs::write(bench.folder.join("图/新名.png"), "占着").expect("write");
    let action = OperationAction::Redo;
    let failed = apply(&bench.state, &bench.repo_id, action, Some(&renamed)).expect("redo");
    assert_eq!(failed.failures.len(), 1);
    assert!(bench.redo().operation.is_none());
}

/// 最后一个点后面特别长的名字也删得掉、放得回。
#[test]
fn a_name_with_an_endless_extension_goes_to_the_trash() {
    let bench = Bench::new("operation-long-extension");
    for length in [230, 237, 238, 253] {
        let path = format!("图/a.{}", "x".repeat(length));
        bench.put(&path, "长");
        bench.delete(&[&path], None).expect("delete");
        let place = bench.in_trash(&path);
        let name = place.rsplit('/').next().expect("name");
        assert!(name.len() <= 255, "{length}：{}", name.len());
        assert_eq!(bench.undo().failures, []);
        assert_eq!(bench.files()[&path], "长");
    }
}

/// 系统自己写进文件夹的不算用户的：不会害文件夹被拆开，只剩它们的文件夹照收；有别的东西就都不动。
#[test]
fn files_written_by_the_system_do_not_count() {
    let bench = Bench::new("operation-system-files");
    let before = bench.files();
    let mut operation = Operation::begin(
        &bench.state,
        &bench.repo_id,
        bench.state.desktop_origin(),
        OperationKind::Import,
        |count| format!("取出来 {count} 项"),
    )
    .expect("begin");
    operation
        .expect(&[Expected::new("包", true)])
        .expect("expect");
    fs::create_dir_all(bench.folder.join("包")).expect("folder");
    for path in ["包/一.txt", "包/Thumbs.db", "包/.DS_Store"] {
        fs::write(bench.folder.join(path), path).expect("write");
        operation.placed(path).expect("placed");
    }
    operation.finish(None).expect("finish");
    let undone = bench.undo();
    assert_eq!((undone.changed, undone.failures.len()), (1, 0));
    assert_eq!(
        bench.read::<String>("SELECT what FROM operation_items"),
        "folder"
    );
    assert_eq!(bench.files(), before);

    for kept in [false, true] {
        let request = FileCreateRequest {
            repo_id: bench.repo_id.clone(),
            parent_path: None,
            name: "新的".to_string(),
        };
        bench.state.create_directory(request).expect("create");
        let folder = bench.folder.join("新的");
        fs::write(folder.join(".DS_Store"), "系统").expect("write");
        if kept {
            fs::write(folder.join("我的.txt"), "我的").expect("write");
        }
        assert_eq!(bench.undo().failures.len(), usize::from(kept));
        assert_eq!(folder.exists(), kept);
        assert_eq!(folder.join(".DS_Store").exists(), kept);
    }
}

/// 有一步一直补记不上：别的事和同步照做，它留着，好了以后再补。
#[test]
fn a_step_that_cannot_be_settled_does_not_block_the_library() {
    let bench = Bench::new("operation-settle-fails");
    let connection = open(&bench.state, &bench.repo_id);
    connection
        .execute_batch(&format!(
            "CREATE TRIGGER broken BEFORE UPDATE ON operation_items
             WHEN NEW.state = 'done' AND NEW.target = '{}'
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
            bench.id("图/a.png")
        ))
        .expect("trigger");
    let source = bench.folder.join("图/a.png");
    let taken = source.clone();
    interrupt_operation(move || fs::write(taken, "占住原处").expect("write"));
    bench.relocate(&["图/a.png"], "别处").expect_err("记不进库");
    fs::remove_file(source).expect("让开");
    let stuck = "SELECT state FROM operation_items
                 WHERE operation_id = (SELECT operation_id FROM operations ORDER BY sequence LIMIT 1)";

    bench.rename("图/b.png", "照样改.png").expect("别的事照做");
    assert_eq!(bench.read::<String>(stuck), "moving");
    bench.sync();
    assert_eq!(bench.read::<String>(stuck), "moving");
    assert_eq!(bench.undo().failures, []);
    assert_eq!(bench.files()["图/b.png"], "图/b.png");

    connection
        .execute_batch("DROP TRIGGER broken")
        .expect("好了");
    bench
        .state
        .recover_operations(&bench.repo_id, &Alone)
        .expect("recover");
    assert_eq!(bench.read::<String>(stuck), "done");
    let moved = bench.operations()[0].clone();
    assert_eq!(bench.back(&moved).failures, []);
    assert_eq!(bench.files()["图/a.png"], "图/a.png");

    // 有一步读不出来也一样。
    connection
        .execute_batch(
            "UPDATE operations SET state = 'running' WHERE sequence = 1;
             UPDATE operation_items SET state = 'moving', before_json = '坏的'
             WHERE operation_id = (SELECT operation_id FROM operations WHERE sequence = 1);",
        )
        .expect("damage");
    bench.rename("图/b.png", "还能改.png").expect("rename");
    bench.sync();
}

/// 原来的位置后来给了别的文件、它也删了：手动放回哪一个，就还是哪一个素材。
#[test]
fn restoring_by_hand_finds_the_right_asset() {
    let bench = Bench::new("operation-restore-asset");
    bench.delete(&["图/a.png"], None).expect("delete");
    let first = bench.in_trash("图/a.png");
    bench.rename("图/b.png", "a.png").expect("rename");
    bench.delete(&["图/a.png"], None).expect("delete again");
    bench.trash("restore", Some(&first)).expect("restore");
    assert_eq!(bench.files()["图/a.png"], "图/a.png");
    assert_eq!(bench.asset("图/a.png").1, "synced");
    assert_eq!(bench.asset("图/b.png").1, "deleted");
    bench.assert_consistent("放回第一个");
    bench.rename("图/a.png", "让开.png").expect("rename");
    bench.trash("restoreAll", None).expect("restore");
    assert_eq!(bench.files()["图/a.png"], "图/b.png");
    bench.assert_consistent("放回第二个");
}

/// 开发中的同版本旧库少几样：打开时补上，版本号不变，照常能撤。
#[test]
fn missing_columns_are_added_on_open() {
    let bench = Bench::new("operation-contents-column");
    let version = "SELECT version FROM schema_version WHERE component = 'repository'";
    let before = bench.read::<i64>(version);
    open(&bench.state, &bench.repo_id)
        .execute_batch(
            "ALTER TABLE operation_items DROP COLUMN contents_json;
             ALTER TABLE operation_items DROP COLUMN group_number;
             DROP TABLE operation_groups;",
        )
        .expect("drop");
    let files = bench.files();
    bench.copy(&["图"], "别处");
    assert_eq!(
        bench.read::<i64>("SELECT COUNT(contents_json) FROM operation_items"),
        1
    );
    assert_eq!(
        bench.read::<i64>("SELECT COUNT(group_number) + (SELECT COUNT(*) FROM operation_groups) FROM operation_items"),
        0
    );
    assert_eq!(bench.read::<i64>(version), before);
    assert_eq!(bench.undo().failures, []);
    assert_eq!(bench.files(), files);
}

/// 撤「从回收站放回」只收没变过的：放回以后改过的、后来放进去的都留下并说明。
#[test]
fn undoing_a_restore_keeps_what_changed_since() {
    let bench = Bench::new("operation-restore-changed");
    bench.delete(&["图", "别处/d.png"], None).expect("delete");
    let deleted = bench.files();
    bench.trash("restoreAll", None).expect("restore");
    let restored = bench.files();
    assert_eq!(bench.undo().failures, []);
    assert_eq!(bench.files(), deleted, "没变过的整个收回");
    assert_eq!(bench.redo().failures, []);
    assert_eq!(bench.files(), restored);

    bench.put("图/a.png", "放回以后改过");
    bench.put("图/内/后来.png", "后来的");
    bench.put("别处/d.png", "这个也改过");
    let undone = bench.undo();
    assert_eq!(undone.changed, 2);
    let mut why = reasons(&undone);
    why.sort_unstable();
    assert_eq!(
        why,
        [
            "内容之后又改过，没有动它",
            "内容之后又改过，没有动它",
            "后来放进去的 1 项留着没有动"
        ]
    );
    let mut left = deleted;
    left.extend(
        [
            ("别处/d.png", "这个也改过"),
            ("图/", ""),
            ("图/a.png", "放回以后改过"),
            ("图/内/", ""),
            ("图/内/后来.png", "后来的"),
        ]
        .map(|(path, content)| (path.to_string(), content.to_string())),
    );
    assert_eq!(bench.files(), left);
    assert_eq!(bench.list()[0].total, 2);
    assert_eq!(bench.asset("图/内/c.png").1, "deleted");
}
