//! 用索引和不用索引结果必须一样；一路增量更新和从头重建的内容必须一样。

use super::super::asset_store::{self, AssetRow};
use super::super::conditions::{field_type, FieldType, HOST_FIELDS};
use super::super::test_support::{create_repository_without_initial_sync, create_test_state};
use super::*;
use crate::services::local_zone;
use serde_json::json;

pub(in super::super) struct Fixture {
    pub(in super::super) root: PathBuf,
    pub(in super::super) repo: RepositorySummary,
    pub(in super::super) connection: Connection,
    pub(in super::super) kinds: Arc<AssetKinds>,
}

pub(in super::super) fn kinds(extra: &str) -> Arc<AssetKinds> {
    let image = json!({ "id": "image", "match": [{ "extensions": ["jpg", "png", extra] }] });
    let game = json!({ "id": "game", "wholeFolder": true, "match": [{ "extensions": ["exe"] }] });
    Arc::new(AssetKinds::declared_by(
        [("game", &game), ("image", &image)].into_iter(),
    ))
}

pub(in super::super) const NOW: &str = "2026-12-01T00:00:00Z";

impl Fixture {
    pub(in super::super) fn new(label: &str) -> Self {
        let (state, root, repo_root, _) = create_test_state(label);
        let repo_id = create_repository_without_initial_sync(&state, &repo_root);
        let repo = state.load_repository_record(&repo_id).expect("repository");
        let connection = state
            .open_repository_connection(&repo_id, &repo.summary.path, &repo.backend_record)
            .expect("connection");
        let fixture = Self {
            root,
            repo: repo.summary,
            connection,
            kinds: kinds("webp"),
        };
        let long = "很长的说明".repeat(80);
        for (path, size, modified, tags, metadata) in [
            (
                "海报/夏日 A.JPG",
                100,
                "2026-01-05T08:00:00Z",
                vec!["海报", "Summer"],
                json!({
                    "rating": 5, "width": 800, "height": 600, "palette": ["#3366cc", "#ff0000"],
                    "note": "Hello 世界", "shotAt": "2026-10-18", "artist": "Mika"
                }),
            ),
            (
                "海报/秋.png",
                2_000_000,
                "2026-11-30T23:59:59.123456789Z",
                vec!["海报"],
                json!({
                    "rating": "4", "width": 600, "height": 2400, "color": "#3060c8", "note": "   ",
                    "shotAt": "2026/09/01", "artist": ["Mika", "Rin"]
                }),
            ),
            (
                "海报0/边上.png",
                5,
                "2026-03-01T00:00:00Z",
                vec![],
                json!({
                    "note": long, "extension": "假的", "layers": { "a": 1 }, "flag": true
                }),
            ),
            (
                "根目录.webp",
                7,
                "不是时间",
                vec!["草稿"],
                json!({
                    "rating": 0, "track": "1/12", "nested": [["x"]], "listeningStatus": "listening"
                }),
            ),
            (
                "游戏/主程序.exe",
                11,
                "2026-02-01T00:00:00Z",
                vec!["游戏"],
                json!({
                    "folderLevels": 1, "rating": 3
                }),
            ),
            (
                "游戏/数据/包.png",
                9_000,
                "2026-02-02T00:00:00Z",
                vec![],
                json!({ "rating": 5 }),
            ),
            (
                "没有元数据.txt",
                1,
                "2026-06-01T00:00:00Z",
                vec![],
                json!({}),
            ),
        ] {
            fixture.put(path, size, modified, &tags, &metadata);
        }
        let opened = fixture.id("根目录.webp");
        fixture
            .connection
            .execute(
                "INSERT INTO asset_progress (asset_id, repo_id, status, percent, last_opened_at)
                 VALUES (?1, ?2, 'inProgress', 40.4, '2026-12-02T00:00:00Z')",
                [&opened, &fixture.repo.repo_id],
            )
            .expect("progress");
        fixture
    }

    pub(in super::super) fn id(&self, path: &str) -> String {
        format!("id-{path}")
    }

