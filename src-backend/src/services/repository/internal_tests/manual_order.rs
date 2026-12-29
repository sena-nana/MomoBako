//! 手动次序的边角：搬去下一层的不占位置，整件文件夹跟着自己排，一直往前拖也不会越写越长；最后是十万件的耗时。

use super::collections::{arrange, by, placements, recorded, save, shown};
use super::grouping::open;
use super::operation::Bench;
use super::*;
use serde_json::json;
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

/// 十万件的合集、五万件的文件夹：拖一件、撤销删合集各要多久。很慢，平时不跑：
/// `cargo test -p momobako-backend --lib order_scale -- --ignored --nocapture`。
#[test]
#[ignore = "十万件很慢，只在需要时手动跑"]
fn order_scale_drags_in_time() {
    let bench = Bench::new("order-scale");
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
    let _still = search_index::pause(&database).expect("pause");
    drop(connection);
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
        println!("{name}头一次 {:?}", drag(&place, 9_001, 501));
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
