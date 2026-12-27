//! 分面、分组、范围列表、播放进度和数据库升级的测试。

use super::*;

/// 造一个资源库：每个文件给出路径和元数据，返回路径到素材 id 的对照。
pub(super) fn library(
    name: &str,
    files: &[(&str, serde_json::Value)],
) -> (RepositoryState, PathBuf, String, BTreeMap<String, String>) {
    let (state, root, repo_root, _) = create_test_state(name);
    for (path, _) in files {
        let file = repo_root.join(path);
        fs::create_dir_all(file.parent().expect("parent")).expect("folder");
        fs::write(file, path.as_bytes()).expect("file");
    }
    let repo_id = create_repository_for_path(&state, &repo_root);
    let connection = open(&state, &repo_id);
    let mut ids = BTreeMap::new();
    for (path, metadata) in files {
        let asset_id: String = connection
            .query_row(
                "SELECT asset_id FROM assets WHERE path = ?1",
                [path],
                |row| row.get(0),
            )
            .expect("asset");
        for (key, value) in metadata.as_object().expect("metadata") {
            put_test_metadata(&connection, &asset_id, key, value).expect("metadata");
        }
        ids.insert(path.to_string(), asset_id);
    }
    (state, root, repo_id, ids)
}

pub(super) fn open(state: &RepositoryState, repo_id: &str) -> Connection {
    let repo = state.load_repository_record(repo_id).expect("record");
    state
        .open_repository_connection(
            &repo.summary.repo_id,
            &repo.summary.path,
            &repo.backend_record,
        )
        .expect("connection")
}

fn music() -> Vec<(&'static str, serde_json::Value)> {
    use serde_json::json;
    vec![
        (
            "音乐/a1.mp3",
            json!({"artist": "林间", "album": "夜航", "year": 2024, "durationMs": 1000, "trackNumber": 2}),
        ),
        (
            "音乐/a2.flac",
            json!({"artist": "林间", "album": "夜航", "year": "2024", "durationMs": 2000, "trackNumber": 1}),
        ),
        (
            "音乐/b1.mp3",
            json!({"artist": ["北纬", "Guest"], "album": "白噪", "year": 2021}),
        ),
        (
            "音乐/b2.mp3",
            json!({"artist": "guest", "album": "精选", "albumArtist": "甲"}),
        ),
        (
            "音乐/b3.mp3",
            json!({"artist": "Guest", "album": "精选", "albumArtist": "乙"}),
        ),
        ("音乐/c.mp3", json!({"artist": "北纬"})),
        ("音乐集/d.mp3", json!({"artist": "别处", "album": "别处"})),
        ("照片/p1.jpg", json!({"shotAt": "2026/10/18 16:42:07"})),
        ("照片/p2.jpg", json!({"shotAt": "2026-10-02"})),
        ("照片/p3.jpg", json!({"shotAt": "2025:01:01 00:00:00"})),
        ("照片/p4.jpg", json!({})),
    ]
}

pub(super) fn scope(repo_id: &str, folder: &str, facets: &[(&str, &str)]) -> EntryScope {
    let folder = Condition::field("asset.folder", "within", folder);
    let facets = facets
        .iter()
        .map(|(key, value)| Condition::field(key, "is", *value));
    EntryScope {
        repo_id: repo_id.to_string(),
        condition: Condition::all(std::iter::once(folder).chain(facets)),
    }
}

pub(super) fn values(facet: &Facet) -> Vec<(&str, usize)> {
    let values = facet.values.iter();
    values
        .map(|value| (value.value.as_str(), value.count))
        .collect()
}