    pub(in super::super) fn put(
        &self,
        path: &str,
        size: i64,
        modified: &str,
        tags: &[&str],
        metadata: &serde_json::Value,
    ) {
        let id = self.id(path);
        let filename = path.rsplit('/').next().unwrap_or(path);
        asset_store::insert_asset(
            &self.connection,
            &AssetRow {
                asset_id: &id,
                repo_id: &self.repo.repo_id,
                path,
                filename,
                extension: filename.rsplit('.').next().unwrap_or_default(),
                size_bytes: size,
                modified_at: modified,
                hash: None,
                status: "synced",
                thumbnail_path: None,
                is_virtual: false,
                provider_id: None,
                provider_item_id: None,
                source_payload: None,
                local_absolute_path: None,
            },
            NOW,
        )
        .expect("asset");
        for (key, value) in metadata.as_object().expect("metadata") {
            asset_store::put_metadata(&self.connection, &id, key, value, NOW).expect("metadata");
        }
        let tags = tags.iter().map(|tag| tag.to_string()).collect::<Vec<_>>();
        asset_store::replace_tags(&self.connection, &id, &tags).expect("tags");
    }

    /// 命中的路径。`indexed` 为假时整库逐条看。
    fn found(&self, condition: &Condition, indexed: bool) -> Vec<String> {
        let wanted = Wanted::Everything;
        let whole = WholeFolders::load(&self.connection, &self.repo.repo_id, &self.kinds)
            .expect("whole folders");
        let mut paths = if indexed {
            Candidates::load(&self.connection, &self.repo, &self.kinds, condition, wanted)
        } else {
            Candidates::load_among(
                &self.connection,
                &self.repo,
                &self.kinds,
                &whole,
                condition,
                wanted,
                None,
            )
        }
        .expect("candidates")
        .matching(condition)
        .into_iter()
        .map(|item| item.asset.path)
        .collect::<Vec<_>>();
        paths.sort();
        paths
    }

    /// 索引里有效的内容，不含编号。
    fn contents(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for sql in [
            "SELECT i.asset_id || '|' || f.name || '|' || t.term FROM asset_terms t
             JOIN asset_index i ON i.doc = t.doc JOIN asset_index_fields f ON f.field = t.field",
            "SELECT i.asset_id || '|' || f.name || '|' || t.value FROM asset_numbers t
             JOIN asset_index i ON i.doc = t.doc JOIN asset_index_fields f ON f.field = t.field",
            "SELECT i.asset_id || '|' || t.text FROM asset_text t JOIN asset_index i ON i.doc = t.doc",
        ] {
            let mut statement = self.connection.prepare(sql).expect("statement");
            let rows = statement
                .query_map([], |row| row.get::<_, String>(0))
                .expect("rows");
            lines.extend(rows.map(|row| row.expect("row")));
        }
        lines.sort();
        lines
    }
}

/// 每种字段、每种比较各来几条。
pub(in super::super) fn leaves() -> Vec<Condition> {
    let mut leaves = Vec::new();
    let mut add = |field: &str, op: &str, value: serde_json::Value| {
        leaves.push(Condition::field(field, op, value));
    };
    for field in HOST_FIELDS
        .into_iter()
        .chain(["asset.folder", "asset.text", "media.color"])
        .chain([
            "rating",
            "note",
            "comment",
            "shotAt",
            "extension",
            "layers",
            "nested",
            "flag",
        ])
        .chain([
            "track",
            "没有这个",
            "asset.unknown",
            "shotAt:month",
            "progressPercent",
        ])
    {
        add(field, "empty", json!(null));
        add(field, "present", json!(null));
        add(
            field,
            "is",
            json!(["海报", "jpg", "5", "image", "portrait", "4"]),
        );
        add(field, "contains", json!("海"));
        add(field, "gt", json!(4));
        add(field, "gte", json!(5));
        add(field, "lt", json!(5));
        add(field, "between", json!([5, 2_000]));
        add(field, "lte", json!("2026-10-18"));
        add(field, "gt", json!("2026-02-01"));
        add(field, "withinDays", json!(100_000));
        add(field, "withinDays", json!(0));
        add(field, "bogus", json!(1));
    }
    let long = "很长的说明".repeat(80);
    for (field, op, value) in [
        ("asset.folder", "within", json!("海报")),
        ("asset.folder", "within", json!(["游戏", "海报0"])),
        ("asset.folder", "within", json!("")),
        ("asset.text", "contains", json!("hello 世")),
        ("asset.text", "contains", json!("世")),
        ("asset.text", "contains", json!("test repo")),
        ("asset.text", "contains", json!("repo 夏日")),
        ("asset.name", "contains", json!("游戏")),
        ("note", "is", json!(long)),
        ("note", "is", json!(format!("{long}尾巴"))),
        ("note", "contains", json!("很长")),
        ("note", "contains", json!("mika")),
        ("artist", "is", json!("rin")),
        ("artist", "contains", json!("\"rin\"")),
        ("shotAt:month", "is", json!("2026-09")),
        ("shotAt:year", "is", json!("2026")),
        ("extension", "is", json!("png")),
        ("tags", "is", json!("summer")),
        ("media.color", "near", json!(["#3366cc"])),
        ("media.color", "near", json!(["红色"])),
        ("media.color", "near", json!(["#ffffff", "蓝"])),
        (
            "asset.modifiedAt",
            "between",
            json!(["2026-11-30", "2026-11-30"]),
        ),
        (
            "asset.modifiedAt",
            "lte",
            json!("2026-11-30T23:59:59.123456788Z"),
        ),
        ("listeningStatus", "is", json!("listening")),
        ("asset.sizeBytes", "is", json!("11")),
        ("asset.sizeBytes", "gt", json!(9_000)),
    ] {
        add(field, op, value);
    }
    leaves.push(Condition::any([]));
    leaves.push(Condition::Unread(json!({ "future": 1 })));
    leaves
}

