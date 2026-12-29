//! 并完以后又撤、又重做、断过、清空过回收站的测试：一组要么都做、要么都不做，用户后来改的一样不丢。

use std::panic::{catch_unwind, AssertUnwindSafe};

use super::super::test_support::*;
use super::library_tests::Shelf;
use super::merge_tests::*;
use super::*;
use serde_json::json;

/// 用户后来动了一组里的哪一份。
#[derive(Debug, Clone, Copy)]
enum Later {
    DropEdited,
    KeepEdited,
    KeepGone,
}

const LATER: [Later; 3] = [Later::DropEdited, Later::KeepEdited, Later::KeepGone];

impl Later {
    fn happen(self, shelf: &Shelf) {
        let at = |path: &str| shelf.repo_root.join(path);
        match self {
            Self::DropEdited => fs::write(at(DROP), "用户新写的内容").expect("改文件"),
            Self::KeepEdited => fs::write(at(KEEP), "用户新写的内容").expect("改文件"),
            Self::KeepGone => fs::remove_file(at(KEEP)).expect("删文件"),
        }
    }
}

/// 两组，第二组和用户动的那一组不相干。
fn two_groups(label: &str) -> (Shelf, Vec<DuplicateMergeGroup>) {
    let shelf = furnished(label);
    fs::create_dir_all(shelf.repo_root.join("丙")).expect("建文件夹");
    for path in ["丙/一.txt", "丙/二.txt"] {
        fs::write(shelf.repo_root.join(path), "又一组").expect("写文件");
    }
    shelf.sync();
    tag(&shelf, "丙/二.txt", &["丙的"]);
    let groups = vec![
        group(&shelf, KEEP, &[DROP]),
        group(&shelf, "丙/一.txt", &["丙/二.txt"]),
    ];
    (shelf, groups)
}

/// 重做以前整组重新核对：有一份改过、没了，这一组什么都不做，别的组照做。
#[test]
fn a_redo_leaves_a_group_that_changed_alone() {
    for later in LATER {
        let (shelf, groups) = two_groups("redo-checked");
        merge(&shelf, groups);
        assert_eq!(undo(&shelf, OperationAction::Undo).failures, []);
        later.happen(&shelf);
        shelf.sync();
        let rating = metadata(&shelf, DROP)["rating"].clone();
        let redone = undo(&shelf, OperationAction::Redo);
        assert_eq!(redone.failures.len(), 1, "{later:?} {:?}", redone.failures);
        assert!(shelf.repo_root.join(DROP).exists(), "{later:?}");
        assert!(!shelf.repo_root.join("丙/二.txt").exists(), "{later:?}");
        assert_eq!(metadata(&shelf, DROP)["rating"], rating);
        assert_eq!(placed(&shelf, DROP), 3, "{later:?}");
        if !matches!(later, Later::KeepGone) {
            assert_eq!(metadata(&shelf, KEEP)["rating"], json!(0), "{later:?}");
            assert_eq!(placed(&shelf, KEEP), 2, "{later:?}");
        }
        // 做成的那一组照样能撤。
        assert_eq!(undo(&shelf, OperationAction::Undo).failures, []);
        assert!(shelf.repo_root.join("丙/二.txt").exists());
    }
}

/// 一件素材在几个合集里。
fn placed(shelf: &Shelf, path: &str) -> i64 {
    let sql = "SELECT COUNT(*) FROM placements JOIN assets USING (asset_id) WHERE path = ?1";
    let count = shelf.open().query_row(sql, [path], |row| row.get(0));
    count.expect("数")
}

