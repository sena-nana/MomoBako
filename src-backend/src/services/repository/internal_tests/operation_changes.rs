//! 操作做完以后，用户又动过同一批东西：撤销只退还是当时那一个的，别人的、后来的都不碰。

use super::operation::{apply, undo_operation, Bench};
use super::*;

impl Bench {
    /// 外面的程序写了一个文件，资源库随后看到。
    pub(super) fn put(&self, path: &str, content: &str) {
        let file = self.folder.join(path);
        fs::create_dir_all(file.parent().expect("parent")).expect("folder");
        fs::write(file, content).expect("write");
        self.state
            .sync_repository(SyncRequest {
                repo_id: self.repo_id.clone(),
            })
            .expect("sync");
    }

    /// 列表里每一件的编号，最早做的在前。
    pub(super) fn operations(&self) -> Vec<String> {
        let listed = self.list().into_iter().rev();
        listed.map(|operation| operation.operation_id).collect()
    }

    pub(super) fn back(&self, operation_id: &str) -> OperationOutcome {
        undo_operation(&self.state, &self.repo_id, operation_id)
    }

    fn note(&self, operation_id: &str) -> (Option<String>, bool) {
        let listed = self.list();
        let found = listed
            .iter()
            .find(|operation| operation.operation_id == operation_id);
        let found = found.expect("还在列表里");
        (found.note.clone(), found.can_undo)
    }
}

pub(super) fn reasons(outcome: &OperationOutcome) -> Vec<&str> {
    let failures = outcome.failures.iter();
    failures.map(|failure| failure.error.as_str()).collect()
}

/// 删掉、放回、改了名，原来的名字又给了别的文件，它也删了：撤第一件不能把后来那个放回来，也不能把记录抢走。
#[test]
fn a_restored_and_renamed_file_is_not_confused_with_its_successor() {
    let bench = Bench::new("operation-trash-reused");
    bench.delete(&["图/a.png"], None).expect("delete");
    bench.trash("restoreAll", None).expect("restore");
    bench.rename("图/a.png", "改名.png").expect("rename");
    bench.put("图/a.png", "后来的");
    bench.delete(&["图/a.png"], None).expect("delete again");
    let operations = bench.operations();
    let before = bench.files();

    let left = (Some("已经不在回收站里了".to_string()), false);
    assert_eq!(bench.note(&operations[0]), left);
    let undone = bench.back(&operations[0]);
    assert_eq!(undone.changed, 0);
    assert_eq!(reasons(&undone), ["已经不在回收站里了"]);
    assert_eq!(bench.files(), before);
    bench.assert_consistent("撤第一次删除");

    assert_eq!(bench.back(&operations[3]).failures, []);
    assert_eq!(bench.files()["图/a.png"], "后来的");
    bench.assert_consistent("撤第二次删除");
}

/// 彻底删掉以后同名的又删了一个：两件各管各的。
#[test]
fn a_purged_file_does_not_come_back_as_its_successor() {
    let bench = Bench::new("operation-trash-purged");
    bench.delete(&["图/a.png"], None).expect("delete");
    bench
        .delete(&[&bench.in_trash("图/a.png")], Some("permanentDelete"))
        .expect("purge");
    bench.put("图/a.png", "后来的");
    bench.delete(&["图/a.png"], None).expect("delete again");
    let operations = bench.operations();
    let before = bench.files();

    let gone = (Some("已经彻底删掉，回不来".to_string()), false);
    assert_eq!(bench.note(&operations[0]), gone);
    let undone = bench.back(&operations[0]);
    assert_eq!(reasons(&undone), ["已经彻底删掉，回不来"]);
    assert_eq!(bench.files(), before);

    assert_eq!(bench.note(&operations[1]), (None, true));
    assert_eq!(bench.back(&operations[1]).failures, []);
    assert_eq!(bench.files()["图/a.png"], "后来的");
}

/// 文件夹也一样：放回改名的不受影响，后来同名的不会被当成它。
#[test]
fn folders_in_the_trash_are_not_confused_either() {
    for purged in [false, true] {
        let bench = Bench::new("operation-trash-folder");
        bench.delete(&["图"], None).expect("delete");
        if purged {
            bench
                .delete(&[&bench.in_trash("图")], Some("permanentDelete"))
                .expect("purge");
        } else {
            bench.trash("restoreAll", None).expect("restore");
            bench.rename("图", "改名").expect("rename");
        }
        bench.put("图/新.png", "后来的");
        bench.delete(&["图"], None).expect("delete again");
        let operations = bench.operations();
        let before = bench.files();
        let undone = bench.back(&operations[0]);
        assert_eq!((undone.changed, undone.failures.len()), (0, 1), "{purged}");
        assert_eq!(bench.files(), before, "{purged}");
        let last = operations.last().expect("第二次删除");
        assert_eq!(bench.back(last).failures, [], "{purged}");
        assert_eq!(bench.files()["图/新.png"], "后来的", "{purged}");
        if !purged {
            bench.assert_consistent("文件夹");
        }
    }
}

