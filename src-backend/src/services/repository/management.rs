//! Repository management workflows such as create, import, relocate, export, and sync.

use super::*;

fn log_repository_management(level: &str, action: &str, message: &str, context: serde_json::Value) {
    crate::app_log!(level, "repository.management", action, message, context);
}

pub(super) fn create_repository(
    state: &RepositoryState,
    request: RepositoryMutationRequest,
) -> Result<RepositoryMutationResponse, String> {
    state.ensure_initialized()?;
    log_repository_management(
        "info",
        "createStart",
        "开始创建资源库。",
        serde_json::json!({
            "name": request.name.as_str(),
            "path": request.path.as_str(),
            "backendPluginId": request.backend_plugin_id.as_deref(),
            "skipInitialSync": request.skip_initial_sync,
        }),
    );

    let backend = parse_backend_request(&state.root, &request)?;
    if let Some(repository) = state.find_existing_repository_for_backend(&backend)? {
        log_repository_management(
            "info",
            "createAlreadyRegistered",
            "资源库已存在，复用现有记录。",
            serde_json::json!({
                "repoId": repository.repo_id.as_str(),
                "path": repository.path.as_str(),
                "backendPluginId": repository.backend.plugin_id.as_str(),
            }),
        );
        return Ok(RepositoryMutationResponse { repository });
    }
    let repo_id = request
        .repo_id
        .unwrap_or_else(|| slugify_repo_id(&request.name, &request.path));
    let repo_root =
        normalize_repository_root_for_backend(&state.root, &request.path, &backend, false)?;
    let seed = RepositorySeed {
        repo_id: &repo_id,
        name: &request.name,
        root_path: "",
        status: "ready",
    };
    initialize_repository_directory(&state.root, &repo_root, &seed, &backend)?;

    let registry = open_registry_connection(&state.registry_path)?;
    upsert_registry_entry(&registry, &repo_root, &seed, &backend)?;
    gather::libraries_changed(state);
    if !request.skip_initial_sync {
        sync_repository(
            state,
            SyncRequest {
                repo_id: repo_id.clone(),
            },
        )?;
    }

    let repository = state.load_repository_record(&repo_id)?.summary;
    log_repository_management(
        "info",
        "createSuccess",
        "资源库创建完成。",
        serde_json::json!({
            "repoId": repository.repo_id.as_str(),
            "path": repository.path.as_str(),
            "backendPluginId": repository.backend.plugin_id.as_str(),
            "assetCount": repository.asset_count,
        }),
    );
    Ok(RepositoryMutationResponse { repository })
}

pub(super) fn import_repository(
    state: &RepositoryState,
    request: RepositoryMutationRequest,
) -> Result<RepositoryMutationResponse, String> {
    state.ensure_initialized()?;
    log_repository_management(
        "info",
        "importStart",
        "开始导入资源库。",
        serde_json::json!({
            "name": request.name.as_str(),
            "path": request.path.as_str(),
            "backendPluginId": request.backend_plugin_id.as_deref(),
        }),
    );

    let requested_backend = parse_backend_request(&state.root, &request)?;
    if let Some(repository) = state.find_existing_repository_for_backend(&requested_backend)? {
        log_repository_management(
            "info",
            "importAlreadyRegistered",
            "资源库已存在，复用现有记录。",
            serde_json::json!({
                "repoId": repository.repo_id.as_str(),
                "path": repository.path.as_str(),
                "backendPluginId": repository.backend.plugin_id.as_str(),
            }),
        );
        return Ok(RepositoryMutationResponse { repository });
    }
    let repo_root = normalize_repository_root_for_backend(
        &state.root,
        &request.path,
        &requested_backend,
        true,
    )?;
    migrate_legacy_meta_dir_if_needed(&repo_root, &requested_backend.plugin_id)?;
    // 更新版本升级过的库不登记，也不改它的元数据文件。
    let existing_database = repository_meta_dir(&repo_root).join(REPO_DB_FILE_NAME);
    if existing_database.is_file() {
        refuse_newer_database_file(&existing_database)?;
    }
    let metadata_path = repository_meta_dir(&repo_root).join(REPO_METADATA_FILE_NAME);
    let imported_metadata = if metadata_path.exists() {
        let raw = fs::read_to_string(&metadata_path).map_err(io_error)?;
        let metadata =
            serde_json::from_str::<RepositoryMetadataFileImport>(&raw).map_err(json_error)?;
        rewrite_repository_metadata_if_needed(
            &state.root,
            &metadata_path,
            &metadata,
            &repo_root,
            None,
        )?;
        Some(metadata)
    } else {
        None
    };
    let repo_id = imported_metadata
        .as_ref()
        .map(|metadata| metadata.repo_id.clone())
        .unwrap_or_else(|| slugify_repo_id(&request.name, &request.path));
    let repo_name = imported_metadata
        .as_ref()
        .and_then(|metadata| metadata.name.as_ref())
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .unwrap_or(request.name.as_str())
        .to_string();
    let backend = imported_metadata
        .as_ref()
        .and_then(|metadata| import_backend_record(&state.root, metadata, &repo_root))
        .unwrap_or(requested_backend);

    let seed = RepositorySeed {
        repo_id: &repo_id,
        name: &repo_name,
        root_path: "",
        status: "ready",
    };

    if !repository_meta_dir(&repo_root).exists() && !legacy_repository_meta_dir(&repo_root).exists()
    {
        initialize_repository_directory(&state.root, &repo_root, &seed, &backend)?;
    }

    let registry = open_registry_connection(&state.registry_path)?;
    upsert_registry_entry(&registry, &repo_root, &seed, &backend)?;
    gather::libraries_changed(state);
    sync_repository(
        state,
        SyncRequest {
            repo_id: repo_id.clone(),
        },
    )?;

    let repository = state.load_repository_record(&repo_id)?.summary;
    log_repository_management(
        "info",
        "importSuccess",
        "资源库导入完成。",
        serde_json::json!({
            "repoId": repository.repo_id.as_str(),
            "path": repository.path.as_str(),
            "backendPluginId": repository.backend.plugin_id.as_str(),
            "assetCount": repository.asset_count,
        }),
    );
    Ok(RepositoryMutationResponse { repository })
}

