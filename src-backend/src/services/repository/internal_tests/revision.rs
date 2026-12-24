//! 批量编辑、修订恢复和多归属组共用历史的测试。

use super::*;

pub(super) fn edit(
    state: &RepositoryState,
    repo_id: &str,
    asset_id: &str,
    key: &str,
    value: serde_json::Value,
) {
    let version = state
        .load_asset_detail(repo_id, asset_id)
        .expect("asset detail should load")
        .summary
        .version;
    let saved = state
        .update_asset_metadata(MetadataUpdateRequest {
            repo_id: repo_id.to_string(),
            asset_id: asset_id.to_string(),
            expected_version: version,
            metadata: BTreeMap::from([(key.to_string(), value)]),
            source: Some("test".to_string()),
        })
        .expect("metadata update should succeed");
    assert_eq!(saved.outcome, "success");
}

fn rating(state: &RepositoryState, repo_id: &str, path: &str) -> Option<i64> {
    metadata_for_asset_path(state, repo_id, path)
        .get("rating")
        .and_then(serde_json::Value::as_i64)
}

fn action(repo_id: &str, asset_id: &str) -> RevisionActionRequest {
    RevisionActionRequest {
        repo_id: repo_id.to_string(),
        asset_id: asset_id.to_string(),
    }
}

fn changed(response: &MetadataBatchResponse) -> Vec<String> {
    let ids = response.updated.iter().map(|item| item.asset_id.clone());
    ids.collect()
}

/// 手动合成一组：不限类型和目录，优先于类型插件的分组；能改名、拆开、只拿出一个，也能整批撤销。
#[test]
fn a_manual_group_joins_any_files_and_comes_apart_again() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("manual-group");
    fs::create_dir_all(repo_root.join("图")).expect("folder");
    for name in ["a.mp3", "b.png", "图/c.png", "d.txt"] {
        fs::write(repo_root.join(name), name).expect("test file should be written");
    }
    let repo_id = create_repository_for_path(&state, &repo_root);
    let id = |name: &str| asset_id_for_test_path(&state, &repo_id, name);
    let change = |asset_ids: Vec<String>, group: ManualGroupChange| {
        state.update_metadata_batch(MetadataBatchRequest {
            repo_id: repo_id.clone(),
            asset_ids,
            rating: None,
            adopt_candidates: false,
            add_tags: Vec::new(),
            remove_tags: Vec::new(),
            patches: Vec::new(),
            group: Some(group),
            source: None,
        })
    };
    let titled = |id: Option<&str>, title: &str| ManualGroupChange {
        id: id.map(str::to_string),
        title: Some(title.to_string()),
    };
    let members = |name: &str| {
        let found = state
            .list_group_members(&repo_id, &id(name))
            .expect("members should load");
        found.map(|found| {
            let paths = found.members.iter().map(|member| member.path.clone());
            (found.group.title.clone(), paths.collect::<Vec<_>>())
        })
    };
    let three = vec![id("a.mp3"), id("b.png"), id("图/c.png")];
    assert!(change(vec![id("d.txt")], titled(None, "单个")).is_err());
    assert!(change(three.clone(), titled(None, "  ")).is_err());

    let made = change(three.clone(), titled(None, " 夏日 ")).expect("group");
    assert_eq!(made.updated.len(), 3);
    let expected = ["a.mp3", "b.png", "图/c.png"].map(String::from).to_vec();
    assert_eq!(members("b.png"), Some(("夏日".into(), expected.clone())));
    let entries = state
        .load_file_browser(FileBrowserRequest {
            repo_id: repo_id.clone(),
            directory_path: None,
            include_tree: Some(false),
            special_location: None,
            offset: None,
            limit: None,
            sort: None,
        })
        .expect("browser should load")
        .entries;
    let group = |path: &str| {
        let entry = entries.iter().find(|entry| entry.path == path);
        entry.and_then(|entry| entry.asset_group.clone())
    };
    assert_eq!(
        group("a.mp3").map(|group| group.count),
        Some(2),
        "只数这个目录里的"
    );
    assert_eq!(group("d.txt"), None);

    let key = metadata_for_asset_path(&state, &repo_id, "a.mp3")["manualGroup"]["id"].clone();
    let key = key.as_str().expect("id");
    change(Vec::new(), titled(Some(key), "盛夏")).expect("rename");
    assert_eq!(
        members("a.mp3"),
        Some(("盛夏".into(), expected)),
        "别的目录里的也改"
    );
    change(vec![id("a.mp3")], ManualGroupChange::default()).expect("leave");
    assert_eq!(members("a.mp3"), None);
    assert_eq!(members("b.png").map(|(_, paths)| paths.len()), Some(2));

    let apart = ManualGroupChange {
        id: Some(key.to_string()),
        title: None,
    };
    let gone = change(Vec::new(), apart.clone()).expect("dissolve");
    assert_eq!((gone.updated.len(), members("b.png")), (2, None));
    assert!(change(Vec::new(), apart).is_err(), "已经没有这一组");
    state
        .undo_metadata_batch(MetadataBatchUndoRequest {
            repo_id: repo_id.clone(),
            changes: gone.updated,
        })
        .expect("undo");
    assert_eq!(
        members("图/c.png").map(|(title, _)| title),
        Some("盛夏".into())
    );

    // 拿走以后只剩一个的，跟着一起离开；撤销时一起回来。
    let left = change(vec![id("b.png")], ManualGroupChange::default()).expect("leave");
    assert_eq!(left.updated.len(), 2);
    assert!(metadata_for_asset_path(&state, &repo_id, "图/c.png")["manualGroup"].is_null());
    state
        .undo_metadata_batch(MetadataBatchUndoRequest {
            repo_id: repo_id.clone(),
            changes: left.updated,
        })
        .expect("undo");
    // 被合进别的组时也一样。
    let moved = change(vec![id("b.png"), id("d.txt")], titled(None, "新组")).expect("move");
    assert_eq!(moved.updated.len(), 3);
    assert_eq!(members("d.txt").map(|(_, paths)| paths.len()), Some(2));
    assert!(metadata_for_asset_path(&state, &repo_id, "图/c.png")["manualGroup"].is_null());
    fs::remove_dir_all(root).expect("test root should be removed");
}