/// 断在登记以后、移文件以前，重新打开以前用户又动了文件：整组不做，已经接过去的退回来。
#[test]
fn recovery_checks_the_group_before_going_on() {
    for later in LATER {
        let (shelf, groups) = two_groups("recover-checked");
        set_operation_crash(Some(("recorded", 0)));
        assert!(catch_unwind(AssertUnwindSafe(|| merge(&shelf, groups))).is_err());
        set_operation_crash(None);
        later.happen(&shelf);
        shelf
            .state
            .recover_operations(&shelf.repo_id, &Alone)
            .expect("恢复");
        assert!(shelf.repo_root.join(DROP).exists(), "{later:?}");
        assert_eq!(metadata(&shelf, KEEP)["rating"], json!(0), "{later:?}");
        assert_eq!((placed(&shelf, KEEP), placed(&shelf, DROP)), (2, 3));
        let listed = shelf.state.list_operations(&shelf.repo_id).expect("清单");
        assert!(listed.is_empty(), "{later:?}");
    }
}

/// 恢复时有一个文件移不进回收站：这一组连同已经移进去的都退回来，不停在并一半的样子。
#[test]
fn recovery_puts_back_a_group_it_cannot_finish() {
    let files = [
        ("一/a.txt", "一样"),
        ("二/a.txt", "一样"),
        ("三/a.txt", "一样"),
    ];
    let shelf = Shelf::new("recover-stuck", &files);
    tag(&shelf, "二/a.txt", &["标签"]);
    let before = everything(&shelf);
    set_operation_crash(Some(("recorded", 1)));
    let groups = vec![group(&shelf, "一/a.txt", &["二/a.txt", "三/a.txt"])];
    assert!(catch_unwind(AssertUnwindSafe(|| merge(&shelf, groups))).is_err());
    set_operation_crash(None);
    // 头一份已经在回收站里了，另一份不见了。
    assert!(!shelf.repo_root.join("二/a.txt").exists());
    let (gone, aside) = (shelf.repo_root.join("三/a.txt"), shelf.root.join("拿走的"));
    fs::rename(&gone, &aside).expect("拿走");
    shelf
        .state
        .recover_operations(&shelf.repo_id, &Alone)
        .expect("恢复");
    assert!(shelf.repo_root.join("二/a.txt").exists());
    fs::rename(aside, gone).expect("放回来");
    shelf.sync();
    assert_same(&shelf, &before);
}

/// 回收站里这些文件彻底没了，按内容认。
fn lose_from_trash(shelf: &Shelf, content: &str) {
    let mut lost = 0;
    let mut folders = vec![repository_trash_dir(&shelf.repo_root)];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).expect("回收站").flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if fs::read_to_string(&path).is_ok_and(|text| text == content) {
                fs::remove_file(path).expect("删掉");
                lost += 1;
            }
        }
    }
    assert!(lost > 0);
}

fn last(shelf: &Shelf) -> OperationSummary {
    let listed = shelf.state.list_operations(&shelf.repo_id).expect("清单");
    listed.into_iter().next().expect("最近一件")
}

/// 清空回收站以后撤：文件回不来的组，接过来的标签、评分、合集都留着；全都回不来就不能撤。
#[test]
fn what_was_handed_over_stays_when_the_file_is_gone_for_good() {
    let (shelf, groups) = two_groups("undo-emptied");
    merge(&shelf, groups);
    lose_from_trash(&shelf, "一样");
    assert!(last(&shelf).can_undo, "还有一组能撤");
    let undone = undo(&shelf, OperationAction::Undo);
    assert!(!undone.failures.is_empty());
    let kept = metadata(&shelf, KEEP);
    assert_eq!(kept["rating"], json!(4));
    assert_eq!(kept["tagGroups"], json!(["人物", "参考"]));
    assert_eq!(placed(&shelf, KEEP), 3);
    assert!(shelf.repo_root.join("丙/二.txt").exists());
    assert_ne!(
        metadata(&shelf, "丙/一.txt").get("tagGroups"),
        Some(&json!(["丙的"]))
    );
    let left = last(&shelf);
    assert!(!left.can_undo, "{:?}", left.note);
    // 再撤一次什么也不动。
    let request = OperationRequest {
        repo_id: shelf.repo_id.clone(),
        action: OperationAction::Undo,
        operation_id: Some(left.operation_id),
    };
    let again = shelf
        .state
        .apply_operation(request, &Alone, &NeverCancelled, &mut |_| Ok(()))
        .expect("再撤");
    assert_eq!(again.changed, 0);
    assert_eq!(metadata(&shelf, KEEP)["rating"], json!(4));
}