pub(super) fn attach_repository_folder(
    state: &RepositoryState,
    request: RepositoryFolderRequest,
) -> Result<RepositoryMutationResponse, String> {
    state.ensure_initialized()?;
    log_repository_management(
        "info",
        "attachStart",
        "开始挂载资源库目录。",
        serde_json::json!({ "path": request.path.as_str() }),
    );

    let path = request.path.trim();
    if path.is_empty() {
        return Err("repository path cannot be empty".to_string());
    }

    let backend = parse_backend_request(
        &state.root,
        &RepositoryMutationRequest {
            repo_id: None,
            name: String::new(),
            path: path.to_string(),
            backend_plugin_id: None,
            backend_config: None,
            skip_initial_sync: false,
        },
    )?;
    let repo_root = normalize_repository_root_for_backend(&state.root, path, &backend, true)?;
    ensure_backend_path_is_attachable(&state.root, &backend, &repo_root)?;
    let name = infer_repository_name(&repo_root);
    let metadata_path = if repository_meta_dir(&repo_root).exists() {
        repository_meta_dir(&repo_root).join(REPO_METADATA_FILE_NAME)
    } else {
        legacy_repository_meta_dir(&repo_root).join(REPO_METADATA_FILE_NAME)
    };
    let mutation = RepositoryMutationRequest {
        repo_id: None,
        name,
        path: path.to_string(),
        backend_plugin_id: Some(backend.plugin_id.clone()),
        backend_config: Some(backend.config.clone()),
        skip_initial_sync: false,
    };

    if metadata_path.exists() {
        import_repository(state, mutation)
    } else {
        create_repository(state, mutation)
    }
}

pub(super) fn delete_repository(
    state: &RepositoryState,
    request: RepositoryDeleteRequest,
) -> Result<(), String> {
    state.ensure_initialized()?;
    log_repository_management(
        "info",
        "deleteStart",
        "开始删除资源库。",
        serde_json::json!({
            "repoId": request.repo_id.as_str(),
            "mode": format!("{:?}", request.mode),
        }),
    );
    let repo = state.load_repository_record(&request.repo_id)?;
    delete_repository_files(state, &repo, request.mode)?;
    let registry = open_registry_connection(&state.registry_path)?;
    registry
        .execute(
            "DELETE FROM repositories WHERE repo_id = ?1",
            [&request.repo_id],
        )
        .map_err(db_error)?;
    gather::forget_library(state, &request.repo_id)?;
    log_repository_management(
        "info",
        "deleteSuccess",
        "资源库删除完成。",
        serde_json::json!({
            "repoId": repo.summary.repo_id.as_str(),
            "path": repo.summary.path.as_str(),
        }),
    );
    Ok(())
}