/// 逐条、反过来、两两组合，用不用索引都一样。
fn assert_same(fixture: &Fixture) {
    let leaves = leaves();
    let check = |condition: Condition| {
        assert_eq!(
            fixture.found(&condition, true),
            fixture.found(&condition, false),
            "{condition:?}"
        );
    };
    for (at, leaf) in leaves.iter().enumerate() {
        let next = leaves[(at * 31 + 7) % leaves.len()].clone();
        check(leaf.clone());
        check(Condition::none([leaf.clone()]));
        check(Condition::none([Condition::all([
            leaf.clone(),
            next.clone(),
        ])]));
        check(Condition::any([leaf.clone(), next.clone()]));
        check(Condition::all([
            Condition::none([leaf.clone(), next.clone()]),
            Condition::any([next, Condition::field("rating", "present", json!(null))]),
        ]));
    }
}

/// 换时区不用重建索引：按天比的条件在正负时区里也要对得上。
#[test]
fn the_index_never_changes_an_answer() {
    let fixture = Fixture::new("index-same");
    for zone in [None, Some(8), Some(-11)] {
        local_zone::pretend_offset(zone);
        assert_same(&fixture);
    }
    local_zone::pretend_offset(None);
    fs::remove_dir_all(&fixture.root).ok();
}

/// 改过、还没补进索引的素材照样找得到。在事务里不补索引，正好停在这个状态。
#[test]
fn assets_waiting_for_the_index_are_still_found() {
    let fixture = Fixture::new("index-pending");
    let five = Condition::field("rating", "gte", json!(5));
    assert_eq!(fixture.found(&five, true).len(), 1);
    fixture.connection.execute_batch("BEGIN").expect("begin");
    let id = fixture.id("没有元数据.txt");
    asset_store::put_metadata(&fixture.connection, &id, "rating", &json!(5), NOW).expect("rate");
    let id = fixture.id("海报/夏日 A.JPG");
    asset_store::remove_metadata(&fixture.connection, &id, "rating").expect("unrate");
    assert_eq!(fixture.found(&five, true), ["没有元数据.txt"]);
    assert_same(&fixture);
    fixture.connection.execute_batch("COMMIT").expect("commit");
    assert_eq!(fixture.found(&five, true), ["没有元数据.txt"]);
    fs::remove_dir_all(&fixture.root).ok();
}

/// 改名、删除、改标签、改进度一路更新下来，和从头建一遍一样；换了类型清单会重建。
#[test]
fn updates_and_a_rebuild_agree() {
    let mut fixture = Fixture::new("index-rebuild");
    let any = Condition::field("rating", "present", json!(null));
    fixture.found(&any, true);
    let connection = &fixture.connection;
    let id = fixture.id("海报/秋.png");
    asset_store::relocate_asset(
        connection,
        &id,
        &asset_store::AssetLocation {
            path: "别处/冬.jpg",
            filename: "冬.jpg",
            extension: "jpg",
            modified_at: None,
        },
    )
    .expect("rename");
    asset_store::replace_tags(connection, &id, &["定稿".to_string()]).expect("tags");
    asset_store::mark_asset_deleted(connection, &fixture.id("海报0/边上.png"), NOW)
        .expect("delete");
    connection
        .execute("UPDATE asset_progress SET percent = 80", [])
        .expect("progress");
    assert_same(&fixture);
    let updated = fixture.contents();
    assert!(updated
        .iter()
        .any(|line| line == "id-海报/秋.png|asset.name|冬.jpg"));
    assert!(!updated
        .iter()
        .any(|line| line.starts_with("id-海报0/边上.png|")));
    fixture
        .connection
        .execute("DELETE FROM asset_index_info", [])
        .expect("forget");
    fixture.found(&any, true);
    assert_eq!(fixture.contents(), updated);

    let image = Condition::field("asset.kind", "is", json!("image"));
    let before = fixture.found(&image, true);
    fixture.kinds = kinds("txt");
    let after = fixture.found(&image, true);
    assert_ne!(before, after);
    assert_same(&fixture);
    fs::remove_dir_all(&fixture.root).ok();
}

