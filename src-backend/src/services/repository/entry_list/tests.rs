//! 清单和整行的旧查法对照：编号、次序、总数、类型和组都一样；翻页时库变了也说得清。

use super::super::asset_store;
use super::super::browser::sort_selected;
use super::super::search_index::tests::{leaves, Fixture, NOW};
use super::*;
use serde_json::json;

/// 图片按 `series` 成组、按 `no` 编号；程序能代表整个文件夹。
fn grouping_kinds() -> Arc<AssetKinds> {
    let image = json!({
        "id": "image", "match": [{ "extensions": ["jpg", "png", "webp"] }],
        "group": { "label": "系列", "by": ["series"], "title": "series", "subtitle": "artist",
                   "order": ["no"], "unit": "张" }
    });
    let game = json!({ "id": "game", "wholeFolder": true, "match": [{ "extensions": ["exe"] }] });
    Arc::new(AssetKinds::declared_by(
        [("game", &game), ("image", &image)].into_iter(),
    ))
}

/// 在共用的那几件之外，再放几组和几条容易排错的路径。
pub(super) fn fixture(label: &str) -> Fixture {
    let mut fixture = Fixture::new(label);
    fixture.kinds = grouping_kinds();
    for (path, metadata) in [
        (
            "集/10.png",
            json!({ "series": "夜", "no": 10, "rating": 5 }),
        ),
        (
            "集/2.png",
            json!({ "series": "夜", "no": "2/12", "artist": "Mika" }),
        ),
        (
            "集/02.png",
            json!({ "series": "夜 ", "no": 4, "rating": 1 }),
        ),
        (
            "集/A1.jpg",
            json!({ "series": "昼", "rating": 5, "addedToLibraryAt": "2026-03-04T01:02:03Z" }),
        ),
        (
            "集/a1.jpg",
            json!({ "series": "昼", "width": 30, "height": 10 }),
        ),
        (
            "集/a01.jpg",
            json!({ "series": "独一份", "addedToLibraryAt": "看不懂" }),
        ),
        (
            "集/a-1.txt",
            json!({ "manualGroup": { "id": "m", "title": "手动" }, "rating": 4 }),
        ),
        (
            "集/a.txt",
            json!({ "manualGroup": { "id": "m", "title": "手动" } }),
        ),
        ("游戏/数据/深/另.exe", json!({ "folderLevels": 1 })),
    ] {
        fixture.put(path, 50, "2026-05-05T00:00:00Z", &["海报"], &metadata);
    }
    fixture
}

pub(super) fn listed(fixture: &Fixture, query: &EntryQuery) -> EntryList {
    list_entries(
        &fixture.connection,
        &fixture.repo,
        &fixture.kinds,
        query,
        None,
    )
    .expect("list")
}

/// 旧的整行查法：读出全部内容再判断、排序、成组、截断。
pub(super) fn whole_rows(fixture: &Fixture, query: &EntryQuery) -> Vec<FileBrowserEntry> {
    let Fixture {
        connection,
        repo,
        kinds,
        ..
    } = fixture;
    let whole = WholeFolders::load(connection, &repo.library, kinds).expect("whole folders");
    let wanted = Wanted::Everything;
    let mut selected = Candidates::load_among(
        connection,
        repo,
        kinds,
        &whole,
        &query.condition,
        wanted,
        None,
    )
    .expect("candidates")
    .matching(&query.condition);
    let sorts = DirectorySorts::load(connection, &repo.library, &query.sort).expect("sorts");
    sort_selected(&mut selected, &sorts);
    let mut entries = selected
        .into_iter()
        .map(FileBrowserEntry::from)
        .collect::<Vec<_>>();
    kinds.attach_groups(&mut entries);
    kinds
        .attach_library_gaps(connection, &repo.library, &mut entries)
        .expect("gaps");
    if let Some(limit) = query.limit {
        entries.truncate(limit);
    }
    entries
}

