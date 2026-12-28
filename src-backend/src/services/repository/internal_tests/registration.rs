//! 登记资源库时编号怎么起、怎么认：中文文件夹、没插上的盘、以前撞了编号的库、丢了元数据文件的文件夹。

use super::*;

/// 按文件夹添加，名字从文件夹来，和界面上一样。
fn attach(state: &RepositoryState, folder: &Path) -> Result<String, String> {
    fs::create_dir_all(folder).unwrap();
    state
        .attach_repository_folder(RepositoryFolderRequest {
            path: folder.to_string_lossy().to_string(),
        })
        .map(|response| response.repository.repo_id)
}

fn remove(
    state: &RepositoryState,
    repo_id: &str,
    mode: RepositoryDeleteMode,
) -> Result<(), String> {
    // 只移除登记不用写明是哪一个。
    let library = match mode {
        RepositoryDeleteMode::RecordOnly => None,
        _ => test_support::library_stamp(state, repo_id),
    };
    state.delete_repository(RepositoryDeleteRequest {
        repo_id: repo_id.to_string(),
        mode,
        library,
    })
}

fn place(state: &RepositoryState, repo_id: &str) -> PathBuf {
    PathBuf::from(state.load_repository_record(repo_id).unwrap().summary.path)
}

/// 像以前的版本建的：写好 `.momo`，编号是 `repo_id`，没有登记。
fn old_library(state: &RepositoryState, folder: &Path, repo_id: &str) {
    fs::create_dir_all(folder).unwrap();
    let backend = RepositoryBackendRecord {
        plugin_id: LOCAL_FILESYSTEM_PLUGIN_ID.to_string(),
        config: serde_json::json!({}),
    };
    let seed = RepositorySeed {
        repo_id,
        library_id: &LibraryId::written(repo_id),
        name: "旧的",
        root_path: "",
        status: "ready",
    };
    initialize_repository_directory(&state.root, folder, &seed, &backend).unwrap();
}

fn metadata_path(folder: &Path) -> PathBuf {
    repository_meta_dir(folder).join(REPO_METADATA_FILE_NAME)
}

/// 文件夹里写着的编号。
fn written_id(folder: &Path) -> String {
    let written = read_repository_metadata(&repository_meta_dir(folder)).unwrap();
    written.unwrap().repo_id.as_str().to_string()
}

/// 两个中文文件夹各有各的编号；第一个现在看不到时加第二个，也不动第一个的登记。
#[test]
fn folders_with_other_scripts_do_not_share_an_id() {
    let (state, root, _, _) = create_test_state("registration-scripts");
    install_local_filesystem_test_plugin(&state);
    let (music, pictures) = (root.join("音乐"), root.join("图片"));
    let first = attach(&state, &music).unwrap();
    let away = root.join("拔掉的盘");
    fs::rename(&music, &away).unwrap();
    let second = attach(&state, &pictures).unwrap();
    assert_ne!(first, second);
    assert_eq!(place(&state, &first), music);
    fs::rename(&away, &music).unwrap();
    assert_eq!(attach(&state, &music), Ok(first));
    assert_eq!(state.list_repositories().unwrap().len(), 2);
    fs::remove_dir_all(root).unwrap();
}

/// 起出来的编号被占了就换一个，占着的那个现在看不看得到都一样。写明编号的新建不换，报错。
#[test]
fn a_taken_id_is_never_reused_for_a_new_library() {
    let (state, root, _, _) = create_test_state("registration-taken");
    install_local_filesystem_test_plugin(&state);
    let (one, other) = (root.join("a b"), root.join("a-b"));
    let first = attach(&state, &one).unwrap();
    fs::rename(&one, root.join("gone")).unwrap();
    let second = attach(&state, &other).unwrap();
    assert_ne!(first, second);
    assert_eq!(place(&state, &first), one);
    let asked = RepositoryMutationRequest {
        repo_id: Some(first.clone()),
        name: "c".to_string(),
        path: root.join("c").to_string_lossy().to_string(),
        backend_plugin_id: None,
        backend_config: None,
        skip_initial_sync: true,
    };
    assert!(state.create_repository(asked).is_err());
    assert_eq!(place(&state, &first), one);
    fs::remove_dir_all(root).unwrap();
}

