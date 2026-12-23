//! 播放进度和旧收听字段怎么合在一起：用户自己选的状态、迁移边角、从头开始和「继续」列表。

use super::grouping::{downgrade, library, open, scope, values};
use super::*;
use serde_json::json;

fn record(state: &RepositoryState, repo_id: &str, asset_id: &str, percent: f64) {
    state
        .record_progress(ProgressRecordRequest {
            repo_id: repo_id.to_string(),
            asset_id: asset_id.to_string(),
            percent,
            position_ms: Some(600),
            duration_ms: Some(1000),
            position_label: None,
            finished: false,
        })
        .expect("progress");
}

/// 文件列表里看到的元数据。
fn listed(
    state: &RepositoryState,
    repo_id: &str,
    path: &str,
) -> BTreeMap<String, serde_json::Value> {
    state
        .browse_scope(ScopeEntriesRequest {
            scope: scope(repo_id, "", &[]),
            ..ScopeEntriesRequest::default()
        })
        .expect("entries")
        .entries
        .into_iter()
        .find(|entry| entry.path == path)
        .expect("entry")
        .metadata
}

/// 详情里的元数据和进度。
fn detail(
    state: &RepositoryState,
    repo_id: &str,
    asset_id: &str,
) -> (BTreeMap<String, serde_json::Value>, Option<AssetProgress>) {
    let detail = state.load_asset_detail(repo_id, asset_id).expect("detail");
    let metadata = detail.metadata.into_iter();
    (
        metadata.map(|entry| (entry.key, entry.value)).collect(),
        detail.progress,
    )
}

fn continues(state: &RepositoryState, repo_id: &str) -> Vec<String> {
    state
        .list_continue_entries(repo_id)
        .expect("continue")
        .into_iter()
        .map(|item| item.entry.path)
        .collect()
}

fn upgrade(state: &RepositoryState, repo_id: &str) {
    let database = PathBuf::from(open(state, repo_id).path().expect("path"));
    downgrade(&Connection::open(database).expect("database"));
    drop(open(state, repo_id));
}

/// 用户自己选的状态不被进度盖住，升级前选的和升级后改的一样；跟着播放走的状态照旧换成现在的。
#[test]
fn chosen_status_is_not_covered_by_progress() {
    let (state, root, repo_id, ids) = library(
        "chosen-status",
        &[
            (
                "before.wav",
                json!({"listeningStatus": "postponed", "listeningProgress": 40, "trackPositionMs": 400, "trackDurationMs": 1000}),
            ),
            (
                "after.wav",
                json!({"listeningStatus": "listening", "listeningProgress": 30}),
            ),
            ("empty.wav", json!({"listeningStatus": ""})),
            ("reset.wav", json!({"listeningStatus": "unlistened"})),
        ],
    );
    upgrade(&state, &repo_id);
    // 位置搬过来了，但不进「继续」。
    let (metadata, progress) = detail(&state, &repo_id, &ids["before.wav"]);
    assert_eq!(metadata["listeningStatus"], json!("postponed"));
    assert_eq!(progress.and_then(|item| item.position_ms), Some(400));
    assert_eq!(continues(&state, &repo_id), ["after.wav"]);

    upsert_metadata_value(
        &open(&state, &repo_id),
        &ids["after.wav"],
        "listeningStatus",
        &json!("postponed"),
    )
    .expect("status");
    for path in ["after.wav", "empty.wav", "reset.wav"] {
        record(&state, &repo_id, &ids[path], 60.0);
    }
    let statuses = ["before.wav", "after.wav", "empty.wav", "reset.wav"]
        .map(|path| listed(&state, &repo_id, path)["listeningStatus"].clone());
    assert_eq!(
        statuses,
        ["postponed", "postponed", "listening", "listening"]
    );
    assert_eq!(
        listed(&state, &repo_id, "after.wav")["listeningProgress"],
        json!(60.0)
    );
    let mut waiting = continues(&state, &repo_id);
    waiting.sort();
    assert_eq!(waiting, ["empty.wav", "reset.wav"]);
    fs::remove_dir_all(root).expect("cleanup");
}