fn delete_repository_files(
    state: &RepositoryState,
    repo: &RepositoryRecord,
    mode: RepositoryDeleteMode,
) -> Result<(), String> {
    match mode {
        RepositoryDeleteMode::RecordOnly => Ok(()),
        RepositoryDeleteMode::DeleteMetadata => delete_repository_metadata(state, repo),
        RepositoryDeleteMode::DeleteFolder => delete_repository_folder(state, repo),
    }
}

fn delete_repository_metadata(
    state: &RepositoryState,
    repo: &RepositoryRecord,
) -> Result<(), String> {
    let repo_root = PathBuf::from(&repo.summary.path);
    // 做完以前不让后台再打开库，不然会删到一半失败。
    let _root_paused = search_index::pause(&repo_root)?;
    let managed_repo_dir = repository_state_storage_dir(&state.root, &repo.summary.repo_id);
    let _managed_paused = search_index::pause(&managed_repo_dir)?;
    if backend_uses_repository_root_metadata(
        &state.root,
        &repo_root,
        &repo.backend_record.plugin_id,
    ) {
        if !repo_root.is_dir() {
            return Err("repository metadata directory is unavailable because the repository folder is missing".to_string());
        }
        remove_directory_if_exists(&repository_meta_dir(&repo_root))?;
        remove_directory_if_exists(&legacy_repository_meta_dir(&repo_root))?;
        return Ok(());
    }

    let managed_metadata_dir = managed_repo_dir.join(REPO_META_DIR);
    remove_directory_if_exists(&managed_metadata_dir)?;
    remove_empty_directory_chain(
        &managed_repo_dir,
        &repository_state_storage_root(&state.root),
    )?;
    Ok(())
}

fn delete_repository_folder(
    state: &RepositoryState,
    repo: &RepositoryRecord,
) -> Result<(), String> {
    let repo_root = PathBuf::from(&repo.summary.path);
    if !repo_root.is_dir() {
        return Err("repository folder is not available for deletion".to_string());
    }
    let storage_dir = repository_state_storage_dir(&state.root, &repo.summary.repo_id);
    // 做完以前不让后台再打开库，不然会删到一半失败。
    let _root_paused = search_index::pause(&repo_root)?;
    let _storage_paused = search_index::pause(&storage_dir)?;
    fs::remove_dir_all(&repo_root).map_err(io_error)?;
    remove_directory_if_exists(&storage_dir)?;
    Ok(())
}

fn remove_directory_if_exists(path: &Path) -> Result<(), String> {
    if path.exists() {
        fs::remove_dir_all(path).map_err(io_error)?;
    }
    Ok(())
}

fn remove_empty_directory_chain(path: &Path, stop_at: &Path) -> Result<(), String> {
    let mut current = path.to_path_buf();
    while current != stop_at && current.starts_with(stop_at) {
        if current.exists() {
            let is_empty = fs::read_dir(&current).map_err(io_error)?.next().is_none();
            if !is_empty {
                break;
            }
            fs::remove_dir(&current).map_err(io_error)?;
        }
        let Some(parent) = current.parent() else {
            break;
        };
        current = parent.to_path_buf();
    }
    Ok(())
}

pub(super) fn relocate_repository(
    state: &RepositoryState,
    request: RepositoryRelocateRequest,
) -> Result<RepositoryMutationResponse, String> {
    state.ensure_initialized()?;
    log_repository_management(
        "info",
        "relocateStart",
        "开始迁移资源库路径。",
        serde_json::json!({
            "repoId": request.repo_id.as_str(),
            "path": request.path.as_str(),
        }),
    );

    let repo = state.load_repository_record(&request.repo_id)?;
    if !repository_supports_local_write_access(&repo) {
        return Err("only repositories with local write access can be relocated".to_string());
    }

    let next_path = request.path.trim();
    if next_path.is_empty() {
        return Err("repository path cannot be empty".to_string());
    }

    let repo_root =
        normalize_repository_root_for_backend(&state.root, next_path, &repo.backend_record, true)?;
    if !repo_root.is_dir() {
        return Err("repository path is not a directory".to_string());
    }
    ensure_backend_path_is_attachable(&state.root, &repo.backend_record, &repo_root)?;

    let metadata_path = repository_meta_dir(&repo_root).join(REPO_METADATA_FILE_NAME);
    if !metadata_path.exists() {
        return Err("repository metadata not found in selected folder".to_string());
    }
    let raw = fs::read_to_string(&metadata_path).map_err(io_error)?;
    let metadata =
        serde_json::from_str::<RepositoryMetadataFileImport>(&raw).map_err(json_error)?;
    if metadata.repo_id != request.repo_id {
        return Err("selected folder belongs to a different repository".to_string());
    }
    rewrite_repository_metadata_if_needed(
        &state.root,
        &metadata_path,
        &metadata,
        &repo_root,
        Some(&repo_root),
    )?;

    let registry = open_registry_connection(&state.registry_path)?;
    registry
        .execute(
            r#"
                UPDATE repositories
                SET path = ?2, status = 'ready', updated_at = ?3
                WHERE repo_id = ?1
                "#,
            params![
                request.repo_id.as_str(),
                repo_root.to_string_lossy().to_string(),
                now_rfc3339()
            ],
        )
        .map_err(db_error)?;
    gather::libraries_changed(state);

    sync_repository(
        state,
        SyncRequest {
            repo_id: request.repo_id.clone(),
        },
    )?;

    let repository = state.load_repository_record(&request.repo_id)?.summary;
    log_repository_management(
        "info",
        "relocateSuccess",
        "资源库路径迁移完成。",
        serde_json::json!({
            "repoId": repository.repo_id.as_str(),
            "path": repository.path.as_str(),
        }),
    );
    Ok(RepositoryMutationResponse { repository })
}

