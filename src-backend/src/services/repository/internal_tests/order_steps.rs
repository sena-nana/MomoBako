//! 整批次序分批写、分批撤的时候别人进来：新放进合集的、新放进文件夹的都接在最后；撤销、重做、断电以后收拾也让出
//! 写锁，断在哪一步都接得上。

use super::collections::{members, save};
use super::operation::{apply, Bench};
use super::*;
use crate::services::repository::collections::{always_slice, OrderTask};
use crate::services::repository::operation::{recover_operations, rest_at_every_step};
use crate::services::repository::test_support::set_operation_crash;
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};

/// 每次让出写锁时来一次，告诉它是第几次。
pub(super) struct Visitor<'a>(pub(super) Cell<usize>, Box<dyn Fn(usize) + 'a>);

impl WriteHold for Visitor<'_> {
    fn hold(&self, work: &mut dyn FnMut() -> Result<(), String>) -> Result<(), String> {
        work()
    }

    fn outside(&self, work: &mut dyn FnMut()) -> Result<(), String> {
        work();
        let visit = self.0.replace(self.0.get() + 1);
        (self.1)(visit);
        Ok(())
    }
}

pub(super) fn visitor<'a>(visit: impl Fn(usize) + 'a) -> Visitor<'a> {
    Visitor(Cell::new(0), Box::new(visit))
}

/// 没有人进来，只数让了几次。
pub(super) fn nobody() -> Visitor<'static> {
    visitor(|_| {})
}

pub(super) fn sliced(name: &str) -> Bench {
    always_slice();
    rest_at_every_step();
    Bench::new(name)
}

fn paths(bench: &Bench, query: EntryQuery) -> Vec<String> {
    let query = EntryQuery {
        sort: vec![SearchSort::ascending("manual")],
        ..query
    };
    let found = bench.state.list_entries(&bench.repo_id, query, None);
    let rows = found.expect("list").list.rows.into_iter();
    rows.map(|row| row.path).collect()
}

fn in_folder(bench: &Bench) -> Vec<String> {
    let within = Condition::field("asset.folder", "within", json!("图"));
    paths(bench, EntryQuery::of(within))
}

pub(super) fn in_collection(bench: &Bench, id: &str) -> Vec<String> {
    let query = EntryQuery {
        collection_id: Some(id.to_string()),
        ..EntryQuery::default()
    };
    paths(bench, query)
}

/// 头一次把 `moved` 拖到 `before` 前面，别的照名称补。
pub(super) fn drag(
    bench: &Bench,
    place: &OrderContainer,
    (moved, before): (&str, &str),
    turn: &dyn WriteHold,
) -> Result<(), String> {
    let request = ArrangeRequest {
        repo_id: bench.repo_id.clone(),
        container: place.clone(),
        move_ids: vec![bench.id(moved).to_string()],
        before: Some(bench.id(before).to_string()),
        sort: vec![SearchSort::ascending("path")],
        seed: None,
    };
    change(bench, OrderChange::Arrange(request), turn)
}

fn change(bench: &Bench, change: OrderChange, turn: &dyn WriteHold) -> Result<(), String> {
    let task = OrderTask {
        state: &bench.state,
        cancellation: &NeverCancelled,
        report: &|_| {},
        held: &|work| work(turn),
    };
    task.run(change)
}

pub(super) fn go(bench: &Bench, action: OperationAction, turn: &dyn WriteHold) -> OperationOutcome {
    let request = OperationRequest {
        repo_id: bench.repo_id.clone(),
        action,
        operation_id: None,
    };
    let applied = (bench.state).apply_operation(request, turn, &NeverCancelled, &mut |_| Ok(()));
    let outcome = applied.expect("apply");
    assert_eq!(outcome.failures, []);
    outcome
}

fn create(bench: &Bench, name: &str) {
    let request = FileCreateRequest {
        repo_id: bench.repo_id.clone(),
        parent_path: Some("图".to_string()),
        name: name.to_string(),
    };
    bench.state.create_file(request).expect("新文件");
}

