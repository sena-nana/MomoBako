//! 合集、标签和重复项一起用的测试：一件素材在几个地方都有名字，磁盘上还是一份；哪一块做的都能整件撤。

use super::collections::{in_collection, members, save};
use super::grouping::open;
use super::operation::undo_operation;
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
