//! 手动次序的边角：搬去下一层的不占位置，整件文件夹跟着自己排，一直往前拖也不会越写越长；最后是十万件的耗时。

use super::collections::{arrange, by, placements, recorded, save, shown};
use super::grouping::open;
use super::operation::Bench;
use super::*;
use crate::services::repository::collections::{always_slice, OrderTask};
use crate::services::repository::operation::{
    recover_operations, rest_at_every_step, Alone, WriteHold,
};
use crate::services::repository::test_support::set_operation_crash;
use serde_json::json;
use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn folder(bench: &Bench, path: &str) -> Vec<&'static str> {
    let query = EntryQuery {
        sort: by("manual"),
        ..EntryQuery::of(Condition::field("asset.folder", "within", json!(path)))
    };
    shown(bench, query)
}

/// 搬进下一层以后不再占着上级里的位置，搬回来还在原处。
#[test]
fn a_file_that_moved_inside_holds_no_place_above() {
    let bench = Bench::new("order-moved-inside");
    let place = OrderContainer::Folder("图".to_string());
    arrange(&bench, &place, &["图/b.png"], Some("图/a.png"), by("name")).expect("拖");
    assert_eq!(
        folder(&bench, "图"),
        ["图/b.png", "图/a.png", "图/内/c.png"]
    );
    bench.relocate(&["图/b.png"], "图/内").expect("搬进去");
    // 没有位置的照路径接在后面。
    assert_eq!(
        folder(&bench, "图"),
        ["图/a.png", "图/b.png", "图/内/c.png"]
    );
    bench.relocate(&["图/内/b.png"], "图").expect("搬回来");
    assert_eq!(
        folder(&bench, "图"),
        ["图/b.png", "图/a.png", "图/内/c.png"]
    );
}

/// 当成一件的文件夹在上一层里有自己的位置，走进去看时它的主文件没有。
#[test]
fn a_whole_folder_is_placed_where_the_folder_is() {
    let bench = Bench::new("order-whole");
    crate::services::repository::test_support::install_library_kind_plugin(
        &bench.state,
        "user.kind-game",
        json!({ "id": "game", "wholeFolder": true, "match": [{ "extensions": ["png"] }] }),
    );
    open(&bench.state, &bench.repo_id)
        .execute(
            "INSERT INTO metadata (asset_id, key, value_type, value_json, version, updated_at)
             VALUES (?1, 'folderLevels', 'number', '1', 1, ?2)",
            [bench.id("图/内/c.png"), &now_rfc3339()],
        )
        .expect("levels");
    let place = OrderContainer::Folder("图".to_string());
    arrange(
        &bench,
        &place,
        &["图/内/c.png"],
        Some("图/b.png"),
        by("name"),
    )
    .expect("第一次");
    assert_eq!(placements(&bench), 3);
    arrange(
        &bench,
        &place,
        &["图/内/c.png"],
        Some("图/a.png"),
        by("manual"),
    )
    .expect("再拖");
    assert_eq!(recorded(&bench).get("placement"), Some(&1));
    assert_eq!(
        folder(&bench, "图"),
        ["图/内/c.png", "图/a.png", "图/b.png"]
    );
    let inside = OrderContainer::Folder("图/内".to_string());
    arrange(&bench, &inside, &["图/内/c.png"], None, by("name")).expect("里面");
    assert_eq!(folder(&bench, "图/内"), ["图/内/c.png"]);
}