/// 取值合并大小写、拆开列表；统计某个字段时不算它自己的条件；同名开头的文件夹不混进来。
/// 条件编辑看一个字段：保留字段和元数据键都能看，数值给分布，文件夹连上级一起数。
#[test]
fn a_field_profile_lists_values_and_spreads_numbers() {
    let (state, root, repo_id, _) = library("field-profile", &music());
    let profile = |field: &str, facets: &[(&str, &str)]| {
        state.load_field_profile(FieldProfileRequest {
            scope: scope(&repo_id, "音乐", facets),
            field: field.into(),
            limit: Some(2),
        })
    };
    let artists = profile("artist", &[]).expect("artist");
    assert_eq!(
        (artists.total, artists.distinct, artists.missing),
        (6, 3, 0)
    );
    assert_eq!(artists.values.len(), 2);
    assert_eq!(artists.values[0].count, 3);
    assert_eq!(artists.spread, None);

    let years = profile("year", &[]).expect("year");
    assert_eq!(years.missing, 3);
    let spread = years.spread.expect("years are numbers");
    assert_eq!((spread.min, spread.max), (2021.0, 2024.0));
    assert_eq!(spread.counts, [1, 0, 0, 2]);

    let kinds = profile("asset.extension", &[("artist", "林间")]).expect("extension");
    assert_eq!((kinds.total, kinds.distinct), (2, 2));
    let folders = profile("asset.folder", &[]).expect("folder");
    assert_eq!(folders.values[0].value, "音乐");
    assert_eq!(folders.values[0].count, 6);
    assert!(profile("asset.sizeBytes", &[])
        .expect("size")
        .values
        .is_empty());
    assert!(profile("asset.nothing", &[]).is_err());
    fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn facets_ignore_their_own_filter() {
    let (state, root, repo_id, _) = library("facets", &music());
    let facets = |filters: &[(&str, &str)]| {
        state
            .load_facets(FacetRequest {
                scope: scope(&repo_id, "音乐", filters),
                fields: vec!["artist".into(), "year".into(), "extension".into()],
                limit: None,
            })
            .expect("facets")
    };
    let all = facets(&[]);
    assert_eq!(all.total, 6);
    assert_eq!(
        values(&all.facets[0]),
        [("Guest", 3), ("北纬", 2), ("林间", 2)]
    );
    assert_eq!(values(&all.facets[1]), [("2024", 2), ("2021", 1)]);
    assert_eq!(all.facets[1].missing, 3);
    assert_eq!(values(&all.facets[2]), [("mp3", 5), ("flac", 1)]);

    let picked = facets(&[("artist", "GUEST")]);
    assert_eq!(picked.total, 3);
    assert_eq!(picked.facets[0], all.facets[0], "自己的条件不算，还能改选");
    assert_eq!(values(&picked.facets[1]), [("2021", 1)]);

    // 搜索和智能文件夹认同一种条件，而且是整个取值相等，不是包含。
    let search = |value: &str| {
        let request = SearchRequest {
            repo_id: Some(repo_id.clone()),
            query: EntryQuery::of(scope(&repo_id, "音乐", &[("album", value)]).condition),
            ..SearchRequest::default()
        };
        state.search_assets(request).expect("search").results.len()
    };
    assert_eq!((search("夜航"), search("夜")), (2, 0));
    fs::remove_dir_all(root).expect("cleanup");
}

/// 专辑按专辑名和专辑艺术家分开；没有专辑的单独计数；组里的文件按音轨号排。
#[test]
fn groups_split_same_named_albums_and_list_their_files() {
    let (state, root, repo_id, _) = library("groups", &music());
    let group_by = vec!["album".to_string(), "albumArtist".to_string()];
    let groups = state
        .load_groups(GroupRequest {
            scope: scope(&repo_id, "音乐", &[]),
            group_by: group_by.clone(),
            subtitle: vec!["artist".into(), "year".into()],
            sort: Some(SearchSort {
                field: "year".into(),
                direction: "desc".into(),
            }),
            ..GroupRequest::default()
        })
        .expect("groups");
    assert_eq!(
        (groups.total, groups.missing, groups.total_groups),
        (6, 1, 4)
    );
    let labels = groups
        .groups
        .iter()
        .map(|group| (group.label.as_str(), group.count));
    assert_eq!(
        labels.collect::<Vec<_>>(),
        [("夜航", 2), ("白噪", 1), ("精选", 1), ("精选", 1)]
    );
    let night = &groups.groups[0];
    assert_eq!(night.total_duration_ms, 3000);
    assert_eq!(
        night.fields["artist"],
        GroupFieldValue {
            value: "林间".into(),
            distinct: 1
        }
    );

    let browse = |group_id: Option<String>| {
        state
            .browse_scope(ScopeEntriesRequest {
                scope: scope(&repo_id, "音乐", &[]),
                group: Some(GroupSelection {
                    group_by: group_by.clone(),
                    group_id,
                }),
                sort: vec![SearchSort {
                    field: "metadata.trackNumber".into(),
                    direction: "asc".into(),
                }],
                ..ScopeEntriesRequest::default()
            })
            .expect("entries")
            .entries
            .into_iter()
            .map(|entry| entry.path)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        browse(Some(night.group_id.clone())),
        ["音乐/a2.flac", "音乐/a1.mp3"]
    );
    assert_eq!(browse(None), ["音乐/c.mp3"]);

    let months = state
        .load_groups(GroupRequest {
            scope: scope(&repo_id, "照片", &[]),
            group_by: vec!["shotAt:month".into()],
            sort: Some(SearchSort {
                field: "name".into(),
                direction: "desc".into(),
            }),
            ..GroupRequest::default()
        })
        .expect("months");
    let labels = months
        .groups
        .iter()
        .map(|group| (group.label.as_str(), group.count));
    assert_eq!(labels.collect::<Vec<_>>(), [("2026-10", 2), ("2025-01", 1)]);
    assert_eq!(months.missing, 1);
    fs::remove_dir_all(root).expect("cleanup");
}

/// 进度不产生修订；没看完的按最近打开排；看完、标为完成和从头开始都会移走。
#[test]
fn progress_stays_out_of_history_and_drives_continue() {
    let (state, root, repo_id, ids) = library("progress", &music());
    let revisions = || -> i64 {
        open(&state, &repo_id)
            .query_row("SELECT COUNT(*) FROM revisions", [], |row| row.get(0))
            .expect("revisions")
    };
    let before = revisions();
    let version = |path: &str| {
        let detail = state
            .load_asset_detail(&repo_id, &ids[path])
            .expect("detail");
        (detail.summary.version, detail.progress)
    };
    let (first_version, none) = version("音乐/a1.mp3");
    assert_eq!(none, None);
    let record = |path: &str, percent: f64| {
        state
            .record_progress(ProgressRecordRequest {
                repo_id: repo_id.clone(),
                asset_id: ids[path].clone(),
                percent,
                position_ms: Some(400),
                duration_ms: Some(1000),
                position_label: None,
                finished: false,
            })
            .expect("progress")
    };
    record("音乐/a1.mp3", 40.0);
    record("音乐/a2.flac", 30.0);
    record("音乐/b1.mp3", 10.0);
    assert_eq!(record("音乐/b2.mp3", 96.0).status, "finished");
    let waiting = || {
        let entries = state.list_continue_entries(&repo_id).expect("continue");
        entries
            .into_iter()
            .map(|item| item.entry.path)
            .collect::<Vec<_>>()
    };
    assert_eq!(waiting(), ["音乐/b1.mp3", "音乐/a2.flac", "音乐/a1.mp3"]);
    let mark = |path: &str, action: &str| {
        state.mark_progress(ProgressMarkRequest {
            repo_id: repo_id.clone(),
            asset_ids: vec![ids[path].clone()],
            action: action.into(),
        })
    };
    mark("音乐/b1.mp3", "finished").expect("finish");
    mark("音乐/a2.flac", "restart").expect("restart");
    assert!(mark("音乐/a1.mp3", "nonsense").is_err());
    assert_eq!(waiting(), ["音乐/a1.mp3"]);
    assert_eq!(revisions(), before);
    let (version, progress) = version("音乐/a1.mp3");
    assert_eq!(version, first_version);
    assert_eq!(progress.and_then(|item| item.position_ms), Some(400));

    let done = state
        .browse_scope(ScopeEntriesRequest {
            scope: scope(&repo_id, "", &[("progressStatus", "finished")]),
            ..ScopeEntriesRequest::default()
        })
        .expect("finished files");
    assert_eq!(done.total_entries, 2);
    assert_eq!(
        done.entries[0].metadata["progressPercent"],
        serde_json::json!(100.0)
    );
    fs::remove_dir_all(root).expect("cleanup");
}

/// 把库退回第 4 版：没有新表，版本号是 4。
pub(super) fn downgrade(connection: &Connection) {
    connection
        .execute_batch(
            "DROP TABLE asset_progress; DROP TABLE operation_items; DROP TABLE operations;
             UPDATE schema_version SET version = 4 WHERE component = 'repository';",
        )
        .expect("downgrade");
}

/// 升级前先备份，收听进度搬进新表，元数据原值不动。
#[test]
fn upgrade_backs_up_and_moves_listening_progress() {
    use serde_json::json;
    let (state, root, repo_id, ids) = library(
        "upgrade",
        &[
            (
                "a.wav",
                json!({"listeningStatus": "listening", "listeningProgress": 40, "lastListenedAt": "2026-01-02T00:00:00Z", "trackPositionMs": 400, "trackDurationMs": 1000}),
            ),
            (
                "b.wav",
                json!({"listeningStatus": "listened", "listeningProgress": 100}),
            ),
            (
                "c.wav",
                json!({"listeningStatus": "postponed", "listeningProgress": 0}),
            ),
        ],
    );
    let connection = open(&state, &repo_id);
    let database = PathBuf::from(connection.path().expect("database path"));
    downgrade(&connection);
    drop(connection);

    let progress = |path: &str| {
        let detail = state
            .load_asset_detail(&repo_id, &ids[path])
            .expect("detail");
        let status = detail
            .metadata
            .iter()
            .find(|entry| entry.key == "listeningStatus")
            .map(|entry| entry.value.clone());
        (detail.progress, status)
    };
    let (moved, kept) = progress("a.wav");
    let moved = moved.expect("listening progress should move");
    assert_eq!(
        (
            moved.status.as_str(),
            moved.percent,
            moved.position_ms,
            moved.last_opened_at.as_str()
        ),
        ("inProgress", 40.0, Some(400), "2026-01-02T00:00:00Z")
    );
    assert_eq!(kept, Some(json!("listening")));
    assert_eq!(progress("b.wav").0.expect("finished").status, "finished");
    assert_eq!(progress("c.wav").0, None);

    let backup = database.with_file_name("backups").join("metadata-v4.db");
    let backup = Connection::open(backup).expect("backup should open");
    let assets: i64 = backup
        .query_row("SELECT COUNT(*) FROM assets", [], |row| row.get(0))
        .expect("backup assets");
    assert_eq!(assets, 3);
    drop(backup);
    fs::remove_dir_all(root).expect("cleanup");
}

/// 第 5 版的智能文件夹升级成条件树：列出的东西不变，父子规则对不上的写成不继承，存过一次就不再提示。
#[test]
fn upgrade_converts_smart_folders_without_changing_results() {
    use serde_json::json;
    let (state, root, repo_id, _) = library(
        "upgrade-smart-folders",
        &[
            ("a/x.mp3", json!({})),
            ("a/y.flac", json!({})),
            ("z.mp3", json!({})),
        ],
    );
    let connection = open(&state, &repo_id);
    connection
        .execute_batch(
            "ALTER TABLE smart_folders DROP COLUMN query_json;
             ALTER TABLE smart_folders DROP COLUMN inherits;
             ALTER TABLE smart_folders DROP COLUMN detached_by_upgrade;
             UPDATE schema_version SET version = 5 WHERE component = 'repository';",
        )
        .expect("old layout");
    for (id, parent, filter) in [
        ("top", None, json!({ "formats": ["mp3"] })),
        ("narrow", Some("top"), json!({ "pathPrefix": "a" })),
        ("wide", Some("top"), json!({ "formats": ["flac"] })),
        ("broken", None, json!({ "formats": 3 })),
    ] {
        connection
            .execute(
                "INSERT INTO smart_folders (smart_folder_id, repo_id, parent_id, name, filter_json, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?1, ?4, '', '')",
                params![id, repo_id, parent, filter.to_string()],
            )
            .expect("old folder");
    }
    drop(connection);

    let paths = |id: &str| {
        let found = state.list_smart_folder(&repo_id, id, None).expect("query");
        let paths = found.list.rows.into_iter().map(|entry| entry.path);
        (
            paths.collect::<Vec<_>>(),
            found.smart_folder,
            found.unread.len(),
        )
    };
    let (top, folder, _) = paths("top");
    assert_eq!(top, ["a/x.mp3", "z.mp3"]);
    assert!(!folder.detached_by_upgrade);
    let (narrow, folder, _) = paths("narrow");
    assert_eq!(narrow, ["a/x.mp3"]);
    assert!(folder.inherits);
    // 以前父子的格式合起来是「或」。
    let (wide, folder, _) = paths("wide");
    assert_eq!(wide, ["a/x.mp3", "a/y.flac", "z.mp3"]);
    assert_eq!((folder.inherits, folder.detached_by_upgrade), (false, true));
    let (broken, _, unread) = paths("broken");
    assert_eq!((broken.len(), unread), (0, 1));

    let saved = state
        .update_smart_folder(SmartFolderUpdateRequest {
            repo_id: repo_id.clone(),
            smart_folder_id: "wide".into(),
            parent_id: folder.parent_id,
            name: folder.name,
            query: folder.query,
            inherits: false,
        })
        .expect("save");
    assert!(!saved.smart_folder.expect("saved").detached_by_upgrade);
    fs::remove_dir_all(root).expect("cleanup");
}

/// 升级失败时旧库不删不改：打开报错，标签和评分都还在。
#[test]
fn failed_upgrade_keeps_the_old_database() {
    let (state, root, repo_id, _) = library(
        "upgrade-failure",
        &[("a.mp3", serde_json::json!({"rating": 5}))],
    );
    let connection = open(&state, &repo_id);
    let database = PathBuf::from(connection.path().expect("database path"));
    downgrade(&connection);
    // 用一个同名视图挡住建表。
    connection
        .execute_batch("CREATE VIEW operations AS SELECT 1 AS operation_id; CREATE TABLE asset_progress (wrong INTEGER);")
        .expect("obstacle");
    drop(connection);

    let repo = state.load_repository_record(&repo_id).expect("record");
    let error = state
        .open_repository_connection(
            &repo.summary.repo_id,
            &repo.summary.path,
            &repo.backend_record,
        )
        .expect_err("upgrade should fail");
    assert!(error.contains("schema upgrade failed"), "{error}");
    let connection = Connection::open(&database).expect("old database should stay");
    let (version, rating): (i64, String) = connection
        .query_row(
            "SELECT (SELECT version FROM schema_version WHERE component = 'repository'), value_json FROM metadata WHERE key = 'rating'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("old data");
    assert_eq!((version, rating.as_str()), (4, "5"));
    drop(connection);
    fs::remove_dir_all(root).expect("cleanup");
}

/// 一万个文件时分面、分组和列出一组都要够快，切换分组不能让人等。
#[test]
fn ten_thousand_files_group_quickly() {
    let (state, root, repo_id, _) = library("group-speed", &[("seed.mp3", serde_json::json!({}))]);
    let mut connection = open(&state, &repo_id);
    let tx = connection.transaction().expect("transaction");
    for index in 0..10_000 {
        let asset_id = format!("bulk-{index}");
        tx.execute(
            r#"
            INSERT INTO assets (asset_id, repo_id, path, filename, extension, size_bytes, created_at, modified_at, status, updated_at)
            VALUES (?1, ?2, ?3, ?3, 'mp3', 1, ?4, ?4, 'ready', ?4)
            "#,
            params![asset_id, repo_id, format!("{index}.mp3"), "2026-01-01T00:00:00Z"],
        )
        .expect("asset");
        for (key, value) in [
            ("artist", serde_json::json!(format!("歌手 {}", index % 700))),
            ("album", serde_json::json!(format!("专辑 {}", index % 1500))),
            ("year", serde_json::json!(1990 + index % 35)),
            ("title", serde_json::json!(format!("标题 {index}"))),
            ("codec", serde_json::json!("MP3")),
            ("durationMs", serde_json::json!(200_000 + index)),
        ] {
            put_test_metadata(&tx, &asset_id, key, &value).expect("metadata");
        }
    }
    tx.commit().expect("commit");
    drop(connection);
    let started = std::time::Instant::now();
    let groups = state
        .load_groups(GroupRequest {
            scope: scope(&repo_id, "", &[]),
            group_by: vec!["album".into(), "albumArtist".into()],
            subtitle: vec!["artist".into(), "year".into()],
            limit: Some(60),
            ..GroupRequest::default()
        })
        .expect("groups");
    let grouped = started.elapsed();
    assert_eq!((groups.total_groups, groups.groups.len()), (1500, 60));
    let started = std::time::Instant::now();
    state
        .load_facets(FacetRequest {
            scope: scope(&repo_id, "", &[("artist", "歌手 1")]),
            fields: ["artist", "album", "year", "codec", "extension"]
                .map(String::from)
                .to_vec(),
            limit: Some(8),
        })
        .expect("facets");
    let counted = started.elapsed();
    eprintln!("一万个文件：分组 {grouped:?}，分面 {counted:?}");
    // 调试构建在忙碌的 CI 上也要过，所以留得很宽；真正的数看上面打印的。
    assert!(grouped.as_secs() < 10 && counted.as_secs() < 10);
    fs::remove_dir_all(root).expect("cleanup");
}

/// 按编号分组、组名取标题：标题改过一部分的仍是一组，都没有标题的写编号。
#[test]
fn a_group_can_be_named_by_another_field() {
    let (state, root, repo_id, _) = library(
        "group-title",
        &[
            (
                "a.mp3",
                serde_json::json!({"workId": "RJ1", "workTitle": "雨夜书店"}),
            ),
            (
                "b.mp3",
                serde_json::json!({"workId": "RJ1", "workTitle": "雨夜书店"}),
            ),
            (
                "c.mp3",
                serde_json::json!({"workId": "RJ1", "workTitle": "RJ1 雨夜书店"}),
            ),
            ("d.mp3", serde_json::json!({"workId": "RJ2"})),
        ],
    );
    let found = state
        .load_groups(GroupRequest {
            scope: scope(&repo_id, "", &[]),
            group_by: vec!["workId".into()],
            title: Some("workTitle".into()),
            ..Default::default()
        })
        .expect("分组");
    let mut labels = found
        .groups
        .iter()
        .map(|group| (group.label.as_str(), group.count))
        .collect::<Vec<_>>();
    labels.sort_unstable();
    assert_eq!(labels, [("RJ2", 1), ("雨夜书店", 3)]);
    assert_eq!(found.groups[0].extensions, ["mp3"]);
    let _ = std::fs::remove_dir_all(root);
}

/// 来源给的智能文件夹顺序随意：里层排在前面也存得下，上一级不在或绕成圈的放到最外层，不会多列出东西。
#[test]
fn smart_folders_are_saved_in_any_order() {
    let (state, root, repo_root, _) = create_test_state("smart-any-order");
    let repo_id = create_repository_for_path(&state, &repo_root);
    let connection = open(&state, &repo_id);
    let folder = |id: &str, parent: Option<&str>| SmartFolder {
        smart_folder_id: id.into(),
        repo_id: repo_id.clone(),
        parent_id: parent.map(str::to_string),
        name: id.into(),
        query: EntryQuery::of(Condition::field("tags", "is", vec![id])),
        inherits: true,
        detached_by_upgrade: false,
        sort_order: 0,
        created_at: now_rfc3339(),
        updated_at: now_rfc3339(),
    };
    let batch = vec![
        folder("c", Some("b")),
        folder("lost", Some("nowhere")),
        folder("x", Some("y")),
        folder("y", Some("x")),
        folder("b", Some("a")),
        folder("a", None),
    ];
    save_smart_folders(&connection, batch).expect("save");
    let saved = load_smart_folders(&connection, &repo_id).expect("load");
    let get = |id: &str| {
        let mut saved = saved.iter();
        saved.find(|folder| folder.smart_folder_id == id).expect(id)
    };
    let parent = |id: &str| get(id).parent_id.as_deref();
    assert_eq!(
        (parent("c"), parent("b"), parent("a")),
        (Some("b"), Some("a"), None)
    );
    assert_eq!((parent("x"), parent("y")), (None, Some("x")));
    assert_eq!(parent("lost"), None);
    assert_eq!(unread_conditions(&get("lost").query.condition).len(), 1);
    assert!(unread_conditions(&get("c").query.condition).is_empty());
    drop(connection);
    fs::remove_dir_all(root).expect("cleanup");
}