/// 重做「收进来」也要核对：回收站里那个位置换了内容就不拿。
#[test]
fn a_replaced_file_in_the_trash_is_left_there() {
    let bench = Bench::new("operation-trash-replaced");
    bench.import("别处");
    assert_eq!(bench.undo().failures, []);
    let before = bench.files();
    let place = repository_trash_dir(&bench.folder).join(bench.in_trash("别处/新一.png"));
    fs::write(place, "被换掉了的内容").expect("replace");
    let redone = bench.redo();
    assert_eq!(redone.changed, 2);
    assert_eq!(reasons(&redone), ["回收站里的已经不是当时那一个，没有动它"]);
    assert!(!bench.files().contains_key("别处/新一.png"));
    assert_eq!(bench.undo().failures, []);
    assert_eq!(bench.files(), before);
}

/// 回收站里看到的还是原来的名字。
#[test]
fn trash_shows_original_names() {
    let bench = Bench::new("operation-trash-names");
    bench.delete(&["别处/d.png", "图"], None).expect("delete");
    let listed = |path: &str| {
        let snapshot = bench
            .state
            .load_file_browser(FileBrowserRequest {
                repo_id: bench.repo_id.clone(),
                directory_path: Some(path.to_string()),
                include_tree: Some(false),
                special_location: Some("trash".to_string()),
                offset: None,
                limit: None,
                sort: None,
            })
            .expect("trash");
        let entries = snapshot.entries.into_iter();
        entries.map(|entry| entry.name).collect::<Vec<_>>()
    };
    assert_eq!(listed(""), ["别处", "图"]);
    assert_eq!(listed("别处"), ["d.png"]);
    assert_eq!(listed(&bench.in_trash("图")), ["内", "a.png", "b.png"]);
}

/// 复制来的文件夹后来放进了别的、改过里面的：只收没变过的，其余留下并说明；重做、再撤都对得上。
#[test]
fn a_copied_folder_only_takes_back_what_did_not_change() {
    let bench = Bench::new("operation-folder-changed");
    let before = bench.files();
    bench.copy(&["图"], "别处");
    bench.put("别处/图/a.png", "改过的内容");
    bench.put("别处/图/内/后来.png", "后来的");
    let whole = bench.files();
    let undone = bench.undo();
    assert_eq!(undone.changed, 2);
    let mut why = reasons(&undone);
    why.sort_unstable();
    assert_eq!(
        why,
        ["内容之后又改过，没有动它", "后来放进去的 1 项留着没有动"]
    );
    let mut left = before.clone();
    left.extend(
        [
            ("别处/图/", ""),
            ("别处/图/a.png", "改过的内容"),
            ("别处/图/内/", ""),
            ("别处/图/内/后来.png", "后来的"),
        ]
        .map(|(path, content)| (path.to_string(), content.to_string())),
    );
    assert_eq!(bench.files(), left);
    let listed = &bench.list()[0];
    assert_eq!(
        listed.note.as_deref(),
        Some("1 项没有退回：内容之后又改过，没有动它")
    );
    assert!(
        listed.summary.starts_with("把「图」复制到"),
        "{}",
        listed.summary
    );
    assert_eq!(listed.total, 1, "拆开以后还是一项");
    assert_eq!(bench.redo().failures, []);
    assert_eq!(bench.files(), whole);
    assert_eq!(bench.list()[0].total, 1);
    bench.undo();
    assert_eq!(bench.files(), left);
}

/// 收进来的文件夹没变过时整个进回收站；只多了一个文件时，别的都收走，文件夹留给它。
#[test]
fn an_imported_folder_keeps_what_was_added_later() {
    let bench = Bench::new("operation-folder-added");
    let before = bench.files();
    bench.import("别处");
    assert_eq!(bench.undo().failures, []);
    assert_eq!(bench.files(), before);
    assert_eq!(bench.redo().failures, []);

    bench.put("别处/整个/后来.png", "后来的");
    let undone = bench.undo();
    assert_eq!(undone.changed, 3);
    assert_eq!(reasons(&undone), ["后来放进去的 1 项留着没有动"]);
    let mut left = before;
    left.insert("别处/整个/".to_string(), String::new());
    left.insert("别处/整个/后来.png".to_string(), "后来的".to_string());
    assert_eq!(bench.files(), left);
    assert!(bench.list().is_empty(), "收进来的都退回了");
}

