//! 资源搜索、智能文件夹筛选、仓库动作与插件分类推断的测试。

use super::*;

#[test]
fn search_assets_filters_current_repository_metadata_and_formats() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("search-filters");
    fs::write(repo_root.join("cover.psd"), b"cover").expect("cover file should be written");
    fs::write(repo_root.join("alt.psd"), b"alternate").expect("alt file should be written");
    fs::write(repo_root.join("icon.png"), b"icon").expect("icon file should be written");
    fs::write(repo_root.join("deleted.psd"), b"deleted").expect("deleted file should be written");
    let repo_id = create_repository_for_path(&state, &repo_root);

    let repo = state
        .load_repository_record(&repo_id)
        .expect("repository record should load");
    let connection = state
        .open_repository_connection(&repo)
        .expect("repository connection should open");
    let now = now_rfc3339();
    let cover_asset_id: String = connection
        .query_row(
            "SELECT asset_id FROM assets WHERE repo_id = ?1 AND path = 'cover.psd'",
            [&library_of(&state, &repo_id)],
            |row| row.get(0),
        )
        .expect("cover asset id should load");
    let alt_asset_id: String = connection
        .query_row(
            "SELECT asset_id FROM assets WHERE repo_id = ?1 AND path = 'alt.psd'",
            [&library_of(&state, &repo_id)],
            |row| row.get(0),
        )
        .expect("alt asset id should load");
    let deleted_asset_id: String = connection
        .query_row(
            "SELECT asset_id FROM assets WHERE repo_id = ?1 AND path = 'deleted.psd'",
            [&library_of(&state, &repo_id)],
            |row| row.get(0),
        )
        .expect("deleted asset id should load");

    for (asset_id, key, value) in [
        (&cover_asset_id, "color", serde_json::json!("红色")),
        (&cover_asset_id, "shape", serde_json::json!("方形")),
        (&cover_asset_id, "rating", serde_json::json!(5)),
        (&alt_asset_id, "color", serde_json::json!("蓝色")),
        (&alt_asset_id, "shape", serde_json::json!("圆形")),
        (&alt_asset_id, "rating", serde_json::json!(2)),
        (&deleted_asset_id, "color", serde_json::json!("红色")),
        (&deleted_asset_id, "shape", serde_json::json!("方形")),
        (&deleted_asset_id, "rating", serde_json::json!(5)),
    ] {
        connection
            .execute(
                r#"
                INSERT OR REPLACE INTO metadata (asset_id, key, value_type, value_json, version, updated_at)
                VALUES (?1, ?2, ?3, ?4, 1, ?5)
                "#,
                params![asset_id, key, infer_value_type(&value), value.to_string(), now],
            )
            .expect("metadata should be written");
    }
    for (asset_id, tag) in [(&cover_asset_id, "封面"), (&alt_asset_id, "草稿")] {
        connection
            .execute(
                r#"
                INSERT OR REPLACE INTO tags (asset_id, tag, normalized_tag)
                VALUES (?1, ?2, ?3)
                "#,
                params![asset_id, tag, tag.to_lowercase()],
            )
            .expect("tag should be written");
    }
    connection
        .execute(
            "UPDATE assets SET status = 'deleted' WHERE repo_id = ?1 AND path = 'deleted.psd'",
            [&library_of(&state, &repo_id)],
        )
        .expect("deleted asset should be marked");
    drop(connection);

    let response = state
        .search_assets(SearchRequest {
            repo_id: Some(repo_id.clone()),
            query: EntryQuery {
                condition: Condition::all([
                    Condition::field("tags", "is", "封面"),
                    Condition::field("color", "contains", "红色"),
                    Condition::field("shape", "contains", "方形"),
                    Condition::field("asset.extension", "is", vec!["psd", "jpg"]),
                    Condition::field("rating", "gte", 4.0),
                ]),
                ..EntryQuery::default()
            },
            ..SearchRequest::default()
        })
        .expect("filtered search should complete");

    assert_eq!(response.results.len(), 1);
    assert_eq!(response.results[0].path, "cover.psd");

    fs::remove_dir_all(root).expect("test temp root should be removed");
}