/// 逐个素材写字段：各写各的，只收候选能写的字段，有一个不能写就整批不动，能整批撤销。
#[test]
fn metadata_batch_writes_fields_per_asset() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("metadata-patches");
    for name in ["a.txt", "b.txt"] {
        fs::write(repo_root.join(name), name).expect("test file should be written");
    }
    let repo_id = create_repository_for_path(&state, &repo_root);
    let ids = ["a.txt", "b.txt"].map(|name| asset_id_for_test_path(&state, &repo_id, name));
    for id in &ids {
        edit(&state, &repo_id, id, "album", serde_json::json!("旧专辑"));
    }
    let request = |fields: [serde_json::Value; 2]| MetadataBatchRequest {
        repo_id: repo_id.clone(),
        asset_ids: Vec::new(),
        rating: None,
        adopt_candidates: false,
        add_tags: Vec::new(),
        remove_tags: Vec::new(),
        group: None,
        patches: ids
            .iter()
            .zip(fields)
            .map(|(asset_id, fields)| MetadataAssetPatch {
                asset_id: asset_id.clone(),
                metadata: serde_json::from_value(fields).expect("fields should be a map"),
            })
            .collect(),
        source: None,
    };
    let candidates = serde_json::json!([{ "source": "s", "fields": { "album": "新专辑" } }]);
    edit(
        &state,
        &repo_id,
        &ids[0],
        "providerCandidates",
        candidates.clone(),
    );
    // 第一个文件存着的候选。
    let stored = || {
        let detail = state
            .load_asset_detail(&repo_id, &ids[0])
            .expect("detail should load");
        let field = detail
            .metadata
            .into_iter()
            .find(|field| field.key == "providerCandidates");
        field.map(|field| field.value)
    };
    let album = || {
        ids.clone().map(|id| {
            let detail = state
                .load_asset_detail(&repo_id, &id)
                .expect("detail should load");
            let mut fields = detail.metadata.into_iter();
            fields
                .find(|field| field.key == "album")
                .expect("album should be kept")
                .value
        })
    };
    for refused in [
        serde_json::json!({ "rating": 5 }),
        serde_json::json!({ "comment": "注释" }),
        serde_json::json!({ "album": "" }),
        serde_json::json!({ "providerCandidates": "不是列表" }),
    ] {
        let mixed = request([serde_json::json!({ "album": "新专辑" }), refused]);
        assert!(state.update_metadata_batch(mixed).is_err());
        assert_eq!(album(), ["旧专辑", "旧专辑"], "整批不动");
    }

    let fields = [
        serde_json::json!({ "album": "新专辑", "year": 2020, "providerCandidates": [] }),
        serde_json::json!({ "album": "新专辑" }),
    ];
    let written = state
        .update_metadata_batch(request(fields.clone()))
        .expect("patches should run");
    assert_eq!(changed(&written), ids);
    assert_eq!(album(), ["新专辑", "新专辑"]);
    assert_eq!(stored(), Some(serde_json::json!([])), "用完的候选一起拿掉");
    let again = state
        .update_metadata_batch(request(fields))
        .expect("same patches should run");
    assert_eq!(again.unchanged_asset_ids, ids, "没有变化不写修订");
    state
        .undo_metadata_batch(MetadataBatchUndoRequest {
            repo_id: repo_id.clone(),
            changes: written.updated,
        })
        .expect("batch should undo");
    assert_eq!(album(), ["旧专辑", "旧专辑"]);
    assert_eq!(stored(), Some(candidates), "撤销时候选也回来");
    let _ = fs::remove_dir_all(root);
}