pub(super) fn update_repository_backend_config(
    state: &RepositoryState,
    request: RepositoryBackendConfigUpdateRequest,
) -> Result<RepositoryMutationResponse, String> {
    state.ensure_initialized()?;
    log_repository_management(
        "info",
        "backendConfigUpdateStart",
        "开始更新资源库后端配置。",
        serde_json::json!({
            "repoId": request.repo_id.as_str(),
            "configKeys": request
                .backend_config
                .as_object()
                .map(|object| object.keys().cloned().collect::<Vec<_>>())
                .unwrap_or_default(),
        }),
    );

    if !request.backend_config.is_object() {
        return Err("backend config must be a JSON object".to_string());
    }

    let repo = state.load_repository_record(&request.repo_id)?;
    let mut next_backend_config = request.backend_config.clone();
    preserve_netease_cache_config(&repo.backend_record, &mut next_backend_config);
    let repo_root = normalize_repository_root_for_backend(
        &state.root,
        &repo.summary.path,
        &repo.backend_record,
        true,
    )?;
    let metadata_path = repository_meta_dir(&repo_root).join(REPO_METADATA_FILE_NAME);
    if metadata_path.exists() {
        let raw = fs::read_to_string(&metadata_path).map_err(io_error)?;
        let metadata =
            serde_json::from_str::<RepositoryMetadataFileImport>(&raw).map_err(json_error)?;
        let rewritten = RepositoryMetadataFile {
            repo_id: metadata.repo_id,
            name: metadata
                .name
                .clone()
                .unwrap_or_else(|| infer_repository_name(&repo_root)),
            root_path: metadata
                .root_path
                .clone()
                .unwrap_or_else(|| repo_root.to_string_lossy().to_string()),
            backend_plugin_id: metadata
                .backend_plugin_id
                .clone()
                .unwrap_or_else(|| repo.backend_record.plugin_id.clone()),
            backend_config: next_backend_config.clone(),
            created_at: metadata.created_at.clone().unwrap_or_else(now_rfc3339),
            schema_version: metadata.schema_version.unwrap_or(REPO_SCHEMA_VERSION),
        };
        let metadata_json = serde_json::to_string_pretty(&rewritten).map_err(json_error)?;
        fs::write(&metadata_path, metadata_json).map_err(io_error)?;
    }

    let registry = open_registry_connection(&state.registry_path)?;
    registry
        .execute(
            r#"
                UPDATE repositories
                SET backend_config_json = ?2, updated_at = ?3
                WHERE repo_id = ?1
                "#,
            params![
                request.repo_id.as_str(),
                next_backend_config.to_string(),
                now_rfc3339()
            ],
        )
        .map_err(db_error)?;

    let repository = state.load_repository_record(&request.repo_id)?.summary;
    log_repository_management(
        "info",
        "backendConfigUpdateSuccess",
        "资源库后端配置更新完成。",
        serde_json::json!({
            "repoId": repository.repo_id.as_str(),
            "backendPluginId": repository.backend.plugin_id.as_str(),
        }),
    );
    Ok(RepositoryMutationResponse { repository })
}