#[test]
fn search_assets_preserves_virtual_entry_markers() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("search-virtual");
    fs::write(repo_root.join("virtual-track.mp3"), b"track")
        .expect("virtual track file should be written");
    let repo_id = create_repository_for_path(&state, &repo_root);

    let repo = state
        .load_repository_record(&repo_id)
        .expect("repository record should load");
    let connection = state
        .open_repository_connection(&repo)
        .expect("repository connection should open");
    connection
        .execute(
            r#"
            UPDATE assets
            SET is_virtual = 1,
                provider_id = ?2,
                provider_item_id = ?3,
                source_payload_json = ?4,
                local_absolute_path = ?5
            WHERE repo_id = ?1 AND path = 'virtual-track.mp3'
            "#,
            params![
                repo_id,
                "netease-cloud-music",
                "123456",
                serde_json::json!({
                    "provider": "netease-cloud-music",
                    "songId": 123456,
                    "playlistId": 42,
                })
                .to_string(),
                Option::<String>::None,
            ],
        )
        .expect("asset should be marked virtual");
    drop(connection);

    let response = state
        .search_assets(SearchRequest {
            repo_id: Some(repo_id.clone()),
            query: EntryQuery {
                condition: Condition::all([
                    Condition::field("asset.text", "contains", "virtual-track"),
                    Condition::field("asset.extension", "is", "mp3"),
                ]),
                ..EntryQuery::default()
            },
            ..SearchRequest::default()
        })
        .expect("virtual search should complete");

    assert_eq!(response.results.len(), 1);
    assert_eq!(response.results[0].path, "virtual-track.mp3");
    assert!(response.results[0].is_virtual);
    assert_eq!(
        response.results[0].provider_id.as_deref(),
        Some("netease-cloud-music")
    );
    assert_eq!(
        response.results[0].provider_item_id.as_deref(),
        Some("123456")
    );
    assert_eq!(
        response.results[0]
            .source_payload
            .as_ref()
            .and_then(|value| value.get("songId"))
            .and_then(serde_json::Value::as_i64),
        Some(123456)
    );
    assert_eq!(response.results[0].local_absolute_path, None);

    fs::remove_dir_all(root).expect("test temp root should be removed");
}