/// 批量编辑合并标签而不是盖掉，没变的不写修订，找不到的单独报出来，每个素材能单独撤销。
#[test]
fn metadata_batch_merges_tags_and_reports_each_asset() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("metadata-batch");
    for name in ["a.txt", "b.txt"] {
        fs::write(repo_root.join(name), name).expect("test file should be written");
    }
    let repo_id = create_repository_for_path(&state, &repo_root);
    let a = asset_id_for_test_path(&state, &repo_id, "a.txt");
    let b = asset_id_for_test_path(&state, &repo_id, "b.txt");
    edit(
        &state,
        &repo_id,
        &a,
        "tagGroups",
        serde_json::json!(["参考", "旧"]),
    );
    edit(
        &state,
        &repo_id,
        &b,
        "tagGroups",
        serde_json::json!(["新", "参考"]),
    );

    let request = |rating| MetadataBatchRequest {
        repo_id: repo_id.clone(),
        asset_ids: vec![a.clone(), b.clone(), a.clone(), "missing".to_string()],
        rating,
        adopt_candidates: false,
        add_tags: vec![" 新 ".to_string(), String::new()],
        remove_tags: vec!["旧".to_string()],
        patches: Vec::new(),
        group: None,
        source: None,
    };
    let first = state
        .update_metadata_batch(request(None))
        .expect("batch should run");
    assert_eq!(changed(&first), vec![a.clone()]);
    assert_eq!(first.unchanged_asset_ids, vec![b.clone()]);
    assert_eq!(first.failures.len(), 1);
    assert_eq!(first.failures[0].asset_id, "missing");
    let tags = state
        .load_asset_detail(&repo_id, &a)
        .expect("detail should load")
        .summary
        .tags;
    assert_eq!(tags.len(), 2);
    assert!(tags.contains(&"参考".to_string()) && tags.contains(&"新".to_string()));

    let second = state
        .update_metadata_batch(request(Some(4)))
        .expect("rating batch should run");
    assert_eq!(changed(&second), vec![a.clone(), b.clone()]);
    state
        .undo_last_revision(action(&repo_id, &a))
        .expect("one asset should undo on its own");
    assert_eq!(rating(&state, &repo_id, "a.txt"), Some(0));
    assert_eq!(rating(&state, &repo_id, "b.txt"), Some(4));

    assert!(state.update_metadata_batch(request(Some(9))).is_err());

    // 整批撤销只退还停在那次修订上的素材。
    let third = state
        .update_metadata_batch(request(Some(5)))
        .expect("another rating batch should run");
    edit(
        &state,
        &repo_id,
        &a,
        "comment",
        serde_json::json!("后来改的"),
    );
    let undone = state
        .undo_metadata_batch(MetadataBatchUndoRequest {
            repo_id: repo_id.clone(),
            changes: third.updated,
        })
        .expect("batch undo should run");
    assert_eq!(changed(&undone), vec![b.clone()]);
    assert_eq!(undone.failures[0].asset_id, a);
    assert_eq!(rating(&state, &repo_id, "a.txt"), Some(5));
    assert_eq!(rating(&state, &repo_id, "b.txt"), Some(4));
    drop(state);
    fs::remove_dir_all(root).expect("test root should be removed");
}

