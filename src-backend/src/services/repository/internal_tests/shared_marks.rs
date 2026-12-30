//! 合集、标签和重复项一起用的测试：一件素材在几个地方都有名字，磁盘上还是一份；哪一块做的都能整件撤。

use super::collections::{in_collection, members, save};
use super::grouping::open;
use super::operation::{undo_operation, Bench};
use super::order_steps;
use super::tag_change::{change, everything};
use super::tags::Desk;
use super::*;
use serde_json::json;

/// 标签的每一处，加上素材在哪、合集和名单、磁盘上的文件。
fn whole(desk: &Desk) -> Vec<String> {
    let mut rows = everything(desk);
    let connection = open(desk.state(), &desk.bench.repo_id);
    for sql in [
        "SELECT 'asset ' || asset_id || ' ' || path || ' ' || status FROM assets ORDER BY 1",
        "SELECT 'collection ' || collection_id || ' ' || COALESCE(parent_id, '-') || ' ' || name || ' ' || sort_order
         FROM collections ORDER BY 1",
        "SELECT 'placement ' || container_kind || ' ' || container_id || ' ' || asset_id || ' ' || COALESCE(rank, '-') || ' ' || added_at
         FROM placements ORDER BY 1",
    ] {
        let mut statement = connection.prepare(sql).expect("sql");
        let found = statement.query_map([], |row| row.get(0)).expect("rows");
        rows.extend(found.map(|row| row.expect("row")));
    }
    let files = desk.bench.files().into_iter();
    rows.extend(files.map(|(path, content)| format!("file {path} {content}")));
    rows
}

#[track_caller]
fn assert_same(desk: &Desk, then: &[String]) {
    let now = whole(desk);
    let only = |one: &[String], other: &[String]| -> Vec<String> {
        one.iter()
            .filter(|row| !other.contains(row))
            .cloned()
            .collect()
    };
    let (more, less) = (only(&now, then), only(then, &now));
    assert!(
        more.is_empty() && less.is_empty(),
        "多了 {more:#?}\n少了 {less:#?}"
    );
}

fn undone(desk: &Desk, operation_id: Option<String>) {
    let operation_id = operation_id.expect("操作记录");
    let outcome = undo_operation(desk.state(), &desk.bench.repo_id, &operation_id);
    assert_eq!(outcome.failures, []);
}

/// 同一件素材进三个合集：每个合集里都看得到它，库里还是一件，磁盘上只有原来那一份。
#[test]
fn one_asset_in_three_collections_is_still_one_file() {
    let desk = Desk::new("marks-three-collections");
    let bench = &desk.bench;
    let files = bench.files();
    let assets = "SELECT COUNT(*) FROM assets";
    let count = |sql: &str| {
        let connection = open(&bench.state, &bench.repo_id);
        let count = connection.query_row(sql, [], |row| row.get::<_, i64>(0));
        count.expect("count")
    };
    let before = count(assets);
    let collections =
        ["投稿候选", "夜景", "封面"].map(|name| save(bench, name, None).collection_id);
    for collection in &collections {
        members(bench, collection, &["图/a.png"], &[]);
    }
    for collection in &collections {
        assert_eq!(in_collection(bench, collection), ["图/a.png"]);
    }
    let copies = bench.files().into_values();
    assert_eq!(copies.filter(|content| content == "图/a.png").count(), 1);
    assert_eq!(bench.files(), files, "磁盘上一样没有变");
    assert_eq!(count(assets), before);
    // 同步以后也不会多认出一件。
    bench.assert_consistent("进了三个合集");
    assert_eq!(count(assets), before);

    members(bench, &collections[1], &[], &["图/a.png"]);
    assert_eq!(in_collection(bench, &collections[0]), ["图/a.png"]);
    assert_eq!(bench.files(), files, "拿出来也不动文件");
}