/// 编号撞上的两个库：第一个看得到、看不到时第二个都当另一个加入，不顶掉它；真搬了家的照样认得出。
#[test]
fn an_old_library_with_the_same_id_never_replaces_a_missing_one() {
    let (state, root, _, _) = create_test_state("registration-same-old-id");
    install_local_filesystem_test_plugin(&state);
    let (music, pictures) = (root.join("音乐"), root.join("图片"));
    old_library(&state, &music, "d");
    std::thread::sleep(std::time::Duration::from_millis(5));
    old_library(&state, &pictures, "d");
    assert_eq!(attach(&state, &music), Ok("d".to_string()));
    let joins_beside = |expected: &Path| {
        let other = attach(&state, &pictures).unwrap();
        assert_ne!(other, "d");
        assert_eq!(place(&state, "d"), expected);
        assert_eq!(place(&state, &other), pictures);
        assert_eq!(written_id(&pictures), "d");
        remove(&state, &other, RepositoryDeleteMode::RecordOnly).unwrap();
    };
    joins_beside(&music);
    let away = root.join("搬走的");
    fs::rename(&music, &away).unwrap();
    joins_beside(&music);
    // 登记时没记过创建时间的，看元数据写着的位置。
    let registry = Connection::open(&state.registry_path).unwrap();
    registry
        .execute("UPDATE repositories SET library_created_at = NULL", [])
        .unwrap();
    drop(registry);
    joins_beside(&music);
    assert_eq!(attach(&state, &away), Ok("d".to_string()));
    assert_eq!(place(&state, "d"), away);

    // 记过创建时间的，文件夹在别的电脑上打开过、写着别的位置也认得出。
    let again = root.join("又搬走的");
    fs::rename(&away, &again).unwrap();
    let written = fs::read_to_string(metadata_path(&again)).unwrap();
    let mut metadata: serde_json::Value = serde_json::from_str(&written).unwrap();
    metadata["rootPath"] = serde_json::json!("/别的电脑/音乐");
    fs::write(metadata_path(&again), metadata.to_string()).unwrap();
    assert_eq!(attach(&state, &again), Ok("d".to_string()));
    assert_eq!(place(&state, "d"), again);

    // 第二个的元数据文件丢了，照数据库里的编号补上，也当另一个加入。
    fs::remove_file(metadata_path(&pictures)).unwrap();
    joins_beside(&again);
    fs::remove_dir_all(root).unwrap();
}

/// 以前的不合规编号，移除登记以后能重新加回来，编号照旧；连文件夹名都不是的本机另起一个，文件夹里写着的不变。
#[test]
fn an_old_unsafe_id_can_be_added_back() {
    let (state, root, _, _) = create_test_state("registration-old-id");
    install_local_filesystem_test_plugin(&state);
    for (index, id) in ["音乐", "a:b", "-x", "con", "../x"].into_iter().enumerate() {
        let folder = root.join(format!("old{index}"));
        old_library(&state, &folder, id);
        for _ in 0..2 {
            let repo_id = attach(&state, &folder).unwrap();
            assert_eq!(repo_id == id, id != "../x", "{repo_id}");
            assert_eq!(written_id(&folder), id);
            remove(&state, &repo_id, RepositoryDeleteMode::RecordOnly).unwrap();
        }
    }
    fs::remove_dir_all(root).unwrap();
}

