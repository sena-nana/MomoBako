//! 并很多组、撤销很多组时让出写锁：别的操作进得来，撤销和恢复不会碰做到一半的这件事，先后次序也说得通。

use std::cell::{Cell, RefCell};

use super::library_tests::Shelf;
use super::merge_tests::*;
use super::*;
use crate::services::repository::collections::{always_slice, OrderTask};
use crate::services::repository::operation::rest_at_every_step;

/// 让出写锁的时候做一下别的，数着让了几次。
struct Between<'a> {
    rests: Cell<usize>,
    held: Cell<bool>,
    outside: RefCell<Box<dyn FnMut(usize) + 'a>>,
}

impl<'a> Between<'a> {
    fn new(outside: impl FnMut(usize) + 'a) -> Self {
        Self {
            rests: Cell::new(0),
            held: Cell::new(false),
            outside: RefCell::new(Box::new(outside)),
        }
    }
}

impl WriteHold for Between<'_> {
    fn hold(&self, work: &mut dyn FnMut() -> Result<(), String>) -> Result<(), String> {
        assert!(!self.held.replace(true), "写锁占着又要占");
        let done = work();
        self.held.set(false);
        done
    }

    fn outside(&self, work: &mut dyn FnMut()) -> Result<(), String> {
        assert!(self.held.replace(false), "没占着写锁就让");
        // 同步里面还会再占，别在那时候又插进来。
        if let Ok(mut outside) = self.outside.try_borrow_mut() {
            self.rests.set(self.rests.get() + 1);
            outside(self.rests.get());
        }
        work();
        self.held.set(true);
        Ok(())
    }
}

/// `count` 组各两份，和一个不相干的文件。
fn pairs(label: &str, count: usize) -> (Shelf, Vec<DuplicateMergeGroup>) {
    let names: Vec<_> = (0..count)
        .map(|at| {
            (
                format!("一/{at}.txt"),
                format!("二/{at}.txt"),
                format!("第 {at} 组"),
            )
        })
        .collect();
    let mut files: Vec<(&str, &str)> = vec![("别的.txt", "别的")];
    for (one, two, content) in &names {
        files.extend([(one.as_str(), content.as_str()), (two, content)]);
    }
    let shelf = Shelf::new(label, &files);
    let groups = names.iter().map(|(one, two, _)| group(&shelf, one, &[two]));
    let groups = groups.collect();
    (shelf, groups)
}

fn rename(shelf: &Shelf, path: &str, name: &str) {
    let request = FileRenameRequest {
        repo_id: shelf.repo_id.clone(),
        path: path.to_string(),
        new_name: name.to_string(),
        expected: Vec::new(),
    };
    shelf.state.rename_entry(request).expect("改名");
}

fn apply(
    shelf: &Shelf,
    action: OperationAction,
    turn: &dyn WriteHold,
) -> Result<OperationOutcome, String> {
    let request = OperationRequest {
        repo_id: shelf.repo_id.clone(),
        action,
        operation_id: None,
    };
    shelf
        .state
        .apply_operation(request, turn, &NeverCancelled, &mut |_| Ok(()))
}

#[test]
fn others_get_in_between_groups() {
    let (shelf, groups) = pairs("turn-merge", 4);
    let before = everything(&shelf);
    rest_at_every_step();
    let turn = Between::new(|rest| {
        if rest != 2 {
            return;
        }
        rename(&shelf, "别的.txt", "改了名.txt");
        shelf.sync();
        // 做到一半的这件事不能撤，也不能当成断掉的替它做完。
        let refused = apply(&shelf, OperationAction::Undo, &Alone);
        assert!(refused.expect_err("还没做完").contains("没做完"));
        shelf
            .state
            .recover_operations(&shelf.repo_id, &Alone)
            .expect("别的窗口来恢复");
        assert!(shelf.repo_root.join("二/3.txt").exists());
    });
    let request = DuplicateMergeRequest {
        repo_id: shelf.repo_id.clone(),
        groups,
        even_if_needed: false,
    };
    let response = shelf
        .state
        .merge_duplicates(request, &turn, &NeverCancelled, &|_| {})
        .expect("合并");
    assert_eq!((response.merged, response.failures.len()), (4, 0));
    assert!(turn.rests.get() >= 3);
    // 后做完的是合并，先撤它；再撤才是中间那次改名。
    let undone = undo(&shelf, OperationAction::Undo);
    assert_eq!(undone.failures, []);
    assert!(shelf.repo_root.join("二/0.txt").exists());
    assert!(shelf.repo_root.join("改了名.txt").exists());
    assert_eq!(undo(&shelf, OperationAction::Undo).failures, []);
    shelf.sync();
    assert_same(&shelf, &before);
}