#[test]
fn repository_actions_list_run_and_reject_unsafe_states() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("repository-actions");
    fs::write(repo_root.join("cover.png"), b"cover").expect("cover file should be written");
    let repo_id = create_repository_for_path(&state, &repo_root);
    let asset_id = asset_id_for_test_path(&state, &repo_id, "cover.png");

    let repo = state
        .load_repository_record(&repo_id)
        .expect("repository record should load");
    let connection = state
        .open_repository_connection(&repo)
        .expect("repository connection should open");
    let now = now_rfc3339();
    connection
        .execute(
            r#"
            INSERT INTO repository_actions (
              action_id, repo_id, source, source_action_id, name, status, enabled,
              raw_json, unsupported_reason, sort_order, created_at, updated_at
            )
            VALUES
              ('action-ready', ?1, 'eagle-importer', 'source-ready', '标记精选', 'ready', 1, '{}', NULL, 0, ?2, ?2),
              ('action-disabled', ?1, 'eagle-importer', 'source-disabled', '停用动作', 'ready', 0, '{}', NULL, 1, ?2, ?2),
              ('action-unsupported', ?1, 'eagle-importer', 'source-unsupported', '未知动作', 'unsupported', 0, '{}', 'unsupported action step: shell', 2, ?2, ?2)
            "#,
            params![library_of(&state, &repo_id), now],
        )
        .expect("actions should be inserted");
    connection
        .execute(
            r#"
            INSERT INTO repository_action_steps (
              step_id, action_id, repo_id, step_kind, label, status,
              config_json, raw_json, unsupported_reason, sort_order
            )
            VALUES
              ('step-ready-1', 'action-ready', ?1, 'metadata.update', '更新评分', 'ready', '{"metadata":{"rating":5,"comment":"Action run"}}', '{"type":"rating"}', NULL, 0),
              ('step-ready-2', 'action-ready', ?1, 'tagGroups.set', '设置标签', 'ready', '{"tags":["精选"]}', '{"type":"tags"}', NULL, 1),
              ('step-disabled-1', 'action-disabled', ?1, 'metadata.update', '更新评分', 'ready', '{"metadata":{"rating":4}}', '{"type":"rating"}', NULL, 0),
              ('step-unsupported-1', 'action-unsupported', ?1, 'unsupported', '外部脚本', 'unsupported', '{}', '{"type":"shell"}', 'unsupported action step: shell', 0)
            "#,
            [&library_of(&state, &repo_id)],
        )
        .expect("action steps should be inserted");
    drop(connection);

    let actions = state
        .list_repository_actions(&repo_id)
        .expect("actions should list");
    assert_eq!(
        actions
            .iter()
            .map(|action| action.name.as_str())
            .collect::<Vec<_>>(),
        vec!["标记精选", "停用动作", "未知动作"]
    );
    assert_eq!(actions[0].steps.len(), 2);

    let disabled_error = state
        .run_repository_action(RepositoryActionRunRequest {
            repo_id: repo_id.clone(),
            action_id: "action-disabled".to_string(),
            target_paths: Some(vec!["cover.png".to_string()]),
            asset_ids: None,
            expected: Vec::new(),
        })
        .expect_err("disabled action should be rejected");
    assert!(disabled_error.contains("disabled"));

    let unsupported_error = state
        .set_repository_action_enabled(RepositoryActionEnabledRequest {
            repo_id: repo_id.clone(),
            action_id: "action-unsupported".to_string(),
            enabled: true,
        })
        .expect_err("unsupported action cannot be enabled");
    assert!(unsupported_error.contains("unsupported"));

    let missing_target_error = state
        .run_repository_action(RepositoryActionRunRequest {
            repo_id: repo_id.clone(),
            action_id: "action-ready".to_string(),
            target_paths: None,
            asset_ids: None,
            expected: Vec::new(),
        })
        .expect_err("targetless action should be rejected");
    assert!(missing_target_error.contains("explicit non-empty targetPaths or assetIds"));

    let response = state
        .run_repository_action(RepositoryActionRunRequest {
            repo_id: repo_id.clone(),
            action_id: "action-ready".to_string(),
            target_paths: Some(vec!["cover.png".to_string()]),
            asset_ids: None,
            expected: Vec::new(),
        })
        .expect("ready action should run");
    assert_eq!(response.run.status, "success");
    assert_eq!(
        response
            .action
            .last_run
            .as_ref()
            .map(|run| run.status.as_str()),
        Some("success")
    );

    let detail = state
        .load_asset_detail(&repo_id, &asset_id)
        .expect("asset detail should load after action");
    let metadata = detail
        .metadata
        .iter()
        .map(|entry| (entry.key.as_str(), entry.value.clone()))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(metadata.get("rating"), Some(&serde_json::json!(5)));
    assert_eq!(
        metadata.get("comment"),
        Some(&serde_json::json!("Action run"))
    );
    assert_eq!(
        metadata.get("tagGroups"),
        Some(&serde_json::json!(["精选"]))
    );
    assert!(detail
        .revisions
        .iter()
        .any(|revision| revision.source == "repository-action:action-ready"));

    fs::remove_dir_all(root).expect("test temp root should be removed");
}