/// 恢复到某一次修订是一次新的修改，能撤销；别的素材的修订不收。
#[test]
fn restoring_a_revision_is_an_undoable_edit() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("revision-restore");
    for name in ["a.txt", "b.txt"] {
        fs::write(repo_root.join(name), name).expect("test file should be written");
    }
    let repo_id = create_repository_for_path(&state, &repo_root);
    let a = asset_id_for_test_path(&state, &repo_id, "a.txt");
    let b = asset_id_for_test_path(&state, &repo_id, "b.txt");
    for value in [1, 2, 3] {
        edit(&state, &repo_id, &a, "rating", serde_json::json!(value));
    }
    let revisions = state
        .load_asset_detail(&repo_id, &a)
        .expect("detail should load")
        .revisions;
    let first = revisions
        .iter()
        .find(|revision| revision.after["rating"] == serde_json::json!(1))
        .expect("the first edit should be listed")
        .revision_id
        .clone();

    let restore = |asset_id: &str| {
        state.restore_revision(RevisionRestoreRequest {
            repo_id: repo_id.clone(),
            asset_id: asset_id.to_string(),
            revision_id: first.clone(),
        })
    };
    assert!(restore(&b).is_err());
    let restored = restore(&a).expect("restore should succeed");
    assert_eq!(rating(&state, &repo_id, "a.txt"), Some(1));
    assert_eq!(restored.asset.revisions[0].operation, "metadata.restored");
    assert!(restored.asset.can_undo && !restored.asset.can_redo);
    state
        .undo_last_revision(action(&repo_id, &a))
        .expect("restore should undo");
    assert_eq!(rating(&state, &repo_id, "a.txt"), Some(3));

    drop(state);
    fs::remove_dir_all(root).expect("test root should be removed");
}

/// 把一个素材放进同一个别名组。
fn join_alias(state: &RepositoryState, repo_id: &str, asset_id: &str, path: &str) {
    let repo = state
        .load_repository_record(repo_id)
        .expect("repository record should load");
    let connection = state
        .open_repository_connection(
            &repo.summary.repo_id,
            &repo.summary.path,
            &repo.backend_record,
        )
        .expect("repository connection should open");
    connection
        .execute(
            "INSERT OR IGNORE INTO asset_alias_groups (alias_group_id, repo_id, source, created_at, updated_at) VALUES ('group', ?1, 'test', ?2, ?2)",
            params![repo_id, now_rfc3339()],
        )
        .expect("alias group should be inserted");
    connection
        .execute(
            "INSERT INTO asset_alias_members (alias_group_id, repo_id, asset_id, path, role, created_at) VALUES ('group', ?1, ?2, ?3, 'alias', ?4)",
            params![repo_id, asset_id, path, now_rfc3339()],
        )
        .expect("alias member should be inserted");
}