/// 合并标签再撤：素材、标签组、智能文件夹条件、监视规则和合集都和以前一样。
#[test]
fn undoing_a_tag_merge_restores_every_kind_of_place() {
    let desk = Desk::new("marks-tag-merge");
    desk.everywhere();
    desk.color("角色", "#ff0000");
    let outer = save(&desk.bench, "投稿", None).collection_id;
    let inner = save(&desk.bench, "候选", Some(&outer)).collection_id;
    members(&desk.bench, &outer, &["图/a.png", "图/b.png"], &[]);
    members(&desk.bench, &inner, &["图/a.png"], &[]);
    let before = whole(&desk);
    for kind in ["tag ", "member ", "smart ", "watch ", "placement "] {
        assert!(before.iter().any(|row| row.starts_with(kind)), "{kind}");
    }

    let done = change(&desk, &["角色"], Some("人物"));
    let after = whole(&desk);
    let left = after.iter().filter(|row| row.contains("角色"));
    assert_eq!(left.collect::<Vec<_>>(), ["info 角色 角色 - 人物"]);
    let places = |rows: &[String]| {
        let kept = |row: &&String| row.starts_with("collection ") || row.starts_with("placement ");
        rows.iter().filter(kept).cloned().collect::<Vec<_>>()
    };
    assert_eq!(places(&after), places(&before), "合集不用跟着变");

    undone(&desk, done.operation_id);
    assert_same(&desk, &before);
    assert_eq!(desk.bench.redo().failures, []);
    assert_same(&desk, &after);
}

/// 并掉的那份在合集里，还带着已经并掉的旧标签：留下的那份进合集、用现在的标签名；撤了两份都和以前一样。
#[test]
fn merging_a_copy_in_a_collection_with_an_old_tag_is_undone_whole() {
    let desk = Desk::new("marks-duplicate");
    let bench = &desk.bench;
    desk.untag("图/a.png", &["角色"]);
    bench.copy(&["图/a.png"], "别处");
    let start = whole(&desk);
    let renamed = change(&desk, &["角色"], Some("人物"));

    // 从别处来的文件还带着旧名字。
    let connection = open(&bench.state, &bench.repo_id);
    let library = library_of(&bench.state, &bench.repo_id);
    let copy = asset_id_at(&connection, &library, "别处/a.png").expect("query");
    let copy = copy.expect("复制出来的一份");
    let old = ["角色".to_string(), "夜景".to_string()];
    put_test_metadata(&connection, &copy, "tagGroups", &json!(old)).expect("旧标签");
    asset_store::replace_tags(&connection, &copy, &old).expect("tags");
    drop(connection);
    let collection = save(bench, "投稿候选", None).collection_id;
    let request = CollectionMembersRequest {
        repo_id: bench.repo_id.clone(),
        collection_id: collection.clone(),
        add: vec![copy.clone()],
        remove: Vec::new(),
    };
    bench
        .state
        .set_collection_members(request)
        .expect("members");
    let before = whole(&desk);

    let request = DuplicateMergeRequest {
        repo_id: bench.repo_id.clone(),
        groups: vec![DuplicateMergeGroup {
            keep: bench.id("图/a.png").to_string(),
            drop: vec![copy],
            seen: None,
        }],
        even_if_needed: false,
    };
    let merged = bench
        .state
        .merge_duplicates(request, &Alone, &NeverCancelled, &|_| {})
        .expect("merge");
    assert_eq!((merged.merged, merged.failures), (1, Vec::new()));
    assert_eq!(in_collection(bench, &collection), ["图/a.png"]);
    assert_eq!(desk.tags("图/a.png"), ["蓝", "人物", "夜景"]);
    assert!(!bench.files().contains_key("别处/a.png"));
    let after = whole(&desk);

    undone(&desk, merged.operation_id.clone());
    assert_same(&desk, &before);
    assert_eq!(bench.redo().failures, []);
    assert_same(&desk, &after);
    undone(&desk, merged.operation_id);
    assert_same(&desk, &before);

    // 更早的标签合并照样单独撤得掉，合集和后来的那个旧标签留着。
    undone(&desk, renamed.operation_id);
    let now = whole(&desk);
    let earlier = start.iter().filter(|row| !row.contains("别处/a.png"));
    for row in earlier {
        assert!(now.contains(row), "少了 {row}");
    }
}

/// 并一批：留下「备」里的两份，去掉合集里原来的 a 和 b。
fn merge_batch(bench: &Bench, turn: &dyn WriteHold) -> DuplicateMergeResponse {
    let merged = try_batch(bench, turn).expect("成批合并");
    assert_eq!((merged.merged, &merged.failures[..]), (2, &[][..]));
    merged
}