fn assert_same(fixture: &Fixture, query: &EntryQuery) {
    let list = listed(fixture, query);
    let entries = whole_rows(fixture, query);
    assert_eq!(list.total, entries.len(), "{query:?}");
    assert_eq!(list.rows.len(), entries.len(), "{query:?}");
    for (row, entry) in list.rows.iter().zip(&entries) {
        assert_eq!(Some(&row.asset_id), entry.asset_id.as_ref(), "{query:?}");
        assert_eq!(row.path, entry.path);
        assert_eq!(Some(row.size_bytes), entry.size_bytes, "{}", row.path);
        let kind = row.kind.map(|kind| list.kinds[kind].as_str());
        assert_eq!(kind, entry.asset_kind.as_deref(), "{}", row.path);
        let folder = entry.work_folder.as_ref().map(|folder| &folder.path);
        assert_eq!(row.work_folder.as_ref(), folder, "{}", row.path);
        let progress = entry.metadata.get("progressPercent");
        assert_eq!(
            row.progress,
            progress.and_then(|at| at.as_f64()),
            "{}",
            row.path
        );
        let group = row
            .group
            .map(|place| (&list.groups[place.index], place.position));
        let group = group.map(|(group, at)| {
            (
                &group.key,
                &group.label,
                group.count,
                at,
                &group.unit,
                &group.missing,
            )
        });
        let expected = entry.asset_group.as_ref().map(|group| {
            (
                &group.key,
                &group.label,
                group.count,
                group.position,
                &group.unit,
                &group.missing,
            )
        });
        assert_eq!(group, expected, "{}：{query:?}", row.path);
    }
    // 组按出现的先后，每组都有行，标题取最先列出来的那个成员的。
    for (index, group) in list.groups.iter().enumerate() {
        let first = list
            .rows
            .iter()
            .position(|row| row.group.is_some_and(|at| at.index == index));
        let lead = entries[first.expect("组里有行")]
            .asset_group
            .as_ref()
            .expect("group");
        assert_eq!(
            (&group.title, &group.subtitle),
            (&lead.title, &lead.subtitle)
        );
    }
}

pub(super) fn sorted(field: &str, direction: &str) -> Vec<SearchSort> {
    vec![SearchSort {
        field: field.into(),
        direction: direction.into(),
    }]
}

/// 每种条件都和整行的旧查法一样，索引刚补好、还排着队、在不在事务里都一样。
#[test]
fn a_list_matches_the_whole_rows() {
    let fixture = fixture("list-same");
    let leaves = leaves();
    let check = |condition: Condition| assert_same(&fixture, &EntryQuery::of(condition));
    let sweep = || {
        check(Condition::default());
        for (at, leaf) in leaves.iter().enumerate() {
            let next = leaves[(at * 31 + 7) % leaves.len()].clone();
            check(leaf.clone());
            check(Condition::none([leaf.clone()]));
            check(Condition::none([Condition::all([
                leaf.clone(),
                next.clone(),
            ])]));
            check(Condition::any([leaf.clone(), next]));
        }
    };
    sweep();
    // 在事务里不补索引，改过的停在队列里。
    fixture.connection.execute_batch("BEGIN").expect("begin");
    let id = fixture.id("集/10.png");
    asset_store::put_metadata(&fixture.connection, &id, "no", &json!(3), NOW).expect("number");
    asset_store::remove_metadata(&fixture.connection, &fixture.id("集/A1.jpg"), "series")
        .expect("leave the group");
    asset_store::mark_asset_deleted(&fixture.connection, &fixture.id("海报/秋.png"), NOW)
        .expect("delete");
    sweep();
    fixture.connection.execute_batch("COMMIT").expect("commit");
    sweep();
    fs::remove_dir_all(&fixture.root).ok();
}

/// 各种排序和截断；键一样、只差前导零和大小写的也要排得一样。
#[test]
fn a_list_is_sorted_like_the_whole_rows() {
    let fixture = fixture("list-sorted");
    // 索引的取值表推得出来和推不出来的各种写法。
    let long = |end: &str| json!("长".repeat(300) + end);
    for (path, mood) in [
        ("集/10.png", json!(" Calm ")),
        ("集/2.png", json!("calm")),
        ("集/02.png", json!(["b", "a"])),
        ("集/A1.jpg", json!("10")),
        ("集/a1.jpg", json!(9)),
        ("集/a01.jpg", json!("2026-03-04")),
        ("集/a-1.txt", long("乙")),
        ("集/a.txt", long("甲")),
        ("游戏/数据/深/另.exe", json!({ "深": 1 })),
        ("海报/秋.png", json!([" ", "Zeal"])),
    ] {
        let id = fixture.id(path);
        asset_store::put_metadata(&fixture.connection, &id, "mood", &mood, NOW).expect("mood");
    }
    for field in [
        "name",
        "path",
        "extension",
        "sizeBytes",
        "modifiedAt",
        "asset.addedAt",
        "rating",
        "metadata.no",
        "metadata.mood",
        "metadata.series",
        "metadata.manualGroup",
        "metadata.lastOpenedAt",
    ] {
        for direction in ["asc", "desc"] {
            for limit in [None, Some(3), Some(9)] {
                let sort = sorted(field, direction);
                assert_same(
                    &fixture,
                    &EntryQuery {
                        sort,
                        limit,
                        ..EntryQuery::default()
                    },
                );
            }
        }
    }
    // 评分里混进文字时，存在行里的不够用，要读元数据。
    let id = fixture.id("集/a1.jpg");
    asset_store::put_metadata(&fixture.connection, &id, "rating", &json!("很好"), NOW)
        .expect("odd rating");
    for direction in ["asc", "desc"] {
        let sort = sorted("rating", direction);
        assert_same(
            &fixture,
            &EntryQuery {
                sort,
                ..EntryQuery::default()
            },
        );
    }
    // 还没补上索引的几件按编号读。
    fixture.connection.execute_batch("BEGIN").expect("begin");
    let id = fixture.id("集/2.png");
    asset_store::put_metadata(&fixture.connection, &id, "mood", &json!("zz"), NOW).expect("mood");
    for direction in ["asc", "desc"] {
        let sort = [sorted("metadata.mood", direction), sorted("name", "asc")].concat();
        assert_same(
            &fixture,
            &EntryQuery {
                sort,
                ..EntryQuery::default()
            },
        );
    }
    fixture.connection.execute_batch("COMMIT").expect("commit");
    let both = [sorted("rating", "desc"), sorted("name", "desc")].concat();
    assert_same(
        &fixture,
        &EntryQuery {
            sort: both,
            ..EntryQuery::default()
        },
    );
    let shuffled = EntryQuery {
        sort: sorted("random", "asc"),
        ..EntryQuery::default()
    };
    let ids = |query| {
        let rows = listed(&fixture, query).rows.into_iter();
        let mut ids = rows.map(|row| row.asset_id).collect::<Vec<_>>();
        ids.sort();
        ids
    };
    assert_eq!(ids(&shuffled), ids(&EntryQuery::default()));
    fs::remove_dir_all(&fixture.root).ok();
}