/// 别名算同一个文件：换组时不会被当成旧组里剩下的那个清掉，只剩别名的组也散掉，撤得回来。
#[test]
fn aliases_count_as_one_file_in_a_manual_group() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("manual-group-alias");
    for name in ["a1.txt", "a2.txt", "b.txt", "c.txt"] {
        fs::write(repo_root.join(name), name).expect("test file should be written");
    }
    let repo_id = create_repository_for_path(&state, &repo_root);
    let id = |name: &str| asset_id_for_test_path(&state, &repo_id, name);
    for name in ["a1.txt", "a2.txt"] {
        join_alias(&state, &repo_id, &id(name), name);
    }
    let change = |names: &[&str], title: Option<&str>| {
        state.update_metadata_batch(MetadataBatchRequest {
            repo_id: repo_id.clone(),
            asset_ids: names.iter().map(|name| id(name)).collect(),
            rating: None,
            adopt_candidates: false,
            add_tags: Vec::new(),
            remove_tags: Vec::new(),
            patches: Vec::new(),
            group: Some(ManualGroupChange {
                id: None,
                title: title.map(str::to_string),
            }),
            source: None,
        })
    };
    let title = |name: &str| {
        let metadata = metadata_for_asset_path(&state, &repo_id, name);
        let title = metadata
            .get("manualGroup")
            .and_then(|group| group.get("title"));
        title.and_then(|title| title.as_str().map(str::to_string))
    };
    let titles = || ["a1.txt", "a2.txt", "b.txt", "c.txt"].map(title);
    let named = |text: &str| Some(text.to_string());
    let undo = |changes| {
        let request = MetadataBatchUndoRequest {
            repo_id: repo_id.clone(),
            changes,
        };
        let undone = state.undo_metadata_batch(request).expect("undo");
        assert!(undone.failures.is_empty());
    };
    assert!(change(&["a1.txt", "a2.txt"], Some("同一个")).is_err());

    change(&["a1.txt", "b.txt"], Some("旧")).expect("group");
    let old = [named("旧"), named("旧"), named("旧"), None];
    assert_eq!(titles(), old);
    let moved = change(&["a1.txt", "c.txt"], Some("新")).expect("move");
    assert_eq!(titles(), [named("新"), named("新"), None, named("新")]);
    undo(moved.updated);
    assert_eq!(titles(), old);

    for name in ["a1.txt", "b.txt"] {
        let left = change(&[name], None).expect("leave");
        assert_eq!(titles(), [None, None, None, None], "拿出 {name}");
        undo(left.updated);
        assert_eq!(titles(), old);
    }
    drop(state);
    fs::remove_dir_all(root).expect("test root should be removed");
}