fn try_batch(bench: &Bench, turn: &dyn WriteHold) -> Result<DuplicateMergeResponse, String> {
    let connection = open(&bench.state, &bench.repo_id);
    let library = library_of(&bench.state, &bench.repo_id);
    let id = |path: &str| {
        let found = asset_id_at(&connection, &library, path).expect("query");
        found.expect("在库里")
    };
    let group = |name: &str| DuplicateMergeGroup {
        keep: id(&format!("别处/{name}")),
        drop: vec![id(&format!("图/{name}"))],
        seen: None,
    };
    let request = DuplicateMergeRequest {
        repo_id: bench.repo_id.clone(),
        groups: vec![group("a.png"), group("b.png")],
        even_if_needed: false,
    };
    (bench.state).merge_duplicates(request, turn, &NeverCancelled, &|_| {})
}

/// 合集里的先后、每件的次序和磁盘上的文件。
type Arranged = (Vec<String>, Vec<String>, BTreeMap<String, String>);

fn arranged(bench: &Bench, collection: &str) -> Arranged {
    let connection = open(&bench.state, &bench.repo_id);
    let mut statement = connection
        .prepare("SELECT asset_id || ' ' || COALESCE(rank, '-') FROM placements ORDER BY 1")
        .expect("sql");
    let ranks = statement.query_map([], |row| row.get(0)).expect("rows");
    let ranks = ranks.map(|row| row.expect("row")).collect();
    let order = order_steps::in_collection(bench, collection);
    (order, ranks, bench.files())
}

/// 合集正排着次序时成批合并：替进来的几份都接在最后，先并的在前。两件事都撤了，次序、名单和文件和以前一样，
/// 再重做也一样。
#[test]
fn a_batch_merged_while_its_collection_is_ordered_goes_last_and_comes_back() {
    order_steps::at_every_rest(2, |at| {
        let bench = order_steps::sliced("marks-order-merge");
        let (id, place) = order_steps::full(&bench);
        bench.copy(&["图/a.png", "图/b.png"], "别处");
        let before = arranged(&bench, &id);
        let between = order_steps::visitor(|visit| {
            if visit == at {
                merge_batch(&bench, &order_steps::nobody());
            }
        });
        order_steps::drag(&bench, &place, ("图/a.png", "别处/d.png"), &between).expect("拖");
        let after = arranged(&bench, &id);
        let merged = ["别处/d.png", "图/内/c.png", "别处/a.png", "别处/b.png"];
        assert_eq!(after.0, merged, "第 {at} 次");
        for round in 0..2 {
            for _ in 0..2 {
                order_steps::go(&bench, OperationAction::Undo, &order_steps::nobody());
            }
            assert_eq!(arranged(&bench, &id), before, "第 {at} 次，第 {round} 遍撤");
            for _ in 0..2 {
                order_steps::go(&bench, OperationAction::Redo, &order_steps::nobody());
            }
            assert_eq!(
                arranged(&bench, &id),
                after,
                "第 {at} 次，第 {round} 遍重做"
            );
        }
        // 并着的时候磁盘上还有一样的那份，撤了再对。
        for _ in 0..2 {
            order_steps::go(&bench, OperationAction::Undo, &order_steps::nobody());
        }
        bench.assert_consistent("来回以后");
        between.0.get()
    });
}