/// 合集里从前到后，次序和名字正好倒着，照名字补的时候好几件要换位置。
pub(super) const INSIDE: [&str; 4] = ["图/内/c.png", "图/b.png", "图/a.png", "别处/d.png"];
/// 照名字补好、再把 a 拖到 d 前面以后。
pub(super) const DRAGGED: [&str; 4] = ["图/a.png", "别处/d.png", "图/b.png", "图/内/c.png"];

/// 正照名字看着的一个合集，里面有 [`INSIDE`]。
pub(super) fn full(bench: &Bench) -> (String, OrderContainer) {
    let id = save(bench, "甲", None).collection_id;
    members(bench, &id, &INSIDE, &[]);
    let place = OrderContainer::Collection(id.clone());
    let plain = ManualOrderRequest {
        repo_id: bench.repo_id.clone(),
        container: place.clone(),
        on: false,
        sort: vec![SearchSort::ascending("path")],
        seed: None,
    };
    change(bench, OrderChange::SetManual(plain), &nobody()).expect("照名字看");
    (id, place)
}

/// 新建一个文件，放进合集。
fn put(bench: &Bench, id: &str, name: &str) {
    create(bench, name);
    let connection = grouping::open(&bench.state, &bench.repo_id);
    let sql = "SELECT asset_id FROM assets WHERE path = ?1";
    let path = format!("图/{name}");
    let fresh = connection.query_row(sql, [path], |row| row.get(0));
    let request = CollectionMembersRequest {
        repo_id: bench.repo_id.clone(),
        collection_id: id.to_string(),
        add: vec![fresh.expect("素材")],
        remove: Vec::new(),
    };
    let added = bench.state.set_collection_members(request);
    assert_eq!(added.expect("放进去").added, 1);
}

/// `at` 从头试到尾，每次让出写锁的时候都有人进来过。
pub(super) fn at_every_rest(least: usize, run: impl Fn(usize) -> usize) {
    let mut at = 0;
    while run(at) > at + 1 {
        at += 1;
    }
    assert!(at + 1 >= least, "只让了 {} 次", at + 1);
}

/// 写的途中先后放进来两件：都在最后，先来的在前。
#[test]
fn members_added_midway_go_last() {
    at_every_rest(2, |at| {
        let bench = sliced("order-late-members");
        let (id, place) = full(&bench);
        let late = visitor(|visit| {
            if visit == at {
                // 名字在前的后来，不是照名字排的。
                put(&bench, &id, "1.png");
                put(&bench, &id, "0.png");
            }
        });
        drag(&bench, &place, ("图/a.png", "别处/d.png"), &late).expect("拖");
        let expected = [&DRAGGED[..], &["图/1.png", "图/0.png"]].concat();
        assert_eq!(in_collection(&bench, &id), expected, "第 {at} 次");
        late.0.get()
    });
}

/// 撤销和重做的途中放进来的也接在最后。
#[test]
fn members_added_while_undoing_go_last() {
    for action in [OperationAction::Undo, OperationAction::Redo] {
        at_every_rest(2, |at| {
            let bench = sliced("order-late-undo");
            let (id, place) = full(&bench);
            drag(&bench, &place, ("图/a.png", "别处/d.png"), &nobody()).expect("拖");
            if action == OperationAction::Redo {
                go(&bench, OperationAction::Undo, &nobody());
            }
            let late = visitor(|visit| {
                if visit == at {
                    put(&bench, &id, "0.png");
                }
            });
            go(&bench, action, &late);
            let inside = match action {
                OperationAction::Undo => INSIDE,
                OperationAction::Redo => DRAGGED,
            };
            let expected = [&inside[..], &["图/0.png"]].concat();
            assert_eq!(
                in_collection(&bench, &id),
                expected,
                "{action:?} 第 {at} 次"
            );
            late.0.get()
        });
    }
}