/// 多归属组共用一条历史：在一个成员上撤销以后，换到另一个成员接着撤销、重做，步子对得上；
/// 晚于修改才进组的成员没有对应的修订，不能从它这里撤销。
#[test]
fn alias_members_share_one_history() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("revision-alias");
    for name in ["a.txt", "b.txt", "late.txt"] {
        fs::write(repo_root.join(name), name).expect("test file should be written");
    }
    let repo_id = create_repository_for_path(&state, &repo_root);
    let a = asset_id_for_test_path(&state, &repo_id, "a.txt");
    let b = asset_id_for_test_path(&state, &repo_id, "b.txt");
    let late = asset_id_for_test_path(&state, &repo_id, "late.txt");
    let join = |asset_id: &str, path: &str| join_alias(&state, &repo_id, asset_id, path);
    join(&a, "a.txt");
    join(&b, "b.txt");
    for value in [1, 2, 3] {
        edit(&state, &repo_id, &a, "rating", serde_json::json!(value));
    }
    let both = |expected| {
        assert_eq!(rating(&state, &repo_id, "a.txt"), Some(expected));
        assert_eq!(rating(&state, &repo_id, "b.txt"), Some(expected));
    };
    state
        .undo_last_revision(action(&repo_id, &a))
        .expect("undo on the first member");
    both(2);
    state
        .undo_last_revision(action(&repo_id, &b))
        .expect("undo on the second member");
    both(1);
    state
        .redo_last_revision(action(&repo_id, &a))
        .expect("redo on the first member");
    both(2);
    let redone = state
        .redo_last_revision(action(&repo_id, &b))
        .expect("redo on the second member");
    both(3);
    assert!(!redone.asset.can_redo);

    join(&late, "late.txt");
    state
        .undo_last_revision(action(&repo_id, &a))
        .expect("undo after another member joined");
    both(2);
    assert_eq!(rating(&state, &repo_id, "late.txt"), Some(2));
    let detail = state
        .load_asset_detail(&repo_id, &late)
        .expect("late member should load");
    assert!(!detail.can_undo && !detail.can_redo);

    drop(state);
    fs::remove_dir_all(root).expect("test root should be removed");
}

/// 解析器的候选先存着等确认：同一来源的换掉旧的，采纳时只填空着的字段，文件名种成的标题算空着，
/// 用户写过的和评分不动；采纳完的候选从列表里拿掉，整批能撤销。
#[test]
fn parsed_candidates_wait_for_adoption_and_only_fill_vacant_fields() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("candidates");
    fs::write(repo_root.join("a.mp3"), "a").expect("test file should be written");
    let repo_id = create_repository_for_path(&state, &repo_root);
    let asset = asset_id_for_test_path(&state, &repo_id, "a.mp3");
    edit(
        &state,
        &repo_id,
        &asset,
        "artist",
        serde_json::json!("用户写的"),
    );
    let store = |fields: serde_json::Value| {
        state
            .store_metadata_candidates(
                MetadataCandidatesRequest {
                    repo_id: repo_id.clone(),
                    asset_ids: vec![asset.clone()],
                },
                ParsedCandidates::of(vec![(
                    asset.clone(),
                    vec![serde_json::json!({ "source": "tags", "fields": fields })],
                )]),
            )
            .expect("candidates should be stored")
    };
    assert_eq!(store(serde_json::json!({ "album": "旧" })).updated.len(), 1);
    let fields = serde_json::json!({
        "title": "曲名", "artist": "标签里的", "album": "专辑", "year": "", "rating": 5
    });
    assert_eq!(store(fields.clone()).updated.len(), 1);
    assert_eq!(store(fields).unchanged_asset_ids, vec![asset.clone()]);
    let metadata = || metadata_for_asset_path(&state, &repo_id, "a.mp3");
    assert_eq!(
        metadata()["providerCandidates"]
            .as_array()
            .expect("candidates")
            .len(),
        1,
        "同一来源只留最新的"
    );
    assert_ne!(metadata()["title"], "曲名", "没采纳以前不写字段");

    let adopted = state
        .update_metadata_batch(MetadataBatchRequest {
            repo_id: repo_id.clone(),
            asset_ids: vec![asset.clone()],
            rating: None,
            adopt_candidates: true,
            add_tags: Vec::new(),
            remove_tags: Vec::new(),
            patches: Vec::new(),
            group: None,
            source: None,
        })
        .expect("adoption should run");
    let after = metadata();
    assert_eq!(after["title"], "曲名");
    assert_eq!(after["album"], "专辑");
    assert_eq!(after["artist"], "用户写的");
    assert_ne!(after.get("rating"), Some(&serde_json::json!(5)));
    assert_eq!(
        after["providerCandidates"]
            .as_array()
            .expect("candidates")
            .len(),
        1,
        "艺术家还不一样，留着给用户看"
    );
    state
        .undo_metadata_batch(MetadataBatchUndoRequest {
            repo_id: repo_id.clone(),
            changes: adopted.updated,
        })
        .expect("adoption should be undoable");
    assert!(!metadata().contains_key("album"));
    let _ = fs::remove_dir_all(root);
}