#[test]
fn nothing_can_be_undone_when_every_file_is_gone() {
    let (shelf, groups) = two_groups("undo-all-gone");
    merge(&shelf, groups);
    lose_from_trash(&shelf, "一样");
    lose_from_trash(&shelf, "又一组");
    let left = last(&shelf);
    assert!(!left.can_undo, "{:?}", left.note);
    let before = everything(&shelf);
    assert_eq!(undo(&shelf, OperationAction::Undo).changed, 0);
    assert_same(&shelf, &before);
}

/// 同一组里只有一份回得来：它和它自己的合集位置回来，留下的那份上接过来的都留着。
#[test]
fn a_copy_that_comes_back_alone_brings_only_its_own() {
    let shelf = furnished("undo-partly");
    let second = "丙/图 (2).txt";
    fs::create_dir_all(shelf.repo_root.join("丙")).expect("建文件夹");
    fs::write(shelf.repo_root.join(second), "一样").expect("写文件");
    shelf.sync();
    tag(&shelf, second, &["丙的"]);
    collect(&shelf, "合集四", second, Some("Q"));
    let before = placed(&shelf, KEEP);
    merge(&shelf, vec![group(&shelf, KEEP, &[DROP, second])]);
    assert_eq!(placed(&shelf, KEEP), before + 2);
    // 只弄丢 DROP 的那一份。
    let trashed = load_trash_manifest(&shelf.repo_root).expect("清单").entries;
    let trashed = trashed.iter().find(|entry| entry.original_path == DROP);
    let place = repository_trash_dir(&shelf.repo_root).join(&trashed.expect("那份").trash_path);
    fs::remove_file(place).expect("删掉");

    let undone = undo(&shelf, OperationAction::Undo);
    assert!(!undone.failures.is_empty());
    assert!(shelf.repo_root.join(second).exists());
    assert!(!shelf.repo_root.join(DROP).exists());
    assert_eq!(placed(&shelf, second), 1);
    assert_eq!(placed(&shelf, KEEP), before + 2);
    let kept = metadata(&shelf, KEEP);
    assert_eq!(kept["rating"], json!(4));
    assert_eq!(kept["tagGroups"], json!(["人物", "参考", "丙的"]));
    assert!(!last(&shelf).can_undo);
    // 重做把回来的那一份再并过去。
    assert_eq!(undo(&shelf, OperationAction::Redo).failures, []);
    assert!(!shelf.repo_root.join(second).exists());
    assert_eq!(
        (placed(&shelf, second), placed(&shelf, KEEP)),
        (0, before + 2)
    );
}

/// 符号链接不是另一份：不列出来，也并不了，链接指着的真文件留着。
#[cfg(unix)]
#[test]
fn a_symbolic_link_is_not_a_copy() {
    use std::os::unix::fs::symlink;
    let shelf = Shelf::new(
        "same-symlink",
        &[("真/图.txt", "内容"), ("别的.txt", "别的")],
    );
    let real = shelf.repo_root.join("真/图.txt");
    symlink(&real, shelf.repo_root.join("链接.txt")).expect("链接");
    symlink(shelf.repo_root.join("真"), shelf.repo_root.join("链接夹")).expect("链接");
    shelf.sync();
    let same = shelf.state.list_same(&shelf.repo_id).expect("找一样的");
    assert!(same.groups.is_empty(), "{:?}", same.groups);
    for (keep, drop) in [("真/图.txt", "链接.txt"), ("链接.txt", "真/图.txt")] {
        let response = merge(&shelf, vec![group(&shelf, keep, &[drop])]);
        assert_eq!((response.merged, response.failures.len()), (0, 1));
    }
    assert!(real.exists() && shelf.repo_root.join("链接.txt").exists());
}