/// 有没排过的时，往排过的中间拖不碍事，它们照旧在最后；排到最后时先给它们补上。
#[test]
fn newcomers_stay_last_until_something_goes_behind_them() {
    let bench = Bench::new("order-newcomers");
    let place = OrderContainer::Folder("图".to_string());
    arrange(&bench, &place, &["图/b.png"], Some("图/a.png"), by("name")).expect("第一次");
    bench
        .relocate(&["别处/d.png", "图/内/c.png"], "图")
        .expect("新来的");
    let start = folder(&bench, "图");
    assert_eq!(start[..2], ["图/b.png", "图/a.png"]);
    let (first, last) = (start[2], start[3]);
    arrange(&bench, &place, &[last], Some("图/a.png"), by("manual")).expect("中间");
    assert_eq!(folder(&bench, "图"), ["图/b.png", last, "图/a.png", first]);
    assert_eq!(placements(&bench), 3);
    arrange(&bench, &place, &["图/b.png"], None, by("manual")).expect("最后");
    assert_eq!(folder(&bench, "图"), [last, "图/a.png", first, "图/b.png"]);
    assert!(bench.undo().failures.is_empty());
    assert_eq!(folder(&bench, "图"), ["图/b.png", last, "图/a.png", first]);
    arrange(&bench, &place, &["图/b.png"], Some(first), by("manual")).expect("挨着新来的");
    assert_eq!(folder(&bench, "图"), [last, "图/a.png", "图/b.png", first]);
}

fn longest(bench: &Bench) -> i64 {
    let connection = open(&bench.state, &bench.repo_id);
    let found = connection.query_row("SELECT MAX(length(rank)) FROM placements", [], |row| {
        row.get(0)
    });
    found.expect("rank")
}

/// 总往同一处拖，写下的次序不会一直变长；太长了整批重新隔开，记成一项，撤得回去。
#[test]
fn dragging_to_the_same_spot_stays_short() {
    let bench = Bench::new("order-short");
    let id = save(&bench, "甲", None).collection_id;
    let place = OrderContainer::Collection(id.clone());
    super::collections::members(&bench, &id, &["图/a.png", "图/b.png", "图/内/c.png"], &[]);
    let order = || super::collections::in_collection(&bench, &id);
    for turn in 0..200 {
        let (moved, before) = [("图/b.png", "图/a.png"), ("图/a.png", "图/b.png")][turn % 2];
        arrange(&bench, &place, &[moved], Some(before), by("manual")).expect("最前面");
    }
    assert_eq!(order(), ["图/a.png", "图/b.png", "图/内/c.png"]);
    assert!(longest(&bench) <= 5, "{}", longest(&bench));

    let mut respaced = 0;
    for turn in 0..200 {
        // 在 a 和 c 之间来回换，那条缝越来越窄。
        let moved = ["图/b.png", "别处/d.png"][turn % 2];
        if turn == 0 {
            super::collections::members(&bench, &id, &["别处/d.png"], &[]);
        }
        let before = ["别处/d.png", "图/b.png"][turn % 2];
        let before = if turn == 0 { "图/内/c.png" } else { before };
        if turn == 1 {
            arrange(&bench, &place, &[moved], Some("图/内/c.png"), by("manual")).expect("放好");
            continue;
        }
        let was = order();
        arrange(&bench, &place, &[moved], Some(before), by("manual")).expect("中间");
        assert!(longest(&bench) <= 24);
        if recorded(&bench).contains_key("placementOrder") {
            respaced += 1;
            let now = order();
            assert!(bench.undo().failures.is_empty());
            assert_eq!(order(), was);
            assert!(bench.redo().failures.is_empty());
            assert_eq!(order(), now);
        }
    }
    assert!(respaced > 0, "总有一次要重新隔开");
}

const MANY: usize = 100_000;

/// 记下占写锁最久的一次。
#[derive(Default)]
struct Timed {
    since: Cell<Option<Instant>>,
    longest: Cell<Duration>,
}

impl Timed {
    fn let_go(&self) {
        let held = self
            .since
            .take()
            .map_or(Duration::ZERO, |since| since.elapsed());
        self.longest.set(self.longest.get().max(held));
    }

    fn run(&self, bench: &Bench, place: &OrderContainer, moved: usize, before: usize) {
        OrderTask {
            state: &bench.state,
            cancellation: &NeverCancelled,
            report: &|_| {},
            held: &|work| self.hold(&mut || work(self)),
        }
        .run(OrderChange::Arrange(ArrangeRequest {
            repo_id: bench.repo_id.clone(),
            container: place.clone(),
            move_ids: vec![format!("many-{moved}")],
            before: Some(format!("many-{before}")),
            sort: by("name"),
            seed: None,
        }))
        .expect("拖");
    }
}