/// 索引坏了或者整个没有，结果不变，只是说不出版本。
#[test]
fn a_list_survives_a_broken_index() {
    let fixture = fixture("list-broken");
    let query = EntryQuery::of(Condition::field("tags", "is", json!("海报")));
    let expected = listed(&fixture, &query);
    assert!(expected.revision.is_some());
    for damage in [
        "DROP TABLE asset_rows; CREATE TABLE asset_rows (wrong TEXT)",
        "DROP TABLE asset_rows",
        "DROP TABLE asset_index_queue",
    ] {
        fixture.connection.execute_batch(damage).expect(damage);
        assert_eq!(listed(&fixture, &query).rows, expected.rows, "{damage}");
        assert_same(&fixture, &query);
    }
    assert_eq!(listed(&fixture, &query).revision, None);
    fs::remove_dir_all(&fixture.root).ok();
}

/// 改内容、改标签、删除、换类型清单，版本都会变；什么都没动时不变。
#[test]
fn the_revision_follows_every_change() {
    let mut fixture = fixture("list-revision");
    let query = EntryQuery::default();
    let revision = |fixture: &Fixture| listed(fixture, &query).revision.expect("revision");
    let mut last = revision(&fixture);
    assert_eq!(revision(&fixture), last);
    let changes: [(&str, &dyn Fn(&Connection)); 4] = [
        ("元数据", &|connection| {
            let id = "id-集/2.png";
            asset_store::put_metadata(connection, id, "rating", &json!(2), NOW).expect("rate");
        }),
        ("标签", &|connection| {
            asset_store::replace_tags(connection, "id-集/2.png", &[]).expect("tags");
        }),
        ("删除", &|connection| {
            asset_store::mark_asset_deleted(connection, "id-集/2.png", NOW).expect("delete");
        }),
        ("重建", &|connection| {
            connection
                .execute("DELETE FROM asset_index_info", [])
                .expect("forget");
        }),
    ];
    for (name, change) in changes {
        change(&fixture.connection);
        let now = revision(&fixture);
        assert_ne!(now, last, "{name}");
        last = now;
    }
    let sql = "UPDATE assets SET last_accessed_at = '2026-12-02T00:00:00Z'";
    fixture.connection.execute(sql, []).expect("access");
    assert_eq!(revision(&fixture), last, "访问时间不算");
    let image = json!({ "id": "picture", "match": [{ "extensions": ["png"] }] });
    fixture.kinds = Arc::new(AssetKinds::declared_by([("picture", &image)].into_iter()));
    assert_ne!(revision(&fixture), last, "类型清单");
    fs::remove_dir_all(&fixture.root).ok();
}