/// 写的途中拿出来一件，后来只撤「拿出来」、两件都撤、排次序没排成，放回来的都站在该站的地方，也都能重做。
#[test]
fn a_member_taken_out_midway_returns_to_its_place() {
    let without = |order: &[&str]| -> Vec<String> {
        let left = order.iter().filter(|path| **path != "图/a.png");
        left.map(|path| path.to_string()).collect()
    };
    for ending in ["只撤拿出来", "都撤", "没排成"] {
        at_every_rest(2, |at| {
            let case = format!("{ending} 第 {at} 次");
            let bench = sliced("order-left-midway");
            let (id, place) = full(&bench);
            let stop = AtomicBool::new(false);
            let taken = RefCell::new(String::new());
            let out = visitor(|visit| {
                if visit == at {
                    members(&bench, &id, &[], &["图/a.png"]);
                    *taken.borrow_mut() = bench.list()[0].operation_id.clone();
                    stop.store(ending == "没排成", Ordering::Relaxed);
                }
            });
            struct Stopped<'s>(&'s AtomicBool);
            impl CancellationCheck for Stopped<'_> {
                fn is_cancelled(&self) -> bool {
                    self.0.load(Ordering::Relaxed)
                }
            }
            let moving = ArrangeRequest {
                repo_id: bench.repo_id.clone(),
                container: place.clone(),
                move_ids: vec![bench.id("图/a.png").to_string()],
                before: Some(bench.id("别处/d.png").to_string()),
                sort: vec![SearchSort::ascending("path")],
                seed: None,
            };
            let task = OrderTask {
                state: &bench.state,
                cancellation: &Stopped(&stop),
                report: &|_| {},
                held: &|work| work(&out),
            };
            let done = task.run(OrderChange::Arrange(moving));
            if taken.borrow().is_empty() {
                // 往前走时没有让这么多次，都试过了。
                return at;
            }
            assert_eq!(
                done.is_err(),
                stop.load(Ordering::Relaxed),
                "{case}：{done:?}"
            );
            let before = match stop.load(Ordering::Relaxed) {
                true => &INSIDE,
                false => &DRAGGED,
            };
            assert_eq!(in_collection(&bench, &id), without(before), "{case}");
            if ending == "都撤" {
                go(&bench, OperationAction::Undo, &nobody());
                go(&bench, OperationAction::Undo, &nobody());
                assert_eq!(in_collection(&bench, &id), INSIDE, "{case}");
                go(&bench, OperationAction::Redo, &nobody());
                assert_eq!(in_collection(&bench, &id), without(&INSIDE), "{case}");
                go(&bench, OperationAction::Redo, &nobody());
                assert_eq!(in_collection(&bench, &id), without(&DRAGGED), "{case}");
            } else {
                let back = super::operation::undo_operation;
                let outcome = back(&bench.state, &bench.repo_id, &taken.borrow());
                assert_eq!(outcome.failures, [], "{case}");
                assert_eq!(in_collection(&bench, &id), *before, "{case}");
                go(&bench, OperationAction::Redo, &nobody());
                assert_eq!(in_collection(&bench, &id), without(before), "{case}");
            }
            out.0.get()
        });
    }
}

/// 写到一半文件夹里多了两个文件：都在最后，先来的在前。
#[test]
fn files_added_midway_go_last_in_a_folder() {
    let place = OrderContainer::Folder("图".to_string());
    at_every_rest(2, |at| {
        let bench = sliced("order-late-files");
        let late = visitor(|visit| {
            if visit == at {
                // 收集时间只到秒时也分得出先后。
                create(&bench, "1 先来.png");
                thread::sleep(Duration::from_millis(1_100));
                create(&bench, "0 后来.png");
            }
        });
        drag(&bench, &place, ("图/b.png", "图/a.png"), &late).expect("拖");
        let mut order = in_folder(&bench);
        order.retain(|path| !path.starts_with("图/内"));
        let expected = ["图/b.png", "图/a.png", "图/1 先来.png", "图/0 后来.png"];
        assert_eq!(order, expected, "第 {at} 次");
        late.0.get()
    });
}