/// 收的途中一个个报过来的，之后用户改过的、自己放进去的，收尾时都认得出来。
#[test]
fn files_reported_while_importing_are_judged_as_they_were_then() {
    let bench = Bench::new("operation-placed");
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
        .expect(&[Expected::new("包", true), Expected::file("单个.txt")])
        .expect("expect");
    for path in ["包/一.txt", "包/里/二.txt", "单个.txt"] {
        let file = bench.folder.join(path);
        fs::create_dir_all(file.parent().expect("parent")).expect("folder");
        fs::write(file, path).expect("write");
        operation.placed(path).expect("placed");
    }
    operation.pause();
    bench.put("包/一.txt", "用户改过");
    bench.put("单个.txt", "用户也改过");
    bench.put("包/我的.txt", "用户放的");
    operation.resume().expect("resume");
    operation.settle().expect("settle");
    operation.finish(None).expect("finish");
    let undone = bench.undo();
    assert_eq!((undone.changed, undone.failures.len()), (1, 3));
    let mut left = before;
    left.extend(
        [
            ("包/", ""),
            ("包/一.txt", "用户改过"),
            ("包/我的.txt", "用户放的"),
            ("单个.txt", "用户也改过"),
        ]
        .map(|(path, content)| (path.to_string(), content.to_string())),
    );
    assert_eq!(bench.files(), left);
}

/// 选中里混着文件夹和文件时「去掉文件夹」还是一件事，一次撤完。
#[test]
fn flattening_a_folder_together_with_files_is_one_operation() {
    let bench = Bench::new("operation-flatten-mixed");
    let before = bench.files();
    bench
        .delete(&["图/内", "图/b.png"], Some("moveToParent"))
        .expect("flatten");
    let after = bench.files();
    assert!(after.contains_key("图/c.png") && !after.contains_key("图/b.png"));
    let listed = bench.list();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        listed[0].summary,
        "去掉了文件夹「内」，删了「b.png」到回收站"
    );
    assert_eq!(bench.undo().failures, []);
    assert_eq!(bench.files(), before);
    bench.assert_consistent("撤销");
    assert_eq!(bench.redo().failures, []);
    assert_eq!(bench.files(), after);
}

/// 放回空文件夹而原处已有同名文件夹：合并掉，回收站里不留；别的删掉的空文件夹不跟着没。
#[test]
fn restoring_an_empty_folder_onto_an_existing_one_clears_it() {
    let bench = Bench::new("operation-restore-empty");
    fs::create_dir_all(bench.folder.join("空的/里")).expect("folder");
    fs::create_dir_all(bench.folder.join("另一个")).expect("folder");
    bench.delete(&["空的", "另一个"], None).expect("delete");
    fs::create_dir_all(bench.folder.join("空的/里")).expect("folder");
    let place = bench.in_trash("空的");
    bench.trash("restore", Some(&place)).expect("restore");
    let trash = repository_trash_dir(&bench.folder);
    assert!(!trash.join(&place).exists());
    let manifest = load_trash_manifest(&bench.folder).expect("manifest");
    let left = manifest.entries.iter().map(|entry| &entry.original_path);
    assert_eq!(left.collect::<Vec<_>>(), ["另一个"]);
    assert!(trash.join(bench.in_trash("另一个")).is_dir());
}

/// 问过这么多次以后取消。
pub(super) struct After(pub(super) std::sync::atomic::AtomicUsize);

impl CancellationCheck for After {
    fn is_cancelled(&self) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        self.0
            .fetch_update(Relaxed, Relaxed, |left| left.checked_sub(1))
            .is_err()
    }
}

/// 重做整理计划中途取消：Ctrl+Z 退的就是它，Ctrl+Y 不会卡在它上面。
#[test]
fn a_cancelled_redo_of_an_organize_plan_can_be_undone() {
    let bench = Bench::new("operation-redo-cancelled");
    bench.rename("别处/d.png", "先做的.png").expect("rename");
    let before = bench.files();
    let paths = ["图/a.png", "图/b.png"].map(str::to_string).to_vec();
    let items = bench
        .state
        .preview_organize(OrganizePreviewRequest {
            repo_id: bench.repo_id.clone(),
            paths,
            template: "整理/{name}".to_string(),
        })
        .expect("preview")
        .items;
    let items = items.into_iter().map(|item| OrganizeConfirmedItem {
        path: item.path,
        to_path: item.to_path.expect("新位置"),
        size_bytes: item.size_bytes,
        modified_at: item.modified_at,
    });
    let plan = bench
        .state
        .run_organize(
            OrganizeRunRequest {
                repo_id: bench.repo_id.clone(),
                template: "整理/{name}".to_string(),
                items: items.collect(),
            },
            &NeverCancelled,
            &mut |_| Ok(()),
        )
        .expect("organize")
        .plan_id;
    assert_eq!(bench.undo().failures, []);
    let request = OperationRequest {
        repo_id: bench.repo_id.clone(),
        action: OperationAction::Redo,
        operation_id: None,
    };
    bench
        .state
        .apply_operation(request, &After(2.into()), &mut |_| Ok(()))
        .expect_err("取消");
    assert_ne!(bench.files(), before, "已经移了一个");

    assert!(bench.redo().operation.is_none(), "没有能重做的了");
    let undone = bench.undo().operation.expect("退的是整理计划");
    assert_eq!(undone.operation_id, plan);
    assert_eq!(bench.files(), before);
    bench.assert_consistent("退回");
    apply(&bench.state, &bench.repo_id, OperationAction::Undo, None).expect("再撤前一件");
    assert_eq!(bench.files()["别处/d.png"], "别处/d.png");
}