#[test]
fn search_and_smart_folders_apply_exclude_filters_after_include_filters() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("search-excludes");
    fs::create_dir_all(repo_root.join("Archive")).expect("archive directory should be created");
    fs::write(repo_root.join("hero.png"), b"hero").expect("hero file should be written");
    fs::write(repo_root.join("draft.png"), b"draft").expect("draft file should be written");
    fs::write(repo_root.join("Archive/old.png"), b"old").expect("archived file should be written");
    let repo_id = create_repository_for_path(&state, &repo_root);

    let repo = state
        .load_repository_record(&repo_id)
        .expect("repository record should load");
    let connection = state
        .open_repository_connection(&repo)
        .expect("repository connection should open");
    let now = now_rfc3339();
    let ids = ["hero.png", "draft.png", "Archive/old.png"]
        .into_iter()
        .map(|path| {
            let asset_id: String = connection
                .query_row(
                    "SELECT asset_id FROM assets WHERE repo_id = ?1 AND path = ?2",
                    params![library_of(&state, &repo_id), path],
                    |row| row.get(0),
                )
                .expect("asset id should load");
            (path.to_string(), asset_id)
        })
        .collect::<BTreeMap<_, _>>();
    for (path, width, created_at, note) in [
        (
            "hero.png",
            serde_json::json!(1920),
            serde_json::json!("2024-02-02T00:00:00Z"),
            serde_json::json!("final hero"),
        ),
        (
            "draft.png",
            serde_json::json!(480),
            serde_json::json!("2024-02-02T00:00:00Z"),
            serde_json::json!("draft hero"),
        ),
        (
            "Archive/old.png",
            serde_json::json!(1920),
            serde_json::json!("2024-01-10T00:00:00Z"),
            serde_json::json!("old hero"),
        ),
    ] {
        for (key, value) in [
            ("width", width),
            ("fileCreatedAt", created_at),
            ("note", note),
        ] {
            connection
                .execute(
                    r#"
                    INSERT OR REPLACE INTO metadata (asset_id, key, value_type, value_json, version, updated_at)
                    VALUES (?1, ?2, ?3, ?4, 1, ?5)
                    "#,
                    params![
                        ids[path].as_str(),
                        key,
                        infer_value_type(&value),
                        value.to_string(),
                        now
                    ],
                )
                .expect("metadata should be written");
        }
    }
    drop(connection);

    let query = EntryQuery::of(Condition::all([
        Condition::field("asset.text", "contains", "hero"),
        Condition::field("asset.extension", "is", "png"),
        Condition::none([
            Condition::field("asset.text", "contains", "draft"),
            Condition::field("asset.folder", "within", "Archive"),
            Condition::field("width", "lte", 640.0),
            Condition::field(
                "fileCreatedAt",
                "between",
                vec!["2024-01-01T00:00:00Z", "2024-01-31T00:00:00Z"],
            ),
        ]),
    ]));
    let response = state
        .search_assets(SearchRequest {
            repo_id: Some(repo_id.clone()),
            query: query.clone(),
            ..SearchRequest::default()
        })
        .expect("exclude search should complete");
    assert_eq!(
        response
            .results
            .iter()
            .map(|item| item.path.as_str())
            .collect::<Vec<_>>(),
        vec!["hero.png"]
    );

    state
        .create_smart_folder(SmartFolderMutationRequest {
            repo_id: repo_id.clone(),
            smart_folder_id: Some("smart-hero".to_string()),
            parent_id: None,
            name: "Hero".to_string(),
            query,
            inherits: true,
        })
        .expect("smart folder should be created");
    let smart_result = state
        .list_smart_folder(&repo_id, "smart-hero", None)
        .expect("smart folder should query");
    assert_eq!(
        smart_result
            .list
            .rows
            .iter()
            .map(|item| item.path.as_str())
            .collect::<Vec<_>>(),
        vec!["hero.png"]
    );

    fs::remove_dir_all(root).expect("test temp root should be removed");
}