/// 撤销、重做一整批次序时让出写锁：别人能做别的；同一个地方再排、再撤一件都要等。
#[test]
fn undoing_an_order_lets_others_in() {
    let place = OrderContainer::Folder("图".to_string());
    let bench = sliced("order-undo-turns");
    drag(&bench, &place, ("图/b.png", "图/a.png"), &nobody()).expect("拖");
    let dragged = in_folder(&bench);
    for action in [OperationAction::Undo, OperationAction::Redo] {
        let refused = RefCell::new(0);
        let between = visitor(|visit| {
            let again = drag(&bench, &place, ("图/b.png", "图/a.png"), &nobody());
            if again.is_err_and(|error| error.contains("还没记完")) {
                *refused.borrow_mut() += 1;
            }
            let busy = apply(&bench.state, &bench.repo_id, OperationAction::Undo, None);
            assert!(busy.is_err());
            // 撤的时候做了新的事就不能再重做，所以只在重做时改名。
            if visit == 0 && action == OperationAction::Redo {
                bench.rename("别处/d.png", "改了名.png").expect("改名");
            }
        });
        go(&bench, action, &between);
        // 两项之间各让一次，次序那一项里有两件，写每一件以前也让。
        assert!(between.0.get() >= 4, "{action:?} 让过：{}", between.0.get());
        assert_eq!(*refused.borrow(), between.0.get(), "{action:?}");
    }
    assert_eq!(in_folder(&bench), dragged);
}

/// 撤到一半、重做到一半断电：下次接着走完，收拾的时候也让出写锁。
#[test]
fn an_undo_cut_short_is_finished_in_turns() {
    let place = OrderContainer::Folder("图".to_string());
    for action in [OperationAction::Undo, OperationAction::Redo] {
        for left in 0..2 {
            let case = format!("{action:?} 写完第 {left} 批");
            let bench = sliced("order-undo-cut");
            let start = in_folder(&bench);
            drag(&bench, &place, ("图/b.png", "图/a.png"), &nobody()).expect("拖");
            let dragged = in_folder(&bench);
            let expected = match action {
                OperationAction::Undo => &start,
                OperationAction::Redo => {
                    go(&bench, OperationAction::Undo, &nobody());
                    &dragged
                }
            };
            set_operation_crash(Some(("stepped", left)));
            let cut = catch_unwind(AssertUnwindSafe(|| go(&bench, action, &nobody())));
            assert!(cut.is_err(), "{case}");
            let turns = nobody();
            recover_operations(&bench.state, &bench.repo_id, &turns).expect("收拾");
            assert!(turns.0.get() > 0, "{case}：收拾时也让");
            assert_eq!(in_folder(&bench), *expected, "{case}");
            let done = bench.list().len();
            assert_eq!(done, usize::from(action == OperationAction::Redo), "{case}");
            // 收拾好以后还能照常来回。
            let back = match action {
                OperationAction::Undo => OperationAction::Redo,
                OperationAction::Redo => OperationAction::Undo,
            };
            go(&bench, back, &nobody());
        }
    }
}

/// 照手动的看着、整批重新隔开过的：撤销时换次序的一起换，谁也看不到乱着的一半。
#[test]
fn an_order_on_view_is_undone_at_once() {
    let bench = sliced("order-undo-on-view");
    let (id, place) = full(&bench);
    drag(&bench, &place, ("图/a.png", "别处/d.png"), &nobody()).expect("拖");
    let connection = grouping::open(&bench.state, &bench.repo_id);
    // 换成都一样的次序，再排时只能整批重新隔开。
    let same = "UPDATE placements SET rank = 'V'";
    connection.execute(same, []).expect("一样");
    let before = in_collection(&bench, &id);
    drag(&bench, &place, (&before[3], &before[0]), &nobody()).expect("再拖");
    let after = in_collection(&bench, &id);
    assert_ne!(before, after);
    let watched = visitor(|_| {
        let now = in_collection(&bench, &id);
        assert!(now == before || now == after, "乱着的一半：{now:?}");
    });
    go(&bench, OperationAction::Undo, &watched);
    assert!(watched.0.get() > 0);
    assert_eq!(in_collection(&bench, &id), before);
    go(&bench, OperationAction::Redo, &watched);
    assert_eq!(in_collection(&bench, &id), after);
}

/// 直接问一次，做没做成都照样交回。
fn asked(
    bench: &Bench,
    action: OperationAction,
    turn: &dyn WriteHold,
) -> Result<OperationOutcome, String> {
    let request = OperationRequest {
        repo_id: bench.repo_id.clone(),
        action,
        operation_id: None,
    };
    (bench.state).apply_operation(request, turn, &NeverCancelled, &mut |_| Ok(()))
}

/// 写、撤、重做的途中拿出来又放回去的那件在最后，别的照样；断在半路也一样。
#[test]
fn a_member_put_back_midway_stays_last() {
    taken_out_midway(true);
}