/// 排好次序再成批合并，然后两件一起往回撤、往前重做，每次都让出写锁：操作记录的状态、次序和文件都对得上。
#[test]
fn an_order_and_a_batch_merge_step_back_and_forth() {
    let bench = order_steps::sliced("marks-order-then-merge");
    let (id, place) = order_steps::full(&bench);
    bench.copy(&["图/a.png", "图/b.png"], "别处");
    let start = arranged(&bench, &id);
    let nobody = order_steps::nobody;
    order_steps::drag(&bench, &place, ("图/a.png", "别处/d.png"), &nobody()).expect("拖");
    let ordered = arranged(&bench, &id);
    assert_eq!(ordered.0, order_steps::DRAGGED);
    let turns = nobody();
    merge_batch(&bench, &turns);
    assert!(turns.0.get() > 0, "合并也让");
    let merged = arranged(&bench, &id);
    // 没有正排着的，替进来的站在原来那份的位置上。
    assert_eq!(
        merged.0,
        ["别处/a.png", "别处/d.png", "别处/b.png", "图/内/c.png"]
    );
    let count = bench.list().len();
    let step = |action, then: &Arranged, left: usize| {
        let turns = nobody();
        order_steps::go(&bench, action, &turns);
        assert!(turns.0.get() > 0, "{action:?} 也让");
        assert_eq!(&arranged(&bench, &id), then);
        assert_eq!(bench.list().len(), left, "做过的事剩几件");
    };
    for _ in 0..2 {
        step(OperationAction::Undo, &ordered, count - 1);
        step(OperationAction::Undo, &start, count - 2);
        step(OperationAction::Redo, &ordered, count - 1);
        step(OperationAction::Redo, &merged, count);
    }
}

/// 有个文件没看全：成批合并整批被拒。次序正写到一半、写好了、撤着的时候都一样，次序、名单、素材和操作记录都没动，
/// 撤着的还能重做。
#[test]
fn a_batch_refused_for_an_unseen_file_touches_nothing() {
    let bench = order_steps::sliced("marks-unseen");
    let (id, place) = order_steps::full(&bench);
    bench.copy(&["图/a.png", "图/b.png"], "别处");
    let page = bench.folder.join("图/页.html");
    fs::write(&page, "<img src='a.png'>").expect("写");
    let sync = SyncRequest {
        repo_id: bench.repo_id.clone(),
    };
    bench.state.sync_repository(sync).expect("sync");
    let huge = fs::File::options().write(true).open(&page).expect("打开");
    huge.set_len(4 << 30).expect("撑大");

    // 撑大的文件不能整个读进来，只看库里的几张表和要并的几份还在不在。
    let rows = || {
        let connection = open(&bench.state, &bench.repo_id);
        let mut rows = Vec::new();
        for sql in [
            "SELECT asset_id || ' ' || container_id || ' ' || COALESCE(rank, '-') FROM placements ORDER BY 1",
            "SELECT asset_id || ' ' || path || ' ' || status FROM assets ORDER BY 1",
            "SELECT operation_id || ' ' || sequence || ' ' || state || ' ' || COALESCE(undone_sequence, '-')
             FROM operations ORDER BY sequence",
            "SELECT operation_id || ' ' || position || ' ' || state FROM operation_items ORDER BY 1",
        ] {
            let mut statement = connection.prepare(sql).expect("sql");
            let found = statement.query_map([], |row| row.get(0)).expect("rows");
            rows.extend(found.map(|row| row.expect("row")));
        }
        for name in ["图/a.png", "图/b.png", "别处/a.png", "别处/b.png"] {
            assert!(bench.folder.join(name).is_file(), "{name}");
        }
        rows as Vec<String>
    };
    let refused = |when: &str| {
        let before = rows();
        let nobody = order_steps::nobody();
        let error = loop {
            let error = try_batch(&bench, &nobody).expect_err("整批不做");
            // 引用在后台读，读完才知道没看全。
            if !error.contains("还没看完") {
                break error;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert!(
            error.contains("「页.html」打不开或者太大"),
            "{when}：{error}"
        );
        assert_eq!(rows(), before, "{when}");
    };

    let between = order_steps::visitor(|visit| {
        if visit == 0 {
            refused("次序写到一半");
        }
    });
    order_steps::drag(&bench, &place, ("图/a.png", "别处/d.png"), &between).expect("拖");
    assert!(between.0.get() > 0);
    let order = || order_steps::in_collection(&bench, &id);
    assert_eq!(order(), order_steps::DRAGGED);
    refused("次序写好了");
    order_steps::go(&bench, OperationAction::Undo, &order_steps::nobody());
    assert_eq!(order(), order_steps::INSIDE);
    refused("撤着");
    order_steps::go(&bench, OperationAction::Redo, &order_steps::nobody());
    assert_eq!(order(), order_steps::DRAGGED);
}