pub(super) fn configure_netease_repository_cache(
    state: &RepositoryState,
    request: NeteaseRepositoryCacheConfigureRequest,
) -> Result<NeteaseRepositoryCacheConfigureResponse, String> {
    state.ensure_initialized()?;
    log_repository_management(
        "info",
        "neteaseCacheConfigureStart",
        "开始配置网易云音乐资源库缓存。",
        serde_json::json!({
            "repoId": request.repo_id.as_str(),
            "path": request.path.as_str(),
            "migrateLegacyCache": request.migrate_legacy_cache,
        }),
    );

    let repo = state.load_repository_record(&request.repo_id)?;
    if repo.backend_record.plugin_id != NETEASE_CLOUD_MUSIC_PLUGIN_ID {
        return Err(
            "only netease cloud music repositories support cache configuration".to_string(),
        );
    }

    let selected = request.path.trim();
    if selected.is_empty() {
        return Err("cache directory cannot be empty".to_string());
    }
    let cache_root = normalize_external_cache_root(selected)?;
    fs::create_dir_all(&cache_root).map_err(io_error)?;
    let storage_paths = ensure_repository_storage_paths(
        &state.root,
        &repo.summary.repo_id,
        &cache_root,
        &repo.backend_record.plugin_id,
    )?;
    hide_repository_meta_dir(&storage_paths.metadata_dir);

    let old_state_dir = repository_state_storage_dir(&state.root, &repo.summary.repo_id);
    let old_metadata_dir = old_state_dir.join(REPO_META_DIR);
    let mut migration = NeteaseRepositoryCacheMigrationSummary::empty();
    if old_metadata_dir.exists() && old_metadata_dir != storage_paths.metadata_dir {
        // 库文件也在里面，后台开着时挪不走。
        let _paused = search_index::pause(&old_metadata_dir)?;
        migration.moved_state_files +=
            merge_netease_cache_state_contents(&old_metadata_dir, &storage_paths.metadata_dir)?;
    }

    let mut backend_config = repo.backend_record.config.clone();
    if !backend_config.is_object() {
        backend_config = serde_json::json!({});
    }
    if let Some(object) = backend_config.as_object_mut() {
        object
            .entry("sourceUri".to_string())
            .or_insert_with(|| serde_json::json!(netease_source_uri_for_repo(&repo)));
        object.insert(
            "localCachePath".to_string(),
            serde_json::json!(cache_root.to_string_lossy().to_string()),
        );
    }

    write_repository_metadata(
        &storage_paths.metadata_dir,
        &repo.summary.repo_id,
        &repo.summary.name,
        &cache_root,
        &repo.backend_record.plugin_id,
        &backend_config,
        None,
    )?;

    let registry = open_registry_connection(&state.registry_path)?;
    registry
        .execute(
            r#"
                UPDATE repositories
                SET path = ?2, backend_config_json = ?3, status = 'ready', updated_at = ?4
                WHERE repo_id = ?1
                "#,
            params![
                repo.summary.repo_id.as_str(),
                cache_root.to_string_lossy().to_string(),
                backend_config.to_string(),
                now_rfc3339(),
            ],
        )
        .map_err(db_error)?;

    if request.migrate_legacy_cache {
        let updated_repo = state.load_repository_record(&request.repo_id)?;
        migrate_netease_playback_cache(&state.root, &updated_repo, &cache_root, &mut migration)?;
    }

    let repository = state.load_repository_record(&request.repo_id)?.summary;
    log_repository_management(
        "info",
        "neteaseCacheConfigureSuccess",
        "网易云音乐资源库缓存配置完成。",
        serde_json::json!({
            "repoId": repository.repo_id.as_str(),
            "path": repository.path.as_str(),
            "movedStateFiles": migration.moved_state_files,
        }),
    );
    Ok(NeteaseRepositoryCacheConfigureResponse {
        repository,
        migration,
    })
}

