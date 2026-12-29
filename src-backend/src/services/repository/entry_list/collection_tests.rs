//! 看合集和手动次序：用索引列的和整库逐条看的一样，名单和次序变了版本也变。

use super::tests::{fixture, listed, sorted, whole_rows};
use super::*;
use crate::services::repository::asset_store;
use crate::services::repository::collections::Container;
use crate::services::repository::search_index::tests::{Fixture, NOW};
use serde_json::json;

/// 往合集或文件夹里放一件，`rank` 空的是没有排过。
fn place(fixture: &Fixture, container: &Container<'_>, path: &str, rank: Option<&str>) {
    fixture
        .connection
        .execute(
            "INSERT INTO placements (repo_id, container_kind, container_id, asset_id, rank, added_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                fixture.repo.library,
                container.kind.as_str(),
                container.id,
                fixture.id(path),
                rank,
                NOW
            ],
        )
        .expect("place");
}

fn collection(fixture: &Fixture) -> Container<'static> {
    let sql = "INSERT INTO collections (collection_id, repo_id, name, created_at, updated_at)
               VALUES ('c', ?1, '合集', ?2, ?2)";
    let values = params![fixture.repo.library, NOW];
    fixture.connection.execute(sql, values).expect("collection");
    Container::collection("c")
}

fn paths(list: &EntryList) -> Vec<&str> {
    list.rows.iter().map(|row| row.path.as_str()).collect()
}

/// 索引坏了、整库逐条看的结果。看完把索引还回去。
fn without_index(fixture: &Fixture, query: &EntryQuery) -> EntryList {
    let connection = &fixture.connection;
    connection
        .execute_batch("ALTER TABLE asset_rows RENAME TO asset_rows_away")
        .expect("break");
    let list = listed(fixture, query);
    let gone = connection.prepare("SELECT 1 FROM asset_rows").is_err();
    assert!(gone, "中途没有把索引补回来");
    connection
        .execute_batch(
            "DROP TABLE IF EXISTS asset_rows; ALTER TABLE asset_rows_away RENAME TO asset_rows",
        )
        .expect("repair");
    list
}

/// 合集和条件一起用：等于整个库里满足条件的、又在名单里的。
#[test]
fn a_collection_is_the_members_that_match() {
    let fixture = fixture("list-collection");
    let container = collection(&fixture);
    // 藏在整件文件夹里的那张图，亲手放进来的也要列出来。
    let members = [
        "集/2.png",
        "海报/秋.png",
        "集/A1.jpg",
        "游戏/主程序.exe",
        "游戏/数据/包.png",
        "没有元数据.txt",
    ];
    for path in members {
        place(&fixture, &container, path, None);
    }
    let conditions = [
        Condition::default(),
        Condition::field("rating", "gte", json!(4)),
        Condition::none([Condition::field("tags", "is", json!("海报"))]),
        Condition::field("asset.folder", "within", json!("集")),
    ];
    for condition in conditions {
        for sort in [Vec::new(), sorted("rating", "desc")] {
            let everywhere = EntryQuery {
                sort,
                ..EntryQuery::of(condition.clone())
            };
            let query = EntryQuery {
                collection_id: Some("c".to_string()),
                ..everywhere.clone()
            };
            let list = listed(&fixture, &query);
            let expected = whole_rows(&fixture, &everywhere);
            let expected = expected
                .iter()
                .map(|entry| entry.path.as_str())
                .filter(|path| members.contains(path))
                .collect::<Vec<_>>();
            let mut shown = paths(&list);
            shown.retain(|path| *path != "游戏/数据/包.png");
            assert_eq!(shown, expected, "{query:?}");
            assert_eq!(list.total, list.rows.len());

            // 排着队没索引到的也一样。
            let sql = "UPDATE assets SET modified_at = modified_at WHERE path LIKE '集/%'";
            fixture.connection.execute(sql, []).expect("queue");
            assert_eq!(listed(&fixture, &query).rows, list.rows, "{query:?}");
            let slow = without_index(&fixture, &query);
            assert_eq!(slow.rows, list.rows, "{query:?}");
            assert_eq!(slow.groups, list.groups, "{query:?}");
        }
    }
    let all = EntryQuery {
        collection_id: Some("c".to_string()),
        ..EntryQuery::default()
    };
    assert_eq!(listed(&fixture, &all).total, members.len());
    let missing = EntryQuery {
        collection_id: Some("没有".to_string()),
        ..EntryQuery::default()
    };
    let (repo, kinds) = (&fixture.repo, &fixture.kinds);
    let error = list_entries(&fixture.connection, repo, kinds, &missing, None);
    assert!(error.is_err(), "合集不在了不能当成空的");
    fs::remove_dir_all(&fixture.root).ok();
}