/// 播放中几秒记一次进度：内容的版本不变，用到进度的条件和排序另有版本；带着种子重列，随机的次序也不变。
#[test]
fn progress_does_not_count_as_a_content_change() {
    let fixture = fixture("list-progress");
    let query = |condition: Condition, sort: Vec<SearchSort>| EntryQuery {
        sort,
        ..EntryQuery::of(condition)
    };
    let plain = query(Condition::default(), sorted("random", "asc"));
    let following = [
        query(
            Condition::field("progress.percent", "gte", json!(10)),
            Vec::new(),
        ),
        query(
            Condition::none([Condition::field("listeningStatus", "present", json!(null))]),
            Vec::new(),
        ),
        query(
            Condition::default(),
            sorted("metadata.lastOpenedAt", "desc"),
        ),
    ];
    let before = listed(&fixture, &plain);
    assert_eq!(before.progress_revision, None);
    let watched = following.each_ref().map(|query| listed(&fixture, query));
    for percent in [50, 60] {
        fixture
            .connection
            .execute("UPDATE asset_progress SET percent = ?1", [percent])
            .expect("progress");
        let again = list_entries(
            &fixture.connection,
            &fixture.repo,
            &fixture.kinds,
            &plain,
            before.seed,
        )
        .expect("list");
        assert_eq!(again.revision, before.revision);
        assert_eq!(again.seed, before.seed);
        let ids = |list: &EntryList| {
            let rows = list.rows.iter();
            rows.map(|row| row.asset_id.clone()).collect::<Vec<_>>()
        };
        assert_eq!(ids(&again), ids(&before));
        for (query, last) in following.iter().zip(&watched) {
            let now = listed(&fixture, query);
            assert_eq!(now.revision, last.revision, "{query:?}");
            assert!(now.progress_revision.is_some());
            assert_ne!(now.progress_revision, last.progress_revision, "{query:?}");
        }
    }
    // 进度和内容一起变了的，内容的版本照常变。
    fixture
        .connection
        .execute_batch(
            "UPDATE asset_progress SET percent = 70;
             UPDATE metadata SET value_json = '1' WHERE key = 'rating'",
        )
        .expect("both");
    assert_ne!(listed(&fixture, &plain).revision, before.revision);
    assert_same(&fixture, &following[0]);
    fs::remove_dir_all(&fixture.root).ok();
}

/// 在线条目照样列出来，标明没有本地文件。
#[test]
fn online_entries_are_listed_like_the_whole_rows() {
    let fixture = fixture("list-online");
    fixture
        .connection
        .execute_batch(
            "UPDATE assets SET is_virtual = 1, provider_id = 'p', provider_item_id = path
             WHERE path LIKE '集/%'",
        )
        .expect("online");
    for query in [
        EntryQuery::default(),
        EntryQuery {
            sort: sorted("rating", "desc"),
            ..EntryQuery::of(Condition::field("tags", "is", json!("海报")))
        },
    ] {
        assert_same(&fixture, &query);
        let entries = whole_rows(&fixture, &query);
        let online = entries.iter().map(|entry| entry.is_virtual);
        let rows = listed(&fixture, &query).rows;
        assert!(rows.iter().map(|row| row.online).eq(online));
        assert!(rows.iter().any(|row| row.online));
    }
    fs::remove_dir_all(&fixture.root).ok();
}

/// 别人占着写锁，索引补不进去：改过的逐条看，结果不变，只是说不出版本。
#[test]
fn a_list_is_right_while_the_index_cannot_be_written() {
    let fixture = fixture("list-locked");
    let query = EntryQuery {
        sort: sorted("rating", "desc"),
        ..EntryQuery::of(Condition::field("rating", "gte", json!(4)))
    };
    assert!(listed(&fixture, &query).revision.is_some());
    let id = fixture.id("集/2.png");
    asset_store::put_metadata(&fixture.connection, &id, "rating", &json!(5), NOW).expect("rate");
    let path = fixture.connection.path().expect("path").to_string();
    let other = Connection::open(path).expect("another connection");
    other.execute_batch("BEGIN IMMEDIATE").expect("lock");
    assert_same(&fixture, &query);
    let list = listed(&fixture, &query);
    assert!(list.rows.iter().any(|row| row.asset_id == id));
    assert_eq!(list.revision, None);
    other.execute_batch("ROLLBACK").expect("unlock");
    assert!(listed(&fixture, &query).revision.is_some());
    fs::remove_dir_all(&fixture.root).ok();
}

/// 索引里的字节键和逐段比较的先后一样，只有前导零分不出来。
#[test]
fn natural_keys_order_like_the_comparison() {
    use super::super::asset_group::{natural_cmp, natural_key};
    let long = "9".repeat(300);
    let texts = [
        "", "0", "00", "1", "01", "2", "10", "a", "a0", "a1", "a01", "a2", "a10", "a10b", "a-1",
        "a 1", "a/1", "a.b", "a1.b", "a1b2", "a1b10", "ab", "-1", "z", "夜1", "夜10", "夜2", "夜",
        "\u{1}", "a\u{1}", &long,
    ];
    for left in texts {
        for right in texts {
            let keys = natural_key(left).cmp(&natural_key(right));
            let order = natural_cmp(left, right);
            if keys.is_eq() {
                let bare = |text: &str| text.replace('0', "");
                assert_eq!(bare(left), bare(right), "{left} {right}");
            } else {
                assert_eq!(keys, order, "{left} {right}");
            }
        }
    }
}