/// 合集的次序写到一半时合并：留下的那份替进合集，接在最后，不落在写了一半的中间。
#[test]
fn a_copy_merged_while_its_collection_is_ordered_goes_last() {
    let (shelf, mut groups) = pairs("turn-order", 1);
    for (path, rank) in [("二/0.txt", "a"), ("别的.txt", "k")] {
        collect(&shelf, "c", path, Some(rank));
    }
    always_slice();
    rest_at_every_step();
    let turn = Between::new(|rest| {
        if rest == 1 {
            merge(&shelf, std::mem::take(&mut groups));
        }
    });
    let request = ArrangeRequest {
        repo_id: shelf.repo_id.clone(),
        container: OrderContainer::Collection("c".to_string()),
        move_ids: vec![shelf.id("别的.txt")],
        before: Some(shelf.id("二/0.txt")),
        sort: vec![SearchSort::ascending("path")],
        seed: None,
    };
    let task = OrderTask {
        state: &shelf.state,
        cancellation: &NeverCancelled,
        report: &|_| {},
        held: &|work| turn.hold(&mut || work(&turn)),
    };
    task.run(OrderChange::Arrange(request)).expect("排");
    assert!(turn.rests.get() > 0);
    let sql = "SELECT group_concat(path) FROM (
                 SELECT path FROM placements JOIN assets USING (asset_id)
                 WHERE container_id = 'c' ORDER BY rank)";
    let order = shelf
        .open()
        .query_row(sql, [], |row| row.get::<_, String>(0));
    assert_eq!(order.expect("次序"), "别的.txt,一/0.txt");
}

/// 撤销也让；这时候又做了新的事，撤着的就不能再重做。
#[test]
fn a_new_action_during_an_undo_drops_the_redo() {
    for meddle in [false, true] {
        let (shelf, groups) = pairs("turn-undo", 4);
        merge(&shelf, groups);
        rest_at_every_step();
        let turn = Between::new(|rest| {
            if rest == 2 && meddle {
                rename(&shelf, "别的.txt", "改了名.txt");
            }
        });
        let mut outcome = None;
        turn.hold(&mut || {
            outcome = Some(apply(&shelf, OperationAction::Undo, &turn)?);
            Ok(())
        })
        .expect("撤销");
        assert_eq!(outcome.expect("结果").failures, []);
        assert!(turn.rests.get() >= 3, "{}", turn.rests.get());
        for at in 0..4 {
            assert!(shelf.repo_root.join(format!("二/{at}.txt")).exists());
        }
        let redone = undo(&shelf, OperationAction::Redo);
        assert_eq!(redone.operation.is_some(), !meddle);
        assert_eq!(shelf.repo_root.join("二/0.txt").exists(), meddle);
    }
}

/// 让出去的时候用户改了后面一组的文件，那一组不动，别的照并。
#[test]
fn a_file_changed_while_resting_is_checked_again() {
    let (shelf, groups) = pairs("turn-changed", 3);
    rest_at_every_step();
    let turn = Between::new(|rest| {
        if rest == 1 {
            fs::write(shelf.repo_root.join("二/2.txt"), "用户新写的").expect("改文件");
        }
    });
    let request = DuplicateMergeRequest {
        repo_id: shelf.repo_id.clone(),
        groups,
        even_if_needed: false,
    };
    let response = shelf
        .state
        .merge_duplicates(request, &turn, &NeverCancelled, &|_| {})
        .expect("合并");
    assert_eq!((response.merged, response.failures.len()), (2, 1));
    assert!(shelf.repo_root.join("二/2.txt").exists());
    assert_eq!(undo(&shelf, OperationAction::Undo).failures, []);
    assert!(shelf.repo_root.join("二/0.txt").exists());
}