impl WriteHold for Timed {
    fn hold(&self, work: &mut dyn FnMut() -> Result<(), String>) -> Result<(), String> {
        self.since.set(Some(Instant::now()));
        let done = work();
        self.let_go();
        done
    }

    fn outside(&self, work: &mut dyn FnMut()) -> Result<(), String> {
        self.let_go();
        work();
        self.since.set(Some(Instant::now()));
        Ok(())
    }
}

/// 十万件的合集「甲」，其中五万件直接放在文件夹「大」里。交回合集的编号，和停着后台索引的凭证。
fn crowded(name: &str) -> (Bench, String, impl Drop) {
    let bench = Bench::new(name);
    let id = save(&bench, "甲", None).collection_id;
    let connection = open(&bench.state, &bench.repo_id);
    let library = library_of(&bench.state, &bench.repo_id);
    connection
        .execute_batch(&format!(
            "WITH RECURSIVE number(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM number WHERE n < {MANY})
             INSERT INTO assets (asset_id, repo_id, path, filename, extension, size_bytes, created_at,
               modified_at, status, version, updated_at)
             SELECT 'many-' || n, (SELECT repo_id FROM assets LIMIT 1),
               printf('%s/%06d.png', CASE WHEN n % 2 THEN '大' ELSE '大/' || (n % 500) END, n),
               printf('%06d.png', n), 'png', n, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z',
               'synced', 1, '2026-01-01T00:00:00Z' FROM number;
             INSERT INTO directories (repo_id, path, parent_path, name, updated_at)
             SELECT repo_id, '大', '', '大', '2026-01-01T00:00:00Z' FROM assets LIMIT 1;"
        ))
        .expect("fill");
    connection
        .execute(
            "INSERT INTO placements (repo_id, container_kind, container_id, asset_id, added_at)
             SELECT ?1, 'collection', ?2, asset_id, updated_at FROM assets
             WHERE asset_id LIKE 'many-%'",
            params![library, id],
        )
        .expect("members");
    // 搜索索引在后台收这十万件，会来抢写锁，量的不是它。
    let database = PathBuf::from(connection.path().expect("path"));
    let still = background::pause(&database).expect("pause");
    drop(connection);
    (bench, id, still)
}

/// 十万件的合集、五万件的文件夹：拖一件、撤销删合集各要多久。很慢，平时不跑：
/// `cargo test --release -p momobako-backend --lib order_scale -- --ignored --nocapture`。
/// 上限照发布档定的，撤销删合集那里约 2.1 秒；调试档要慢一倍，会压着 4 秒的线。
#[test]
#[ignore = "十万件很慢，只在需要时手动跑"]
fn order_scale_drags_in_time() {
    let (bench, id, _still) = crowded("order-scale");
    let drag = |place: &OrderContainer, moved: usize, before: usize| {
        let started = Instant::now();
        let request = ArrangeRequest {
            repo_id: bench.repo_id.clone(),
            container: place.clone(),
            move_ids: vec![format!("many-{moved}")],
            before: Some(format!("many-{before}")),
            sort: by("manual"),
            seed: None,
        };
        bench.state.arrange(request).expect("拖");
        started.elapsed()
    };
    for (name, place) in [
        ("合集", OrderContainer::Collection(id.clone())),
        ("文件夹", OrderContainer::Folder("大".to_string())),
    ] {
        let timed = Timed::default();
        let started = Instant::now();
        timed.run(&bench, &place, 9_001, 501);
        let longest = timed.longest.get();
        println!(
            "{name}头一次 {:?}，占写锁最久一次 {longest:?}",
            started.elapsed()
        );
        assert!(longest < Duration::from_secs(2));
        let times = (0..15).map(|turn| drag(&place, 20_001 + turn * 2, 501));
        let mut times = times.collect::<Vec<_>>();
        times.sort();
        // 刚写完一大批，头几次提交会赶上 SQLite 把日志并回去，所以看中间的那次。
        println!("{name}之后每次 {times:?}");
        assert!(times[7] < Duration::from_millis(200));
    }
    for (name, place) in [
        ("合集", OrderContainer::Collection(id.clone())),
        ("文件夹", OrderContainer::Folder("大".to_string())),
    ] {
        let request = ArrangeRequest {
            repo_id: bench.repo_id.clone(),
            container: place,
            move_ids: vec!["many-30001".to_string()],
            before: None,
            sort: by("manual"),
            seed: None,
        };
        let started = Instant::now();
        bench.state.arrange(request).expect("排到最后");
        println!("{name}排到最后 {:?}", started.elapsed());
    }
    let timed = |what: &str, work: &dyn Fn()| {
        let started = Instant::now();
        work();
        println!("{what} {:?}", started.elapsed());
        started.elapsed()
    };
    timed("删合集", &|| {
        let deleted = bench.state.delete_collection(&bench.repo_id, &id);
        deleted.expect("删");
    });
    let undone = timed("撤销删合集", &|| {
        assert!(bench.undo().failures.is_empty());
    });
    assert!(undone < Duration::from_secs(4));
    assert_eq!(
        bench.state.list_collections(&bench.repo_id).expect("list")[0].count,
        MANY
    );
}