/// `nearbyFiles` 写错的整份清单不收，说得出错在哪；不写、写对的照收，不认得的字段也照收。
#[test]
fn nearby_files_must_be_declared_right() {
    use serde_json::json;
    let parse = |nearby: serde_json::Value| {
        let extra = json!({ "contributes": { "nearbyFiles": nearby } });
        let manifest = test_plugin_manifest_json("user.model", "Model", extra);
        parse_plugin_manifest(&manifest.to_string()).map(|_| ())
    };
    let read = |rule: serde_json::Value| json!({ "references": [rule] });
    for right in [
        json!({ "extensions": ["fbx"], "later": 1 }),
        read(json!({ "extensions": ["gltf"], "jsonPointers": ["/images/*/uri"] })),
        read(json!({ "extensions": [".OBJ"], "lineWords": ["mtllib"] })),
    ] {
        assert_eq!(parse(right), Ok(()));
    }
    for (wrong, reason) in [
        (json!(["fbx"]), "nearbyFiles"),
        (json!({ "extension": ["fbx"] }), "nearbyFiles"),
        (json!({ "extensions": "fbx" }), "nearbyFiles"),
        (json!({ "extensions": ["fbx", 3] }), "nearbyFiles"),
        (json!({ "extensions": ["fbx", " . "] }), "nearbyFiles"),
        (json!({ "references": {} }), "nearbyFiles"),
        (read(json!({ "extensions": ["gltf"] })), "jsonPointers"),
        (read(json!({ "lineWords": ["mtllib"] })), "nearbyFiles"),
        (
            read(json!({ "extensions": ["gltf"], "jsonPointers": ["images"] })),
            "jsonPointers",
        ),
    ] {
        let error = parse(wrong.clone()).expect_err("写错");
        assert!(error.contains("nearbyFiles"), "{error}");
        assert!(error.contains(reason), "{wrong}：{error}");
    }
}

/// 写错类型的整份清单不收；不写就是只看自己。里面不认得的字段照样收，以后加新的旧宿主也读得进来。
#[test]
fn same_folder_must_be_a_boolean() {
    use serde_json::json;
    let parse = |defaults: serde_json::Value| {
        let extra = json!({ "contributes": { "metadataDefaults": defaults } });
        let manifest = test_plugin_manifest_json("user.beside", "Beside", extra);
        parse_plugin_manifest(&manifest.to_string())
            .and_then(|manifest| defaults_need_same_folder(&manifest))
    };
    assert_eq!(parse(json!({ "action": "a" })), Ok(false));
    assert_eq!(parse(json!({ "sameFolder": true })), Ok(true));
    let unknown = json!({ "sameFolder": false, "later": [1], "samefolder": 1 });
    assert_eq!(parse(unknown), Ok(false));
    for wrong in [json!("true"), json!(1), json!(null), json!(["a"])] {
        let error = parse(json!({ "sameFolder": wrong })).expect_err("写错类型");
        assert!(
            error.contains("sameFolder must be true or false"),
            "{error}"
        );
    }
}

#[test]
fn plugin_manifest_infers_category_for_legacy_kind() {
    let manifest = parse_plugin_manifest(
        r#"{
          "pluginId": "user.legacy-webdav",
          "legacyPluginIds": [],
          "name": "Legacy WebDAV",
          "version": "0.1.0",
          "kind": "webdav",
          "description": "Legacy source plugin.",
          "capabilities": ["browse"],
          "enabled": true,
          "sdk": "backend",
          "entry": {},
          "source": "user",
          "runtime": "manifest-only",
          "permissions": [],
          "compat": {
            "sdkVersion": "1",
            "legacyPluginIds": []
          },
          "status": "ready",
          "hooks": [{ "slot": "playlist", "action": "legacy.enqueue" }]
        }"#,
    )
    .expect("legacy manifest should parse");

    assert_eq!(manifest.category, "source");
    assert!(is_repository_backend_plugin(&manifest));
    assert!(manifest.requires.is_empty());
    assert!(manifest.optional.is_empty());
    assert!(manifest.contributes.is_object());
}