/// 只有位置的也搬；到 95% 的按已完成搬，不留在「继续」里。
#[test]
fn migration_keeps_positions_and_finishes_nearly_done_files() {
    let (state, root, repo_id, ids) = library(
        "migration-edges",
        &[
            (
                "rounded.wav",
                json!({"listeningStatus": "listening", "listeningProgress": 0, "trackPositionMs": 4000, "trackDurationMs": 1_000_000}),
            ),
            ("no-duration.wav", json!({"trackPositionMs": 4000})),
            (
                "credits.wav",
                json!({"listeningStatus": "listening", "listeningProgress": 95}),
            ),
            (
                "full.wav",
                json!({"listeningStatus": "listening", "listeningProgress": 100}),
            ),
            (
                "position-done.wav",
                json!({"trackPositionMs": 990, "trackDurationMs": 1000}),
            ),
            ("untouched.wav", json!({"trackDurationMs": 1000})),
        ],
    );
    upgrade(&state, &repo_id);
    let progress = |path: &str| {
        detail(&state, &repo_id, &ids[path])
            .1
            .map(|item| (item.status, item.percent, item.position_ms))
    };
    let waiting = |percent, position| Some(("inProgress".to_string(), percent, Some(position)));
    assert_eq!(progress("rounded.wav"), waiting(0.4, 4000));
    assert_eq!(progress("no-duration.wav"), waiting(0.0, 4000));
    for path in ["credits.wav", "full.wav", "position-done.wav"] {
        let (status, percent, _) = progress(path).expect(path);
        assert_eq!((status.as_str(), percent), ("finished", 100.0), "{path}");
    }
    assert_eq!(progress("untouched.wav"), None);
    let mut listed = continues(&state, &repo_id);
    listed.sort();
    assert_eq!(listed, ["no-duration.wav", "rounded.wav"]);
    fs::remove_dir_all(root).expect("cleanup");
}

/// 从头开始：元数据原值留着，但列表、详情、分面、搜索和排序都看不到旧进度；再播放时显示新的。
#[test]
fn restart_hides_old_progress_but_keeps_the_values() {
    let old = json!({"listeningStatus": "listening", "listeningProgress": 40, "lastListenedAt": "2026-01-02T00:00:00Z", "trackPositionMs": 400, "trackDurationMs": 1000});
    let (state, root, repo_id, ids) = library(
        "restart",
        &[
            ("a.wav", old),
            (
                "b.wav",
                json!({"listeningStatus": "postponed", "listeningProgress": 20}),
            ),
            ("c.wav", json!({"listeningProgress": 10})),
        ],
    );
    upgrade(&state, &repo_id);
    state
        .mark_progress(ProgressMarkRequest {
            repo_id: repo_id.clone(),
            asset_ids: vec![ids["a.wav"].clone(), ids["b.wav"].clone()],
            action: "restart".into(),
        })
        .expect("restart");

    let kept: i64 = open(&state, &repo_id)
        .query_row(
            "SELECT COUNT(*) FROM metadata WHERE asset_id = ?1 AND key IN ('listeningStatus', 'listeningProgress', 'lastListenedAt', 'trackPositionMs')",
            [&ids["a.wav"]],
            |row| row.get(0),
        )
        .expect("kept values");
    assert_eq!(kept, 4);
    let hidden = [
        "listeningStatus",
        "listeningProgress",
        "lastListenedAt",
        "trackPositionMs",
        "progressStatus",
        "progressPercent",
        "lastOpenedAt",
    ];
    let (metadata, progress) = detail(&state, &repo_id, &ids["a.wav"]);
    assert_eq!(progress, None);
    for metadata in [metadata, listed(&state, &repo_id, "a.wav")] {
        for key in hidden {
            assert!(!metadata.contains_key(key), "{key}");
        }
        assert_eq!(metadata["trackDurationMs"], json!(1000));
    }
    assert_eq!(continues(&state, &repo_id), ["c.wav"]);
    let (metadata, _) = detail(&state, &repo_id, &ids["b.wav"]);
    assert_eq!(metadata["listeningStatus"], json!("postponed"));
    assert!(!metadata.contains_key("listeningProgress"));

    let facets = state
        .load_facets(FacetRequest {
            scope: scope(&repo_id, "", &[]),
            fields: vec!["listeningStatus".into(), "progressStatus".into()],
            limit: None,
        })
        .expect("facets");
    assert_eq!(
        values(&facets.facets[0]),
        [("listening", 1), ("postponed", 1)]
    );
    assert_eq!(values(&facets.facets[1]), [("inProgress", 1)]);
    for field in ["listeningProgress", "progressPercent"] {
        let sorted = state
            .browse_scope(ScopeEntriesRequest {
                scope: scope(&repo_id, "", &[]),
                sort: vec![SearchSort {
                    field: format!("metadata.{field}"),
                    direction: "desc".into(),
                }],
                ..ScopeEntriesRequest::default()
            })
            .expect("sorted");
        assert_eq!(sorted.entries[0].path, "c.wav", "{field}");
    }

    record(&state, &repo_id, &ids["a.wav"], 60.0);
    let (metadata, progress) = detail(&state, &repo_id, &ids["a.wav"]);
    assert_eq!(progress.map(|item| item.percent), Some(60.0));
    assert_eq!(metadata["listeningProgress"], json!(60.0));
    assert_eq!(metadata["trackPositionMs"], json!(600));
    fs::remove_dir_all(root).expect("cleanup");
}