/// 没有声明读取资源库的解析器不调用，它的文件报告原因；同步时补默认字段的也一样，同步照常完成。
#[test]
fn a_parser_without_permission_never_sees_a_path() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("blocked-parser");
    write_test_plugin_archive_with_manifest(
        &state.root.join("plugins/blocked-parser.momoplug"),
        test_plugin_manifest_json(
            "user.blocked-parser",
            "Blocked Parser",
            serde_json::json!({
                "category": "parser",
                "contributes": {
                    "parser": { "action": "missing.action", "extensions": ["bad"] },
                    "metadataDefaults": { "action": "missing.action" }
                }
            }),
        ),
    );
    fs::write(repo_root.join("a.bad"), "a").expect("test file should be written");
    // 调用不存在的方法会让同步失败，所以能建好就说明没有调用。
    let repo_id = create_repository_for_path(&state, &repo_root);
    let asset_id = asset_id_for_test_path(&state, &repo_id, "a.bad");
    let request = || MetadataCandidatesRequest {
        repo_id: repo_id.clone(),
        asset_ids: vec![asset_id.clone()],
    };
    let parsed = state
        .read_metadata_candidates(&request())
        .expect("reading should answer");
    let response = state
        .store_metadata_candidates(request(), parsed)
        .expect("storing should answer");
    let reason = &response.failures[0].error;
    assert!(
        reason.contains("Blocked Parser") && reason.contains("readRepository"),
        "{reason}"
    );
    let manifest = state
        .list_plugins()
        .expect("plugins")
        .into_iter()
        .find(|manifest| manifest.plugin_id == "user.blocked-parser")
        .expect("plugin");
    assert!(manifest.degraded);
    assert_eq!(manifest.degradation_reason.as_ref(), Some(reason));
    let _ = fs::remove_dir_all(root);
}

/// 一个解析器调不通，只有归它管的文件算失败；整次读取照样有结果，其他文件不受影响。
#[test]
fn a_broken_parser_only_fails_its_own_files() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("broken-parser");
    write_test_plugin_archive_with_manifest(
        &state.root.join("plugins/broken-parser.momoplug"),
        test_plugin_manifest_json(
            "user.broken-parser",
            "Broken Parser",
            serde_json::json!({
                "category": "parser",
                "permissions": ["readRepository"],
                "contributes": { "parser": { "action": "missing.action", "extensions": ["bad"] } }
            }),
        ),
    );
    for name in ["a.bad", "b.other"] {
        fs::write(repo_root.join(name), name).expect("test file should be written");
    }
    let repo_id = create_repository_for_path(&state, &repo_root);
    let asset_ids = ["a.bad", "b.other"].map(|name| asset_id_for_test_path(&state, &repo_id, name));
    let parsed = state
        .read_metadata_candidates(&MetadataCandidatesRequest {
            repo_id: repo_id.clone(),
            asset_ids: asset_ids.to_vec(),
        })
        .expect("reading should answer");
    let response = state
        .store_metadata_candidates(
            MetadataCandidatesRequest {
                repo_id,
                asset_ids: asset_ids.to_vec(),
            },
            parsed,
        )
        .expect("candidates should be stored");
    let failed = response.failures.iter().map(|failure| &failure.asset_id);
    assert_eq!(failed.collect::<Vec<_>>(), [&asset_ids[0]]);
    assert_eq!(response.unchanged_asset_ids, [asset_ids[1].clone()]);

    drop(state);
    fs::remove_dir_all(root).expect("test root should be removed");
}