#[test]
fn search_assets_any_spans_fields_spans_filter_families_and_metadata_sort_is_typed() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("search-or-sort");
    fs::write(repo_root.join("tag-only.png"), b"tag").expect("tag-only file should be written");
    fs::write(repo_root.join("metadata-only.png"), b"metadata")
        .expect("metadata-only file should be written");
    fs::write(repo_root.join("small.png"), b"small").expect("small file should be written");
    fs::write(repo_root.join("large.png"), b"large").expect("large file should be written");
    let repo_id = create_repository_for_path(&state, &repo_root);

    let repo = state
        .load_repository_record(&repo_id)
        .expect("repository record should load");
    let connection = state
        .open_repository_connection(&repo)
        .expect("repository connection should open");
    let now = now_rfc3339();
    let ids = [
        "tag-only.png",
        "metadata-only.png",
        "small.png",
        "large.png",
    ]
    .into_iter()
    .map(|path| {
        let asset_id: String = connection
            .query_row(
                "SELECT asset_id FROM assets WHERE repo_id = ?1 AND path = ?2",
                params![library_of(&state, &repo_id), path],
                |row| row.get(0),
            )
            .expect("asset id should load");
        (path.to_string(), asset_id)
    })
    .collect::<BTreeMap<_, _>>();

    connection
        .execute(
            "INSERT OR REPLACE INTO tags (asset_id, tag, normalized_tag) VALUES (?1, ?2, ?3)",
            params![ids["tag-only.png"].as_str(), "Poster", "poster"],
        )
        .expect("tag should be written");
    for (path, width, created_at) in [
        (
            "metadata-only.png",
            serde_json::json!(1920),
            serde_json::json!("2024-01-04T00:00:00Z"),
        ),
        (
            "small.png",
            serde_json::json!(800),
            serde_json::json!("2024-01-01T00:00:00Z"),
        ),
        (
            "large.png",
            serde_json::json!(1920),
            serde_json::json!("2024-01-03T00:00:00Z"),
        ),
    ] {
        for (key, value) in [("width", width), ("fileCreatedAt", created_at)] {
            connection
                .execute(
                    r#"
                    INSERT OR REPLACE INTO metadata (asset_id, key, value_type, value_json, version, updated_at)
                    VALUES (?1, ?2, ?3, ?4, 1, ?5)
                    "#,
                    params![
                        ids[path].as_str(),
                        key,
                        infer_value_type(&value),
                        value.to_string(),
                        now
                    ],
                )
                .expect("metadata should be written");
        }
    }
    drop(connection);

    let or_response = state
        .search_assets(SearchRequest {
            repo_id: Some(repo_id.clone()),
            query: EntryQuery {
                condition: Condition::any([
                    Condition::field("tags", "is", "Poster"),
                    Condition::field("width", "is", 1920),
                ]),
                sort: vec![SearchSort {
                    field: "metadata.fileCreatedAt".into(),
                    direction: "asc".into(),
                }],
                ..EntryQuery::default()
            },
            ..SearchRequest::default()
        })
        .expect("or search should complete");

    let or_paths = or_response
        .results
        .iter()
        .map(|item| item.path.as_str())
        .collect::<Vec<_>>();
    assert_eq!(or_paths.len(), 3);
    assert!(or_paths.contains(&"tag-only.png"));
    assert!(or_paths.contains(&"metadata-only.png"));
    assert!(or_paths.contains(&"large.png"));

    let width_sorted = state
        .search_assets(SearchRequest {
            repo_id: Some(repo_id.clone()),
            query: EntryQuery {
                condition: Condition::field("asset.extension", "is", "png"),
                sort: vec![SearchSort {
                    field: "metadata.width".into(),
                    direction: "asc".into(),
                }],
                ..EntryQuery::default()
            },
            ..SearchRequest::default()
        })
        .expect("metadata width sort should complete");

    let sorted_paths = width_sorted
        .results
        .iter()
        .map(|item| item.path.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        sorted_paths,
        vec![
            "small.png",
            "large.png",
            "metadata-only.png",
            "tag-only.png"
        ]
    );

    let date_sorted = state
        .search_assets(SearchRequest {
            repo_id: Some(repo_id.clone()),
            query: EntryQuery {
                condition: Condition::field("width", "is", 1920),
                sort: vec![SearchSort {
                    field: "metadata.fileCreatedAt".into(),
                    direction: "asc".into(),
                }],
                ..EntryQuery::default()
            },
            ..SearchRequest::default()
        })
        .expect("metadata date sort should complete");
    let date_paths = date_sorted
        .results
        .iter()
        .map(|item| item.path.as_str())
        .collect::<Vec<_>>();
    assert_eq!(date_paths, vec!["large.png", "metadata-only.png"]);

    let random_sorted = state
        .search_assets(SearchRequest {
            repo_id: Some(repo_id.clone()),
            query: EntryQuery {
                condition: Condition::field("asset.extension", "is", "png"),
                sort: vec![SearchSort {
                    field: "random".into(),
                    direction: "asc".into(),
                }],
                ..EntryQuery::default()
            },
            ..SearchRequest::default()
        })
        .expect("core random sort should complete");
    let random_paths = random_sorted
        .results
        .iter()
        .map(|item| item.path.as_str())
        .collect::<HashSet<_>>();
    assert_eq!(
        random_paths,
        HashSet::from([
            "large.png",
            "metadata-only.png",
            "small.png",
            "tag-only.png",
        ])
    );

    fs::remove_dir_all(root).expect("test temp root should be removed");
}