/// 途中只拿出来的，往回撤、往前重做每一步都对得上。
#[test]
fn a_member_taken_out_midway_steps_back_and_forth() {
    taken_out_midway(false);
}

/// 写、撤、重做的途中拿出一件，`back` 是接着又放回去。以后一步步撤到底，再一步步重做回来，每一步都做成。
fn taken_out_midway(back: bool) {
    for way in [
        None,
        Some(OperationAction::Undo),
        Some(OperationAction::Redo),
    ] {
        for cut in [false, true] {
            at_every_rest(2, |at| {
                let case = format!("{way:?} 第 {at} 次，断电 {cut}");
                let bench = sliced("order-put-back");
                let (id, place) = full(&bench);
                let moved = ("图/a.png", "别处/d.png");
                if way.is_some() {
                    drag(&bench, &place, moved, &nobody()).expect("拖");
                }
                if way == Some(OperationAction::Redo) {
                    go(&bench, OperationAction::Undo, &nobody());
                }
                let come = visitor(|visit| {
                    if visit == at {
                        members(&bench, &id, &[], &["图/b.png"]);
                        if back {
                            members(&bench, &id, &["图/b.png"], &[]);
                        }
                        if cut {
                            let point = way.map_or("sliced", |_| "stepped");
                            set_operation_crash(Some((point, 0)));
                        }
                    }
                });
                let done = catch_unwind(AssertUnwindSafe(|| match way {
                    None => drag(&bench, &place, moved, &come).expect("拖"),
                    Some(action) => drop(go(&bench, action, &come)),
                }));
                set_operation_crash(None);
                if done.is_err() {
                    recover_operations(&bench.state, &bench.repo_id, &nobody()).expect("收拾");
                }
                if come.0.get() <= at {
                    // 前面都试过了，这一次没有人来。
                    return at;
                }
                let inside = match way {
                    Some(OperationAction::Undo) => INSIDE,
                    _ => DRAGGED,
                };
                let mut expected = inside.to_vec();
                expected.retain(|path| *path != "图/b.png");
                if back {
                    expected.push("图/b.png");
                }
                assert_eq!(in_collection(&bench, &id), expected, "{case}");
                let mut undone = 0;
                while asked(&bench, OperationAction::Undo, &nobody())
                    .map(|outcome| {
                        assert_eq!(outcome.failures, [], "{case}，撤第 {undone} 件");
                        outcome.operation.is_some()
                    })
                    .expect("撤")
                {
                    undone += 1;
                    // 撤掉排的次序和拿出来、放回去的，就是排以前的样子。
                    let ours =
                        1 + usize::from(back) + usize::from(way != Some(OperationAction::Undo));
                    if undone == ours {
                        assert_eq!(in_collection(&bench, &id), INSIDE, "{case}");
                    }
                }
                for step in 0..undone {
                    let outcome = asked(&bench, OperationAction::Redo, &nobody()).expect("重做");
                    assert_eq!(outcome.failures, [], "{case}，重做第 {step} 件");
                }
                // 断了就数不到后面的，接着试下一次。
                match done {
                    Ok(()) => come.0.get(),
                    Err(_) => at + 2,
                }
            });
        }
    }
}