/// 十万件的次序撤销、重做、断电以后收拾，占写锁最久多久。跑法和 [`order_scale_drags_in_time`] 一样。
#[test]
#[ignore = "十万件很慢，只在需要时手动跑"]
fn order_scale_undoes_in_turns() {
    let (bench, id, _still) = crowded("order-scale-undo");
    let apply = |action: OperationAction, turn: &dyn WriteHold| {
        let request = OperationRequest {
            repo_id: bench.repo_id.clone(),
            action,
            operation_id: None,
        };
        let applied =
            (bench.state).apply_operation(request, turn, &NeverCancelled, &mut |_| Ok(()));
        assert_eq!(applied.expect("撤销或重做").failures, []);
    };
    let timed = |what: &str, work: &dyn Fn(&Timed)| {
        let (turn, started) = (Timed::default(), Instant::now());
        turn.hold(&mut || {
            work(&turn);
            Ok(())
        })
        .expect("做");
        let longest = turn.longest.get();
        println!("{what} {:?}，占写锁最久一次 {longest:?}", started.elapsed());
        longest
    };
    let limit = Duration::from_secs(2);
    let cut = |action: OperationAction| {
        set_operation_crash(Some(("stepped", 3)));
        let cut = catch_unwind(AssertUnwindSafe(|| apply(action, &Alone)));
        assert!(cut.is_err(), "断在写到一半");
    };
    for (name, place) in [
        ("合集", OrderContainer::Collection(id.clone())),
        ("文件夹", OrderContainer::Folder("大".to_string())),
    ] {
        Timed::default().run(&bench, &place, 9_001, 501);
        let undo = &|turn: &Timed| apply(OperationAction::Undo, turn);
        let redo = &|turn: &Timed| apply(OperationAction::Redo, turn);
        assert!(timed(&format!("{name}撤销"), undo) < limit);
        assert!(timed(&format!("{name}重做"), redo) < limit);
        cut(OperationAction::Undo);
        let recover =
            &|turn: &Timed| recover_operations(&bench.state, &bench.repo_id, turn).expect("收拾");
        assert!(timed(&format!("{name}打开时收拾"), recover) < limit);
        cut(OperationAction::Redo);
        // 不是打开资源库，是别的事先来：占着写锁一次收完。
        timed(&format!("{name}被别的事顺带收拾"), &|_| {
            save(&bench, "别的事", None);
        });
    }
    let deleted = bench.state.delete_collection(&bench.repo_id, &id);
    deleted.expect("删");
    timed("撤销删合集", &|turn| {
        apply(OperationAction::Undo, turn)
    });
}