/// 文件夹条件按原大小写比、认带尾斜杠的写法，同名开头的文件夹不混进来；搜索和智能文件夹一样。
/// 命中带封面，自定义的优先。
#[test]
fn folder_scope_keeps_case_and_hits_carry_covers() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("search-folder-scope");
    for path in ["Music/Live/a.mp3", "Music/b.mp3", "music2/c.mp3", "d.mp3"] {
        let file = repo_root.join(path);
        fs::create_dir_all(file.parent().expect("parent")).expect("folder");
        fs::write(file, path.as_bytes()).expect("file");
    }
    let repo_id = create_repository_for_path(&state, &repo_root);
    let search = |folder: &str| {
        let mut paths = state
            .search_assets(SearchRequest {
                repo_id: Some(repo_id.clone()),
                query: EntryQuery::of(Condition::all([
                    Condition::field("asset.text", "contains", "mp3"),
                    Condition::field("asset.folder", "within", folder),
                ])),
                ..SearchRequest::default()
            })
            .expect("search")
            .results
            .into_iter()
            .map(|hit| hit.path)
            .collect::<Vec<_>>();
        paths.sort();
        paths
    };
    let music = ["Music/Live/a.mp3", "Music/b.mp3"];
    assert_eq!(search("Music"), music);
    assert_eq!(search("/Music/"), music);
    assert_eq!(search("music2/"), ["music2/c.mp3"]);
    assert_eq!(search("/").len(), 4, "根目录不限制");
    assert!(search("../Music").is_empty(), "仓库外没有文件");

    let matched = state
        .list_entries(
            &repo_id,
            EntryQuery::of(Condition::field("asset.folder", "within", "Music/")),
            None,
        )
        .expect("entries")
        .list
        .total;
    assert_eq!(matched, 2);
    let repo = state.load_repository_record(&repo_id).expect("record");
    let connection = state.open_repository_connection(&repo).expect("connection");

    let covers = state.repository_thumbnail_root(&repo).expect("covers");
    fs::create_dir_all(&covers).expect("covers folder");
    let cover = |name: &str| {
        let path = covers.join(name);
        fs::write(&path, b"cover").expect("cover");
        path.to_string_lossy().to_string()
    };
    let (generated, custom) = (cover("generated.webp"), cover("custom.webp"));
    connection
        .execute(
            "UPDATE assets SET thumbnail_path = ?1 WHERE path LIKE 'Music/%'",
            [&generated],
        )
        .expect("generated");
    upsert_entry_thumbnail_record(
        &connection,
        &library_of(&state, &repo_id),
        "Music/b.mp3",
        "file",
        &custom,
        false,
    )
    .expect("custom");
    let hits = state
        .search_assets(SearchRequest {
            repo_id: Some(repo_id.clone()),
            query: EntryQuery::of(Condition::field("asset.text", "contains", "mp3")),
            ..SearchRequest::default()
        })
        .expect("search")
        .results;
    let cover_of = |path: &str| {
        hits.iter()
            .find(|hit| hit.path == path)
            .expect("hit")
            .thumbnail_path
            .clone()
    };
    assert_eq!(cover_of("Music/Live/a.mp3"), Some(generated));
    assert_eq!(cover_of("Music/b.mp3"), Some(custom));
    assert_eq!(cover_of("d.mp3"), None);
    // Windows 上数据库还开着时删不掉目录。
    drop(connection);
    fs::remove_dir_all(root).expect("cleanup");
}