/// 次序没记完的合集、里面有这种合集的都不能删，记完就能删；删了再撤销，次序是整套的。
#[test]
fn a_collection_is_not_deleted_while_it_is_ordered() {
    for way in [
        None,
        Some(OperationAction::Undo),
        Some(OperationAction::Redo),
    ] {
        let bench = sliced("order-delete");
        let (id, place) = full(&bench);
        let outer = save(&bench, "外面", None).collection_id;
        let request = CollectionSaveRequest {
            repo_id: bench.repo_id.clone(),
            collection_id: Some(id.clone()),
            parent_id: Some(outer.clone()),
            ..CollectionSaveRequest::default()
        };
        bench.state.save_collection(request).expect("放进去");
        let moved = ("图/a.png", "别处/d.png");
        if way.is_some() {
            drag(&bench, &place, moved, &nobody()).expect("拖");
        }
        if way == Some(OperationAction::Redo) {
            go(&bench, OperationAction::Undo, &nobody());
        }
        let come = visitor(|visit| {
            for asked in [&id, &outer] {
                let refused = bench.state.delete_collection(&bench.repo_id, asked);
                let error = refused.expect_err("还没记完");
                assert!(error.contains("还没记完"), "{way:?} 第 {visit} 次：{error}");
            }
        });
        match way {
            None => drag(&bench, &place, moved, &come).expect("拖"),
            Some(action) => drop(go(&bench, action, &come)),
        }
        assert!(come.0.get() > 0);
        let order = in_collection(&bench, &id);
        let expected = match way {
            Some(OperationAction::Undo) => INSIDE,
            _ => DRAGGED,
        };
        assert_eq!(order, expected, "{way:?}");
        let deleted = bench.state.delete_collection(&bench.repo_id, &outer);
        deleted.expect("记完能删");
        go(&bench, OperationAction::Undo, &nobody());
        assert_eq!(in_collection(&bench, &id), order, "{way:?}");
    }
}

/// 排过一次、换看法又排过一次，再在操作列表里点名撤第一次：几乎每件都对不上。操作记录再多也只查一遍，
/// 当场说后来又改过，不会占着写锁一件一件地找。
#[test]
fn undoing_an_order_that_changed_since_is_refused_quickly() {
    let bench = Bench::new("order-changed-since");
    let (id, place) = full(&bench);
    let connection = grouping::open(&bench.state, &bench.repo_id);
    // 搜索索引在后台收这几千件，会来抢写锁，量的不是它。
    let database = std::path::PathBuf::from(connection.path().expect("path"));
    let _still = background::pause(&database).expect("pause");
    // 四千件在合集里，又往一件旧操作里塞两万项记录，还有别的一次排次序途中拿出去过它们的。
    connection
        .execute_batch(&format!(
            "WITH RECURSIVE number(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM number WHERE n < 4000)
             INSERT INTO placements (repo_id, container_kind, container_id, asset_id, added_at)
             SELECT repo_id, container_kind, container_id, 'many-' || n, added_at
             FROM number, (SELECT * FROM placements WHERE container_id = '{id}' LIMIT 1);
             INSERT INTO assets (asset_id, repo_id, path, filename, extension, size_bytes, created_at,
               modified_at, status, version, updated_at)
             SELECT asset_id, repo_id, '多/' || asset_id, asset_id, 'png', 1, added_at, added_at,
               'synced', 1, added_at
             FROM placements WHERE asset_id LIKE 'many-%';
             WITH RECURSIVE number(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM number WHERE n < 20000)
             INSERT INTO operation_items (operation_id, position, what, target, state)
             SELECT operation_id, 1000 + n, 'record', 'placement/collection/{id}/other-' || n, 'done'
             FROM number, (SELECT operation_id FROM operations ORDER BY sequence LIMIT 1);
             INSERT INTO operation_items (operation_id, position, what, target, before_json, state)
             SELECT (SELECT operation_id FROM operations ORDER BY sequence LIMIT 1),
               30000 + ROW_NUMBER() OVER (), 'record', 'placement/collection/{id}/' || asset_id,
               '{{\"record\":{{\"value\":{{\"ordering\":[\"别的一次\",\"a\"]}}}}}}', 'done'
             FROM placements WHERE container_id = '{id}';"
        ))
        .expect("四千件");
    drag(&bench, &place, ("图/a.png", "别处/d.png"), &nobody()).expect("头一次");
    let first = bench.list()[0].operation_id.clone();
    let rank = "UPDATE placements SET rank = rank || 'V' WHERE rank IS NOT NULL";
    connection.execute(rank, []).expect("都换了次序");
    let order = in_collection(&bench, &id);
    let started = std::time::Instant::now();
    let undone = apply(
        &bench.state,
        &bench.repo_id,
        OperationAction::Undo,
        Some(&first),
    );
    let took = started.elapsed();
    let failures = undone.expect("撤").failures;
    assert_eq!(failures.len(), 1);
    assert!(failures[0].error.contains("后来又改过"), "{failures:?}");
    assert_eq!(in_collection(&bench, &id), order, "一件也没动");
    assert!(took < Duration::from_secs(10), "{took:?}");
}