/// 只读几个字段的分面、精确筛选，和读全部字段的搜索结果一致。
#[test]
fn partial_reads_agree_with_search() {
    let (state, root, repo_id, ids) = library(
        "partial-reads",
        &[
            ("only-progress.wav", json!({"listeningProgress": 5})),
            ("note.wav", json!({"note": "夜里听"})),
            ("both.wav", json!({"note": "旧备注", "comment": "新评论"})),
        ],
    );
    // 建库时会写一条空评论，备注顶上的正是它。
    record(&state, &repo_id, &ids["only-progress.wav"], 60.0);
    for (key, value) in [
        ("listeningStatus", "listening"),
        ("comment", "夜里听"),
        ("comment", "新评论"),
    ] {
        let found = state
            .browse_scope(ScopeEntriesRequest {
                scope: scope(&repo_id, "", &[(key, value)]),
                ..ScopeEntriesRequest::default()
            })
            .expect("scope")
            .total_entries;
        let searched = state
            .search_assets(SearchRequest {
                repo_id: Some(repo_id.clone()),
                facet_filters: Some(vec![FacetFilter {
                    key: key.into(),
                    values: vec![value.into()],
                }]),
                ..SearchRequest::default()
            })
            .expect("search")
            .results
            .len();
        assert_eq!((found, searched), (1, 1), "{key}={value}");
    }
    let facets = state
        .load_facets(FacetRequest {
            scope: scope(&repo_id, "", &[]),
            fields: vec!["comment".into()],
            limit: None,
        })
        .expect("facets");
    assert_eq!(values(&facets.facets[0]), [("夜里听", 1), ("新评论", 1)]);
    fs::remove_dir_all(root).expect("cleanup");
}

/// 「继续」默认最多 200 个，也可以指定，都从最近打开的算起。
#[test]
fn continue_list_is_limited() {
    let (state, root, repo_id, _) = library("continue-limit", &[("seed.mp3", json!({}))]);
    let mut connection = open(&state, &repo_id);
    let tx = connection.transaction().expect("transaction");
    for index in 0..230 {
        tx.execute(
            r#"
            INSERT INTO assets (asset_id, repo_id, path, filename, extension, size_bytes, created_at, modified_at, status, updated_at)
            VALUES (?1, ?2, ?1, ?1, 'mp3', 1, ?3, ?3, 'ready', ?3)
            "#,
            params![format!("{index:03}.mp3"), repo_id, "2026-01-01T00:00:00Z"],
        )
        .expect("asset");
        tx.execute(
            "INSERT INTO asset_progress (asset_id, repo_id, status, percent, last_opened_at) VALUES (?1, ?2, 'inProgress', 40, ?3)",
            params![
                format!("{index:03}.mp3"),
                repo_id,
                format!("2026-01-01T{:02}:{:02}:00Z", index / 60, index % 60)
            ],
        )
        .expect("progress");
    }
    tx.commit().expect("commit");
    drop(connection);
    let limited = |limit| {
        state
            .list_continue_entries_limited(ContinueListRequest {
                repo_id: repo_id.clone(),
                limit,
            })
            .expect("continue")
    };
    assert_eq!(continues(&state, &repo_id).len(), 200);
    assert_eq!((limited(None).len(), limited(Some(0)).len()), (200, 200));
    assert_eq!(limited(Some(500)).len(), 230);
    let paths = limited(Some(2))
        .into_iter()
        .map(|item| item.entry.path)
        .collect::<Vec<_>>();
    assert_eq!(paths, ["229.mp3", "228.mp3"]);
    fs::remove_dir_all(root).expect("cleanup");
}