/// 查得准的条件真的只看命中的那几件，不是每次都退回整库。
#[test]
fn exact_conditions_only_touch_what_matches() {
    let fixture = Fixture::new("index-narrow");
    let seen = |condition: Condition| {
        candidates(
            &fixture.connection,
            &fixture.repo,
            &fixture.kinds,
            &condition,
        )
        .map(|ids| ids.len())
    };
    let poster = Condition::field("tags", "is", json!("海报"));
    assert_eq!(seen(poster.clone()), Some(2));
    assert_eq!(seen(Condition::none([poster.clone()])), Some(5));
    let blue = Condition::field("media.color", "near", json!("#3366cc"));
    assert_eq!(seen(blue), Some(2));
    let landscape = Condition::field("media.shape", "is", json!("landscape"));
    assert_eq!(seen(poster.and(landscape)), Some(1));
    assert_eq!(seen(Condition::Unread(json!({}))), None);
    assert_eq!(seen(Condition::default()), None);
    for field in HOST_FIELDS {
        assert!(matches!(
            field_type(field),
            Some(FieldType::Text | FieldType::Number | FieldType::Time)
        ));
    }
    fs::remove_dir_all(&fixture.root).ok();
}

/// 查到一半时后台提交了一批，或者整个重建了一遍：不能漏，也不能对到别的素材上。
#[test]
fn a_commit_in_the_middle_of_a_lookup_changes_nothing() {
    let fixture = Fixture::new("index-snapshot");
    let connection = &fixture.connection;
    let repo_id = &fixture.repo.repo_id;
    let poster = Condition::field("tags", "is", json!("海报"));
    let mut expected = [fixture.id("海报/夏日 A.JPG"), fixture.id("海报/秋.png")];
    expected.sort();
    fixture.found(&poster, true);
    let other = Connection::open(connection.path().expect("path")).expect("second connection");
    let looked_up = |after_leaves: &dyn Fn()| {
        let mut ids = lookup::narrowed(
            connection,
            &fixture.repo,
            &fixture.kinds,
            &poster,
            after_leaves,
        )
        .expect("lookup")
        .expect("narrowed");
        ids.sort();
        ids
    };
    let one_batch = || {
        let done = build::write(&other, |tx| {
            build::index_batch(tx, repo_id, &fixture.kinds, 1_000)
        });
        assert!(done.expect("batch") > 0);
    };
    let ids = looked_up(&|| {
        asset_store::put_metadata(&other, &expected[0], "note", &json!("改过"), NOW).expect("note");
        one_batch();
    });
    assert_eq!(ids, expected);
    // 倒着重新编号，每个编号都换了素材。
    let ids = looked_up(&|| {
        build::write(&other, |tx| build::reset(tx, &fixture.kinds)).expect("reset");
        let mut queued = other
            .prepare("SELECT asset_id FROM asset_index_queue ORDER BY asset_id DESC")
            .expect("queue");
        let queued = queued
            .query_map([], |row| row.get::<_, String>(0))
            .expect("rows")
            .collect::<Result<Vec<_>, _>>()
            .expect("ids");
        other
            .execute("DELETE FROM asset_index_queue", [])
            .expect("clear");
        for id in queued {
            other
                .execute("INSERT INTO asset_index_queue VALUES (?1)", [id])
                .expect("requeue");
            one_batch();
        }
    });
    assert_eq!(ids, expected);
    assert_eq!(looked_up(&|| {}), expected);
    drop(other);
    fs::remove_dir_all(&fixture.root).ok();
}