/// 排过的按次序，没排过的在最后、旧的在前，和方向没有关系；没有合集也没有文件夹时不能这样排。
#[test]
fn manual_order_belongs_to_one_place() {
    let fixture = fixture("list-manual");
    let container = collection(&fixture);
    for (path, rank) in [
        ("集/2.png", Some("k")),
        ("集/10.png", Some("V")),
        ("集/02.png", None),
        ("集/A1.jpg", None),
        ("海报/秋.png", Some("Vk")),
    ] {
        place(&fixture, &container, path, rank);
    }
    // 同一件在文件夹里有另一个次序。
    let folder = "folder-集";
    let sql = "INSERT INTO folder_ids (folder_id, repo_id, path, last_seen_at)
               VALUES (?1, ?2, '集', ?3)";
    let values = params![folder, fixture.repo.library, NOW];
    fixture.connection.execute(sql, values).expect("folder");
    place(&fixture, &Container::folder(folder), "集/2.png", Some("a"));
    place(&fixture, &Container::folder(folder), "集/a.txt", Some("b"));

    for direction in ["asc", "desc"] {
        let query = EntryQuery {
            sort: sorted("manual", direction),
            collection_id: Some("c".to_string()),
            ..EntryQuery::default()
        };
        let list = listed(&fixture, &query);
        // 收集时间：集/A1.jpg 是 3 月，集/02.png 没有，看修改时间，是 5 月。
        let expected = [
            "集/10.png",
            "海报/秋.png",
            "集/2.png",
            "集/A1.jpg",
            "集/02.png",
        ];
        assert_eq!(paths(&list), expected);
        assert_eq!(without_index(&fixture, &query).rows, list.rows);
        let query = EntryQuery {
            sort: sorted("manual", direction),
            ..EntryQuery::of(Condition::all([
                Condition::field("asset.folder", "within", json!("集")),
                Condition::field("tags", "is", json!("海报")),
            ]))
        };
        let list = listed(&fixture, &query);
        assert_eq!(paths(&list)[..3], ["集/2.png", "集/a.txt", "集/A1.jpg"]);
        assert_eq!(without_index(&fixture, &query).rows, list.rows);
    }
    let nowhere = EntryQuery {
        sort: sorted("manual", "asc"),
        ..EntryQuery::default()
    };
    let (repo, kinds) = (&fixture.repo, &fixture.kinds);
    assert!(list_entries(&fixture.connection, repo, kinds, &nowhere, None).is_err());
    fs::remove_dir_all(&fixture.root).ok();
}

/// 放进、换次序、拿出都换版本，重建索引以后还接着数。
#[test]
fn the_revision_follows_members_and_order() {
    let fixture = fixture("list-placed");
    let container = collection(&fixture);
    let query = EntryQuery {
        collection_id: Some("c".to_string()),
        ..EntryQuery::default()
    };
    let revision = || listed(&fixture, &query).revision.expect("revision");
    let mut last = revision();
    place(&fixture, &container, "集/2.png", Some("V"));
    for sql in [
        "UPDATE placements SET rank = 'k'",
        "DELETE FROM placements",
        "DELETE FROM asset_index_info",
        "INSERT INTO placements SELECT repo_id, 'collection', 'c', asset_id, NULL, '1' FROM assets",
    ] {
        let now = revision();
        assert_ne!(now, last, "{sql} 以前");
        assert_eq!(revision(), now);
        last = now;
        fixture.connection.execute(sql, []).expect("change");
    }
    assert_ne!(revision(), last);
    asset_store::replace_tags(&fixture.connection, "id-集/2.png", &[]).expect("tags");
    assert_ne!(revision(), last);
    fs::remove_dir_all(&fixture.root).ok();
}