/// 十万件的合集排过一次、倒过来又排一次，操作记录有两万项：点名撤第一次，几乎每件都对不上，占写锁多久。
#[test]
#[ignore = "十万件很慢，只在需要时手动跑"]
fn order_scale_refuses_what_changed_since() {
    let (bench, id, _still) = crowded("order-scale-refused");
    let place = OrderContainer::Collection(id.clone());
    Timed::default().run(&bench, &place, 9_001, 501);
    let first = bench.list()[0].operation_id.clone();
    let plain = ManualOrderRequest {
        repo_id: bench.repo_id.clone(),
        container: place.clone(),
        on: false,
        sort: by("name"),
        seed: None,
    };
    (bench.state.set_manual_order(plain)).expect("换看法");
    let again = ArrangeRequest {
        repo_id: bench.repo_id.clone(),
        container: place,
        move_ids: vec!["many-7001".to_string()],
        before: Some("many-301".to_string()),
        sort: vec![SearchSort {
            field: "name".to_string(),
            direction: "desc".to_string(),
        }],
        seed: None,
    };
    bench.state.arrange(again).expect("再排一次");
    let connection = open(&bench.state, &bench.repo_id);
    let again = &bench.list()[0].operation_id;
    let log =
        "WITH RECURSIVE number(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM number WHERE n < 20000)
         INSERT INTO operation_items (operation_id, position, what, target, state)
         SELECT ?1, 1000 + n, 'record', 'placement/collection/' || ?2 || '/other-' || n, 'done'
         FROM number";
    connection.execute(log, params![again, id]).expect("记录");
    let request = OperationRequest {
        repo_id: bench.repo_id.clone(),
        action: OperationAction::Undo,
        operation_id: Some(first),
    };
    let (turn, started) = (Timed::default(), Instant::now());
    let mut failures = Vec::new();
    turn.hold(&mut || {
        let undone =
            (bench.state).apply_operation(request.clone(), &turn, &NeverCancelled, &mut |_| Ok(()));
        failures = undone?.failures;
        Ok(())
    })
    .expect("撤");
    let longest = turn.longest.get();
    println!(
        "点名撤后来又排过的 {:?}，占写锁最久一次 {longest:?}",
        started.elapsed()
    );
    assert_eq!(failures.len(), 1);
    assert!(failures[0].error.contains("后来又改过"), "{failures:?}");
    assert!(longest < Duration::from_secs(4));
}

/// 排好图里的两张，再问：图里的先后，和照不照手动的看。
fn state_of(bench: &Bench) -> (Vec<&'static str>, bool) {
    let folders = bench.state.list_folder_info(&bench.repo_id).expect("info");
    let manual = folders.get("图").is_some_and(|info| info.manual_order);
    (folder(bench, "图"), manual)
}

fn first_drag(bench: &Bench) -> OrderChange {
    OrderChange::Arrange(ArrangeRequest {
        repo_id: bench.repo_id.clone(),
        container: OrderContainer::Folder("图".to_string()),
        move_ids: vec![bench.id("图/b.png").to_string()],
        before: Some(bench.id("图/a.png").to_string()),
        sort: by("name"),
        seed: None,
    })
}

/// 分批写到一半断电：登记过的接着写完，不会停在半套上；一次撤销就回到原来。
#[test]
fn an_order_cut_short_is_finished_next_time() {
    always_slice();
    rest_at_every_step();
    for point in ["announced", "sliced"] {
        let bench = Bench::new(&format!("order-cut-{point}"));
        set_operation_crash(Some((point, 0)));
        let cut = catch_unwind(AssertUnwindSafe(|| {
            bench.state.change_order(first_drag(&bench))
        }));
        assert!(cut.is_err(), "{point}");
        assert!(!state_of(&bench).1, "{point}：没写完时不照手动的看");
        recover_operations(&bench.state, &bench.repo_id, &Alone).expect("收拾");
        let expected = vec!["图/b.png", "图/a.png", "图/内/c.png"];
        assert_eq!(state_of(&bench), (expected, true), "{point}");
        assert_eq!(bench.list().len(), 1);
        assert!(bench.undo().failures.is_empty());
        assert_eq!((placements(&bench), state_of(&bench).1), (0, false));
        assert!(bench.redo().failures.is_empty());
        assert!(state_of(&bench).1);
    }
}

/// 第几次看时取消。
struct CancelAt(AtomicUsize);

impl CancellationCheck for CancelAt {
    fn is_cancelled(&self) -> bool {
        let left = self.0.load(Ordering::Relaxed);
        self.0.store(left.saturating_sub(1), Ordering::Relaxed);
        left == 0
    }
}