/// 随机排的搜索带着上一段给的种子往后翻，几段接起来不重不漏；别的排法没有种子。
#[test]
fn random_search_pages_follow_one_seed() {
    let (state, root, repo_root, _) = create_test_state("search-random-pages");
    for library in ["lib-one", "lib-two"] {
        let folder = repo_root.join(library);
        fs::create_dir_all(&folder).unwrap();
        for index in 0..20 {
            fs::write(folder.join(format!("山{index}.txt")), library).unwrap();
        }
        create_repository_for_path(&state, &folder);
    }
    let page = |field: &str, offset, seed| {
        let mut query = EntryQuery::of(Condition::field("asset.name", "contains", "山"));
        query.sort = vec![SearchSort {
            field: field.into(),
            direction: "asc".into(),
        }];
        let request = SearchRequest {
            query,
            offset,
            limit: Some(8),
            seed,
            ..SearchRequest::default()
        };
        state.search_assets(request).unwrap()
    };
    let first = page("random", 0, None);
    let seed = first.seed.expect("随机排有种子");
    let mut seen = HashSet::new();
    let mut found = first.results;
    for offset in [8, 16, 24, 32] {
        let next = page("random", offset, Some(seed));
        assert_eq!(next.seed, Some(seed));
        found.extend(next.results);
    }
    assert_eq!(found.len(), 40);
    assert!(found
        .into_iter()
        .all(|hit| seen.insert((hit.repo_id, hit.path))));
    assert_eq!(page("asset.name", 0, None).seed, None);
    fs::remove_dir_all(root).unwrap();
}

/// 跨资源库搜索按段给，总数照全部算。
#[test]
fn a_search_over_all_libraries_is_paged() {
    let (state, root, repo_root, _) = create_test_state("search-paged");
    for library in ["lib-one", "lib-two"] {
        let folder = repo_root.join(library);
        fs::create_dir_all(&folder).unwrap();
        for index in 0..3 {
            fs::write(folder.join(format!("山{index}.txt")), library).unwrap();
        }
        create_repository_for_path(&state, &folder);
    }
    let page = |offset, limit| {
        let request = SearchRequest {
            query: EntryQuery::of(Condition::field("asset.name", "contains", "山")),
            offset,
            limit,
            ..SearchRequest::default()
        };
        let found = state.search_assets(request).unwrap();
        assert_eq!(found.total, 6);
        let hits = found.results.into_iter();
        hits.map(|hit| (hit.repo_id, hit.path)).collect::<Vec<_>>()
    };
    let expected = page(0, None);
    assert_eq!(expected.len(), 6);
    let paged = [page(0, Some(2)), page(2, Some(2)), page(4, Some(9))].concat();
    assert_eq!(paged, expected);
    assert!(page(6, Some(2)).is_empty());
    fs::remove_dir_all(root).unwrap();
}