pub(super) fn export_repository(
    state: &RepositoryState,
    request: RepositoryExportRequest,
) -> Result<RepositoryExportResponse, String> {
    state.ensure_initialized()?;
    log_repository_management(
        "info",
        "exportStart",
        "开始导出资源库。",
        serde_json::json!({
            "repoId": request.repo_id.as_str(),
            "target": request.target.as_str(),
        }),
    );
    let repository = state.load_repository_record(&request.repo_id)?.summary;
    let repo_root = PathBuf::from(&repository.path);

    match request.target.as_str() {
        "archive" => {
            let archive = request
                .archive
                .ok_or_else(|| "archive export options are required".to_string())?;
            export_repository_archive(&repo_root, &archive)?;
            let response = RepositoryExportResponse {
                repository,
                target: "archive".to_string(),
                output_path: Some(archive.output_path),
                format: Some(archive.format),
                encrypted: Some(archive.encrypt),
                remote: None,
                branch: None,
                message: "资源库压缩包已导出".to_string(),
            };
            log_repository_management(
                "info",
                "exportSuccess",
                "资源库导出完成。",
                serde_json::json!({
                    "repoId": response.repository.repo_id.as_str(),
                    "target": response.target.as_str(),
                    "outputPath": response.output_path.as_deref(),
                }),
            );
            Ok(response)
        }
        "git" => {
            let git = request.git.unwrap_or(RepositoryGitExportOptions {
                remote: None,
                branch: None,
                message: None,
            });
            let result = export_repository_to_git(&repo_root, &git)?;
            let response = RepositoryExportResponse {
                repository,
                target: "git".to_string(),
                output_path: None,
                format: None,
                encrypted: None,
                remote: Some(result.remote),
                branch: Some(result.branch),
                message: result.message,
            };
            log_repository_management(
                "info",
                "exportSuccess",
                "资源库导出完成。",
                serde_json::json!({
                    "repoId": response.repository.repo_id.as_str(),
                    "target": response.target.as_str(),
                    "remote": response.remote.as_deref(),
                    "branch": response.branch.as_deref(),
                }),
            );
            Ok(response)
        }
        value => Err(format!("unsupported repository export target: {value}")),
    }
}

pub(super) fn sync_repository(
    state: &RepositoryState,
    request: SyncRequest,
) -> Result<SyncResult, String> {
    sync_repository_cancellable(state, request, &NeverCancelled)
}

pub(super) fn sync_repository_cancellable(
    state: &RepositoryState,
    request: SyncRequest,
    cancellation: &dyn CancellationCheck,
) -> Result<SyncResult, String> {
    cancellation.checkpoint()?;
    log_repository_management(
        "info",
        "syncStart",
        "开始同步资源库。",
        serde_json::json!({ "repoId": request.repo_id.as_str() }),
    );
    let result = sync_repository_with_candidate_skips_and_hint_paths(
        state,
        &request.repo_id,
        &HashSet::new(),
        &std::collections::BTreeSet::new(),
        cancellation,
    )?;
    log_repository_management(
        "info",
        "syncSuccess",
        "资源库同步完成。",
        serde_json::json!({
            "repoId": result.repo_id.as_str(),
            "scannedFiles": result.scanned_files,
            "createdAssets": result.created_assets,
            "updatedAssets": result.updated_assets,
            "deletedAssets": result.deleted_assets,
        }),
    );
    Ok(result)
}

pub(super) fn sync_repository_changed_paths(
    state: &RepositoryState,
    repo_id: &str,
    changed_paths: &std::collections::BTreeSet<String>,
    settled: &HashMap<String, KnownContent>,
) -> Result<SyncResult, String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(repo_id)?;
    let mut connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let tx = connection.transaction().map_err(db_error)?;

    let sync =
        sync_repository_changed_paths_incremental(&state.root, &tx, &repo, changed_paths, settled)
            .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok(sync)
}

pub(super) fn sync_repository_with_candidate_skips(
    state: &RepositoryState,
    repo_id: &str,
    skip_hardlink_candidate_paths: &HashSet<String>,
) -> Result<SyncResult, String> {
    sync_repository_with_candidate_skips_and_hint_paths(
        state,
        repo_id,
        skip_hardlink_candidate_paths,
        &std::collections::BTreeSet::new(),
        &NeverCancelled,
    )
}

fn sync_repository_with_candidate_skips_and_hint_paths(
    state: &RepositoryState,
    repo_id: &str,
    skip_hardlink_candidate_paths: &HashSet<String>,
    hint_paths: &std::collections::BTreeSet<String>,
    cancellation: &dyn CancellationCheck,
) -> Result<SyncResult, String> {
    cancellation.checkpoint()?;
    state.ensure_initialized()?;
    let repo = state.load_repository_record(repo_id)?;
    let mut connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let tx = connection.transaction().map_err(db_error)?;

    let scan = sync_repository_files(
        &state.root,
        &tx,
        &repo,
        skip_hardlink_candidate_paths,
        hint_paths,
        cancellation,
    )
    .map_err(db_error)?;
    cancellation.checkpoint()?;
    tx.commit().map_err(db_error)?;
    Ok(scan)
}