/// 有 `.momo` 没有元数据文件的，照数据库里的编号导入，补上文件，素材编号不变。
#[test]
fn importing_restores_a_missing_metadata_file() {
    let (state, root, _, _) = create_test_state("registration-no-metadata");
    install_local_filesystem_test_plugin(&state);
    let folder = root.join("音乐");
    old_library(&state, &folder, "d");
    fs::remove_file(metadata_path(&folder)).unwrap();
    assert_eq!(attach(&state, &folder), Ok("d".to_string()));
    let written = fs::read_to_string(metadata_path(&folder)).unwrap();
    assert!(written.contains("\"repoId\": \"d\""), "{written}");
    // 名字也照数据库里的，不用文件夹名。
    assert!(written.contains("\"name\": \"旧的\""), "{written}");
    let name = state.load_repository_record("d").unwrap().summary.name;
    assert_eq!(name, "旧的");

    // 数据库也没有的重新起一个，同样写上。
    let bare = root.join("bare");
    fs::create_dir_all(repository_meta_dir(&bare)).unwrap();
    let request = RepositoryMutationRequest {
        repo_id: None,
        name: "bare".to_string(),
        path: bare.to_string_lossy().to_string(),
        backend_plugin_id: None,
        backend_config: None,
        skip_initial_sync: false,
    };
    let imported = state.import_repository(request).unwrap().repository.repo_id;
    let written = fs::read_to_string(metadata_path(&bare)).unwrap();
    assert!(written.contains(&imported), "{written}");
    fs::remove_dir_all(root).unwrap();
}

/// 登记的位置上换成了别的资源库，只删 `.momo` 也不删，读过登记以后也一样。
#[test]
fn deleting_metadata_keeps_another_library() {
    let (state, root, _, _) = create_test_state("registration-delete-metadata");
    install_local_filesystem_test_plugin(&state);
    let folder = root.join("one");
    let repo_id = attach(&state, &folder).unwrap();
    let confirmed = test_support::library_stamp(&state, &repo_id);
    assert!(confirmed.is_some());
    let delete = || {
        state.delete_repository(RepositoryDeleteRequest {
            repo_id: repo_id.clone(),
            mode: RepositoryDeleteMode::DeleteMetadata,
            library: confirmed.clone(),
        })
    };
    let (ours, other) = (root.join("ours"), root.join("other"));
    old_library(&state, &other, "other");
    let meta = repository_meta_dir(&folder);
    fs::rename(&meta, &ours).unwrap();
    fs::rename(repository_meta_dir(&other), &meta).unwrap();
    for _ in 0..2 {
        let error = delete().unwrap_err();
        assert!(error.contains("认不出"), "{error}");
        assert!(metadata_path(&folder).is_file());
        // 读过一次登记，位置上现在是换上来的那个，请求里的还是原来那个。
        let listed = state.list_repositories().unwrap();
        assert_eq!(listed.len(), 1);
        assert_ne!(listed[0].repo_id, repo_id);
    }

    // 旧名字的那个写着别的资源库时也不删。
    let legacy = legacy_repository_meta_dir(&folder);
    fs::rename(&meta, &legacy).unwrap();
    fs::rename(&ours, &meta).unwrap();
    assert!(state.load_repository_record(&repo_id).is_ok(), "回来了");
    assert!(delete().is_err());
    fs::remove_dir_all(&legacy).unwrap();
    delete().unwrap();
    assert!(!meta.exists() && folder.is_dir());
    fs::remove_dir_all(root).unwrap();
}

