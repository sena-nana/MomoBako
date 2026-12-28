//! 批量流程遇到没有声明权限的插件：跳过它，不影响同步和其他解析器。

use super::super::candidates::read_candidates;
use super::super::sync_defaults::metadata_defaults_for_files;
use super::*;
use crate::services::plugin_permissions::{LibraryOwner, LibraryOwners};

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
            &[(&clip(), None)],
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
    let asset = asset_id_for_path(&library_of(&state, &repo_id), "clip.mkv");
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
        &[(&clip(), None)],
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
        asset_ids: vec![asset_id_for_path(&library_of(&state, &repo_id), "clip.mkv")],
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

/// 任务网关问资源库归谁：登记过的、要新建的、文件夹里元数据写着的。
#[test]
fn library_owners_come_from_the_registry_the_request_and_the_folder() {
    let (state, root, repo_root, _) = create_test_state("library-owners");
    let repo_id = create_repository_without_initial_sync(&state, &repo_root);
    let other = || LibraryOwner::Plugin(NETEASE_CLOUD_MUSIC_PLUGIN_ID.to_string());
    let register = |owner: &str| {
        let registry = Connection::open(&state.registry_path).unwrap();
        registry
            .execute(
                "UPDATE repositories SET backend_plugin_id = ?1 WHERE repo_id = ?2",
                params![owner, repo_id],
            )
            .unwrap();
    };
    let open = |repo_id: Option<&str>, folder: &Path| {
        state.of_creating(&RepositoryMutationRequest {
            repo_id: repo_id.map(str::to_string),
            name: "新的".to_string(),
            path: folder.to_string_lossy().to_string(),
            backend_plugin_id: None,
            backend_config: None,
            skip_initial_sync: false,
        })
    };
    let attach = |folder: &Path| {
        state.of_folder(&RepositoryFolderRequest {
            path: folder.to_string_lossy().to_string(),
        })
    };
    let uses = |owners: Result<Vec<LibraryOwner>, String>| owners.unwrap().contains(&other());

    assert_eq!(state.of_library(&repo_id), Ok(LibraryOwner::Local));
    assert!(state.of_library("没有").is_err());
    let empty = root.join("empty");
    fs::create_dir_all(&empty).unwrap();
    assert!(!uses(open(None, &empty)) && !uses(attach(&empty)));

    // 编号已经是别人的：指名要它的新建不登记。
    register(NETEASE_CLOUD_MUSIC_PLUGIN_ID);
    assert_eq!(state.of_library(&repo_id), Ok(other()));
    assert!(open(Some(&repo_id), &empty).is_err());
    assert!(open(Some(&repo_id.to_uppercase()), &empty).is_err());
    assert!(uses(attach(&repo_root)), "路径已经登记");
    assert!(uses(open(Some("another"), &repo_root)), "路径已经登记");
    // 复制出来的是另一个资源库，用不到原来那条登记；请求里写什么编号都不影响。
    let import = |repo_id: Option<&str>, folder: &Path| {
        state.of_importing(&RepositoryMutationRequest {
            repo_id: repo_id.map(str::to_string),
            name: "新的".to_string(),
            path: folder.to_string_lossy().to_string(),
            backend_plugin_id: None,
            backend_config: None,
            skip_initial_sync: false,
        })
    };
    assert!(!uses(import(Some(&repo_id), &empty)));
    let copy = root.join("copy");
    fs::create_dir_all(repository_meta_dir(&copy)).unwrap();
    let file = |root: &Path| repository_meta_dir(root).join(REPO_METADATA_FILE_NAME);
    fs::copy(file(&repo_root), file(&copy)).unwrap();
    assert!(!uses(import(Some(&repo_id), &copy)));
    // 来源的地址不当成本机文件夹去找，先认来源；测试里的来源插件没有运行时，和执行时报一样的错。
    let address = RepositoryFolderRequest {
        path: "netease-cloud-music://account/1".to_string(),
    };
    let refused = state.of_folder(&address).unwrap_err();
    assert!(refused.contains("backend plugin id"), "{refused}");
    let executed = state.attach_repository_folder(address).map(|_| ());
    assert_eq!(executed.unwrap_err(), refused);
    register(LOCAL_FILESYSTEM_PLUGIN_ID);
    assert!(!uses(attach(&repo_root)));

    // 文件夹里的元数据写着别的来源，导入和挂载时会照它的来。
    let metadata = repository_meta_dir(&repo_root).join(REPO_METADATA_FILE_NAME);
    let written = fs::read_to_string(&metadata).unwrap();
    assert!(written.contains(LOCAL_FILESYSTEM_PLUGIN_ID));
    let changed = written.replace(LOCAL_FILESYSTEM_PLUGIN_ID, NETEASE_CLOUD_MUSIC_PLUGIN_ID);
    fs::write(&metadata, changed).unwrap();
    assert!(uses(open(None, &repo_root)) && uses(attach(&repo_root)));
    fs::write(&metadata, "坏了").unwrap();
    assert!(attach(&repo_root).is_err(), "读不懂的不能当成没有");
    let _ = fs::remove_dir_all(root);
}