/// 索引的表没了或者坏了，搜索照样整库看；再打开时补建，素材也照常能改。
#[test]
fn a_broken_index_never_fails_a_search() {
    let fixture = Fixture::new("index-broken");
    let connection = &fixture.connection;
    let poster = Condition::field("tags", "is", json!("海报"));
    let expected = fixture.found(&poster, true);
    let narrowed = || candidates(connection, &fixture.repo, &fixture.kinds, &poster);
    for damage in [
        "DROP TABLE asset_index_queue",
        "DROP TABLE asset_terms",
        "DROP TABLE asset_terms; CREATE TABLE asset_terms (wrong TEXT)",
        "DROP TABLE asset_index_info; DROP TABLE asset_index; DROP TABLE asset_text",
    ] {
        connection.execute_batch(damage).expect(damage);
        assert_eq!(narrowed(), None, "{damage}");
        assert_eq!(fixture.found(&poster, true), expected, "{damage}");
        connection
            .execute_batch("DROP TABLE IF EXISTS asset_terms")
            .expect("drop");
        repair_tables(connection);
        assert_eq!(fixture.found(&poster, true), expected, "{damage}");
        assert_eq!(narrowed().map(|ids| ids.len()), Some(2), "{damage}");
    }
    // 触发器缺着的时候改的，补建以后也找得到。
    connection
        .execute_batch("DROP TRIGGER index_tag_insert")
        .expect("trigger");
    let id = fixture.id("没有元数据.txt");
    asset_store::replace_tags(connection, &id, &["海报".to_string()]).expect("tags");
    super::super::registry_store::ensure_repository_schema_current(connection).expect("reopen");
    assert_eq!(fixture.found(&poster, true).len(), 3);
    fs::remove_dir_all(&fixture.root).ok();
}

/// 要动库文件的操作叫停后台、等它退出；等不到就报错；占着的时候后台不再开始。
#[test]
fn the_background_worker_steps_aside() {
    let fixture = Fixture::new("index-pause");
    let connection = &fixture.connection;
    fixture.found(&Condition::field("rating", "present", json!(null)), true);
    let touch = || {
        let id = fixture.id("没有元数据.txt");
        asset_store::put_metadata(connection, &id, "rating", &json!(1), NOW).expect("rate");
    };
    let waiting = || {
        connection
            .query_row("SELECT COUNT(*) FROM asset_index_queue", [], |row| {
                row.get::<_, i64>(0)
            })
            .expect("queue")
    };
    let folder = Path::new(&fixture.repo.path);
    let database = PathBuf::from(connection.path().expect("path"));
    // 后台一直不退出，叫停等不到。
    let working = worker::Working::claim(&database).expect("claimed");
    assert!(worker::Working::claim(&database).is_none());
    assert!(worker::pause_within(folder, Duration::from_millis(50)).is_err());
    assert!(working.stop.load(std::sync::atomic::Ordering::Relaxed));
    // 崩溃了也会让出来。
    let crashed = thread::spawn(move || {
        let _working = working;
        panic!("后台崩溃");
    });
    assert!(crashed.join().is_err());
    let paused = pause(folder).expect("paused");
    touch();
    worker::spawn(connection, &fixture.repo.repo_id, &fixture.kinds);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(waiting(), 1);
    drop(paused);
    worker::spawn(connection, &fixture.repo.repo_id, &fixture.kinds);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while waiting() > 0 && std::time::Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(waiting(), 0);
    drop(pause(folder).expect("finished"));
    fs::remove_dir_all(&fixture.root).ok();
}

/// 上次没清成的旧行，没有新改动时查一次也会再清。
#[test]
fn leftovers_are_cleaned_without_new_changes() {
    let fixture = Fixture::new("index-stale");
    let any = Condition::field("rating", "present", json!(null));
    fixture.found(&any, true);
    fixture
        .connection
        .execute_batch(
            "INSERT INTO asset_numbers VALUES (1, 1.0, 999999);
             INSERT OR REPLACE INTO asset_index_info VALUES ('stale', '5000');",
        )
        .expect("leftovers");
    fixture.found(&any, true);
    let left = || {
        fixture
            .connection
            .query_row(
                "SELECT COUNT(*) FROM asset_numbers WHERE doc = 999999",
                [],
                |row| row.get::<_, i64>(0),
            )
            .expect("count")
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while left() > 0 && std::time::Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(left(), 0);
    fs::remove_dir_all(&fixture.root).ok();
}
