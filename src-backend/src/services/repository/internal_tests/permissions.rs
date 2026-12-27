//! 批量流程遇到没有声明权限的插件：跳过它，不影响同步和其他解析器。

use super::super::candidates::read_candidates;
use super::super::sync_defaults::metadata_defaults_for_files;
use super::*;

/// 测试里没有宿主接调用，所以过了权限检查的调用会以宿主错误失败，正好和被拦下的区分开。
fn install_parser(state: &RepositoryState, permissions: &[&str]) {
    let manifest = test_plugin_manifest_json(
        "user.permission-parser",
        "Permission Parser",
        serde_json::json!({
            "kind": "parser",
            "category": "parser",
            "permissions": permissions,
            "contributes": {
                "metadataDefaults": { "action": "metadata.defaults.batch" },
                "parser": { "action": "metadata.candidates.batch", "extensions": ["mkv"] }
            }
        }),
    );
    let path = runtime_plugins_dir(&state.root).join("user.permission-parser.momoplug");
    write_test_plugin_archive_with_manifest(&path, manifest);
}

fn clip() -> DiscoveredFile {
    serde_json::from_value(serde_json::json!({
        "relativePath": "clip.mkv",
        "filename": "clip.mkv",
        "extension": "mkv",
        "sizeBytes": 4,
        "modifiedAt": "2026-06-14T00:00:00Z"
    }))
    .expect("discovered file should decode")
}

#[test]
fn a_denied_default_provider_does_not_block_sync() {
    let (state, root, _, _) = create_test_state("permission-defaults");
    state.ensure_initialized().unwrap();
    let defaults = || {
        metadata_defaults_for_files(
            &state.root,
            &[clip()],
            &BTreeMap::new(),
            &[],
            &RereadPlan::default(),
            &NeverCancelled,
        )
    };

    install_parser(&state, &["readRepository", "readMetadata"]);
    assert_eq!(defaults(), Ok(BTreeMap::new()), "缺写权限的插件要被跳过");
    install_parser(
        &state,
        &["readRepository", "readMetadata", "writeCandidates"],
    );
    assert_eq!(
        defaults(),
        Ok(BTreeMap::new()),
        "调用失败的插件只是没有默认值"
    );
    let _ = fs::remove_dir_all(root);
}

/// 解析器一调用就失败时，同步照样完成，文件照样入库。
#[test]
fn a_failing_parser_does_not_keep_files_out() {
    let (state, root, repo_root, _) = create_test_state("failing-defaults");
    fs::write(repo_root.join("clip.mkv"), "clip").unwrap();
    let repo_id = create_repository_without_initial_sync(&state, &repo_root);
    install_parser(
        &state,
        &["readRepository", "readMetadata", "writeCandidates"],
    );
    state
        .sync_repository(SyncRequest {
            repo_id: repo_id.clone(),
        })
        .expect("同步不受影响");
    let asset = asset_id_for_path(&repo_id, "clip.mkv");
    state
        .load_asset_detail(&repo_id, &asset)
        .expect("文件已经入库");
    let _ = fs::remove_dir_all(root);
}

/// 取消以后不再调用插件：交回的是取消，不是调用失败。
#[test]
fn defaults_stop_before_the_next_batch_when_cancelled() {
    struct Cancelled;
    impl CancellationCheck for Cancelled {
        fn is_cancelled(&self) -> bool {
            true
        }
    }
    let (state, root, _, _) = create_test_state("cancelled-defaults");
    state.ensure_initialized().unwrap();
    install_parser(
        &state,
        &["readRepository", "readMetadata", "writeCandidates"],
    );
    let stopped = metadata_defaults_for_files(
        &state.root,
        &[clip()],
        &BTreeMap::new(),
        &[],
        &RereadPlan::default(),
        &Cancelled,
    );
    assert_eq!(stopped, Err("repository operation cancelled".to_string()));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_denied_parser_only_fails_its_own_batch() {
    let (state, root, repo_root, _) = create_test_state("permission-parser");
    fs::write(repo_root.join("clip.mkv"), "clip").unwrap();
    let repo_id = create_repository_without_initial_sync(&state, &repo_root);
    state
        .sync_repository(SyncRequest {
            repo_id: repo_id.clone(),
        })
        .unwrap();
    let request = MetadataCandidatesRequest {
        asset_ids: vec![asset_id_for_path(&repo_id, "clip.mkv")],
        repo_id,
    };

    install_parser(&state, &["writeCandidates"]);
    let denied = format!("{:?}", read_candidates(&state, &request).unwrap());
    assert!(
        denied.contains("Permission Parser") && denied.contains("readRepository"),
        "失败里要写明缺哪个权限：{denied}"
    );
    install_parser(&state, &["writeCandidates", "filesystem:read"]);
    let called = format!("{:?}", read_candidates(&state, &request).unwrap());
    assert!(
        called.contains("clip.mkv") || called.contains("asset_id"),
        "调用失败也要按素材报出来：{called}"
    );
    assert!(
        !called.contains("readRepository"),
        "声明了权限就不能再说缺权限：{called}"
    );
    let _ = fs::remove_dir_all(root);
}