/// 网易云的缓存文件夹丢了元数据文件，再打开还是网易云资源库，名字和配置不变。
#[test]
fn a_registered_library_keeps_its_source_when_the_metadata_file_is_lost() {
    let (state, root, _, _) = create_test_state("registration-lost-source");
    install_local_filesystem_test_plugin(&state);
    let cache = root.join("网易云缓存");
    fs::create_dir_all(&cache).unwrap();
    let config = serde_json::json!({ "accountId": "1", "localCachePath": cache });
    let repo_id = create_netease_repository_without_initial_sync(&state, &cache, config.clone());
    fs::remove_file(metadata_path(&cache)).unwrap();
    assert_eq!(attach(&state, &cache), Ok(repo_id.clone()));
    let record = state.load_repository_record(&repo_id).unwrap();
    assert_eq!(record.summary.name, "Netease Test Repo");
    assert_eq!(
        record.backend_record.plugin_id,
        NETEASE_CLOUD_MUSIC_PLUGIN_ID
    );
    assert_eq!(record.backend_record.config, config);
    let written = read_repository_metadata(&repository_meta_dir(&cache)).unwrap();
    let written = written.expect("补写了");
    assert_eq!(written.name.as_deref(), Some("Netease Test Repo"));
    assert_eq!(
        written.backend_plugin_id.as_deref(),
        Some(NETEASE_CLOUD_MUSIC_PLUGIN_ID)
    );
    fs::remove_dir_all(root).unwrap();
}

/// 记录放在服务目录里的来源资源库（Eagle 这样的）：中文路径的只删除记录再加回来，标签和评分还在；别的位置不接。
///
/// 测试里只有本机文件系统插件有适配器，让它不提供本机根目录，就和这类来源走一样的路。
#[test]
fn a_source_library_finds_its_old_records_again() {
    let (state, root, _, _) = create_test_state("source-state");
    install_local_filesystem_test_plugin(&state);
    write_test_plugin_archive_with_manifest(
        &runtime_plugins_dir(&state.root).join("local-filesystem.momoplug"),
        test_plugin_manifest_json(
            LOCAL_FILESYSTEM_PLUGIN_ID,
            "Managed",
            serde_json::json!({
                "kind": "filesystem",
                "category": "source",
                "type": { "layer": "source", "kind": "filesystem" },
                "capabilities": ["browse", "read", "write", "sync"],
                "permissions": ["filesystem:read", "filesystem:write"],
                "runtime": "manifest-only"
            }),
        ),
    );
    let open = |repo_id: Option<String>, folder: &Path| {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("a.txt"), "a").unwrap();
        let request = RepositoryMutationRequest {
            repo_id,
            name: "素材".to_string(),
            path: folder.to_string_lossy().to_string(),
            backend_plugin_id: Some(LOCAL_FILESYSTEM_PLUGIN_ID.to_string()),
            backend_config: None,
            skip_initial_sync: false,
        };
        state.create_repository(request).unwrap().repository.repo_id
    };
    let (first, second) = (root.join("素材.library"), root.join("图片.library"));
    let old_id = slugify_repo_id("素材", &first.to_string_lossy());
    assert_eq!(old_id, slugify_repo_id("素材", &second.to_string_lossy()));
    // 以前的版本就用编号当文件夹名，多长都是。
    let kept = repository_state_storage_root(&state.root).join(&old_id);
    fs::create_dir_all(&kept).unwrap();
    assert_eq!(open(Some(old_id.clone()), &first), old_id);
    assert!(!repository_meta_dir(&first).exists(), "记录在服务目录里");
    assert!(metadata_path(&kept).is_file());
    let connection = || {
        let repo = state.load_repository_record(&old_id).unwrap();
        state.open_repository_connection(&repo).unwrap()
    };
    let asset = asset_id_for_test_path(&state, &old_id, "a.txt");
    for (key, value) in [
        ("tags", serde_json::json!(["喜欢"])),
        ("rating", serde_json::json!(5)),
    ] {
        put_test_metadata(&connection(), &asset, key, &value).unwrap();
    }

    remove(&state, &old_id, RepositoryDeleteMode::RecordOnly).unwrap();
    let other = open(None, &second);
    assert_ne!(other, old_id, "别的位置的记录不接");
    assert_eq!(open(None, &first), old_id);
    let metadata = metadata_for_asset_path(&state, &old_id, "a.txt");
    assert_eq!(metadata["tags"], serde_json::json!(["喜欢"]));
    assert_eq!(metadata["rating"], serde_json::json!(5));
    fs::remove_dir_all(root).unwrap();
}