/// 取消在哪一步都回到原来的样子，也不留记录；写回去的路上又断电，下次接着退完。
#[test]
fn a_cancelled_order_leaves_nothing_behind() {
    always_slice();
    rest_at_every_step();
    let bench = Bench::new("order-cancel");
    let run = |cancellation: &dyn CancellationCheck| {
        OrderTask {
            state: &bench.state,
            cancellation,
            report: &|_| {},
            held: &|work| work(&Alone),
        }
        .run(first_drag(&bench))
    };
    let mut cancelled = 0;
    for step in 0_usize.. {
        assert!(step < 100, "总会做完");
        if run(&CancelAt(step.into())).is_ok() {
            break;
        }
        cancelled += 1;
        assert_eq!(
            (placements(&bench), state_of(&bench).1),
            (0, false),
            "{step}"
        );
        assert!(bench.list().is_empty(), "第 {step} 步取消，不留记录");
    }
    assert!(cancelled > 5, "写以前、写到一半都试过：{cancelled}");
    assert!(bench.undo().failures.is_empty());

    // 最后一次能取消的地方是写完、还没换成手动以前。
    set_operation_crash(Some(("sliced back", 0)));
    let last = CancelAt((cancelled - 1).into());
    assert!(catch_unwind(AssertUnwindSafe(|| run(&last))).is_err());
    recover_operations(&bench.state, &bench.repo_id, &Alone).expect("收拾");
    assert_eq!((placements(&bench), state_of(&bench).1), (0, false));
}

/// 写到一半让出写锁时，别人能改别处、能放进合集；同一个地方再排要等；撤销也要等。
#[test]
fn others_come_in_between_but_not_to_the_same_place() {
    struct Visitor<'a>(&'a Bench, Cell<usize>);
    impl WriteHold for Visitor<'_> {
        fn hold(&self, work: &mut dyn FnMut() -> Result<(), String>) -> Result<(), String> {
            work()
        }
        fn outside(&self, work: &mut dyn FnMut()) -> Result<(), String> {
            work();
            let (bench, visits) = (self.0, self.1.get());
            self.1.set(visits + 1);
            if visits > 0 {
                return Ok(());
            }
            let again = bench.state.change_order(first_drag(bench));
            assert!(again.expect_err("同一个地方").contains("还没记完"));
            save(bench, "别人建的", None);
            Ok(())
        }
    }
    always_slice();
    rest_at_every_step();
    let bench = Bench::new("order-visit");
    let visitor = Visitor(&bench, Default::default());
    OrderTask {
        state: &bench.state,
        cancellation: &NeverCancelled,
        report: &|_| {},
        held: &|work| work(&visitor),
    }
    .run(first_drag(&bench))
    .expect("排好");
    assert!(visitor.1.get() > 0, "中间让过");
    assert!(state_of(&bench).1);
    assert_eq!(folder(&bench, "图")[0], "图/b.png");
    let lists = bench.state.list_collections(&bench.repo_id).expect("list");
    assert_eq!(lists.len(), 1);
    assert!(bench.undo().failures.is_empty(), "先撤排次序");
    assert!(!state_of(&bench).1);
}

/// 算好以后、占上写锁以前别人又放进来一件：照新的重算，不漏掉它。
#[test]
fn an_order_planned_too_early_is_planned_again() {
    let bench = Bench::new("order-stale");
    let connection = open(&bench.state, &bench.repo_id);
    let library = library_of(&bench.state, &bench.repo_id);
    let kinds = AssetKinds::load(&bench.state);
    search_index::catch_up(&connection, &library, &kinds).expect("索引");
    let held = Cell::new(0);
    OrderTask {
        state: &bench.state,
        cancellation: &NeverCancelled,
        report: &|_| {},
        held: &|work| {
            if held.replace(held.get() + 1) == 0 {
                bench.relocate(&["别处/d.png"], "图").expect("新来的");
            }
            work(&Alone)
        },
    }
    .run(first_drag(&bench))
    .expect("排好");
    assert!(held.get() > 1, "头一次的不算");
    assert_eq!(placements(&bench), 3, "新来的也有次序");
}
