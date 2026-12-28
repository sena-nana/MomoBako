//! Repository management workflows such as create, import, relocate, export, and sync.

use super::opening::{Opening, Permit, Place};
use super::*;

pub(super) fn log_repository_management(
    level: &str,
    action: &str,
    message: &str,
    context: serde_json::Value,
) {
    crate::app_log!(level, "repository.management", action, message, context);
}

pub(super) fn create_repository(
    state: &RepositoryState,
    request: RepositoryMutationRequest,
    permit: Option<Permit<'_>>,
) -> Result<RepositoryMutationResponse, String> {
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
    let opening = Opening::creating(state, &request)?;
    opening.permitted(permit)?;
    open_repository(state, opening)
}

pub(super) fn import_repository(
    state: &RepositoryState,
    request: RepositoryMutationRequest,
    permit: Option<Permit<'_>>,
) -> Result<RepositoryMutationResponse, String> {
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
    let opening = Opening::importing(state, &request)?;
    opening.permitted(permit)?;
    open_repository(state, opening)
}

pub(super) fn attach_repository_folder(
    state: &RepositoryState,
    request: RepositoryFolderRequest,
    permit: Option<Permit<'_>>,
) -> Result<RepositoryMutationResponse, String> {
    log_repository_management(
        "info",
        "attachStart",
        "开始挂载资源库目录。",
        serde_json::json!({ "path": request.path.as_str() }),
    );
    let opening = Opening::attaching(state, &request)?;
    opening.permitted(permit)?;
    ensure_backend_path_is_attachable(&state.root, &opening.backend, &opening.repo_root)?;
    open_repository(state, opening)
}

/// 照算好的 [`Opening`] 登记资源库。这个位置登记过的只重新同步，不改它的登记。
fn open_repository(
    state: &RepositoryState,
    opening: Opening,
) -> Result<RepositoryMutationResponse, String> {
    let same_account = state.find_existing_repository_for_backend(&opening.requested)?;
    let known = match &opening.place {
        Place::Known(record) if same_account.is_none() => Some(record),
        _ => None,
    };
    // 位置上还认不出是它的不同步，照旧列成没接上。
    let in_place = known.is_some_and(|record| !record.away);
    if in_place && (opening.importing || !opening.skip_initial_sync) {
        let repo_id = opening.repo_id.clone();
        sync_repository(state, SyncRequest { repo_id })?;
    }
    if let Some(repository) = same_account.or(known.map(|record| record.summary.clone())) {
        log_repository_management(
            "info",
            "openAlreadyRegistered",
            "资源库已存在，复用现有记录。",
            serde_json::json!({
                "repoId": repository.repo_id.as_str(),
                "path": repository.path.as_str(),
                "backendPluginId": repository.backend.plugin_id.as_str(),
            }),
        );
        return Ok(RepositoryMutationResponse { repository });
    }
    let repo_root = &opening.repo_root;
    let registry = open_registry_connection(&state.registry_path)?;
    log_same_library_id(state, &opening)?;
    let seed = RepositorySeed {
        repo_id: &opening.repo_id,
        library_id: &opening.library_id,
        name: &opening.name,
        root_path: "",
        status: "ready",
    };
    let mut prepared = false;
    if opening.importing {
        migrate_legacy_meta_dir_if_needed(repo_root, &opening.backend.plugin_id)?;
        let metadata_dir = repository_meta_dir(repo_root);
        prepared = metadata_dir.exists();
        // 更新版本升级过的库不登记，也不改它的元数据文件。
        let existing_database = metadata_dir.join(REPO_DB_FILE_NAME);
        if existing_database.is_file() {
            refuse_newer_database_file(&existing_database)?;
        }
        if let Ok(Some(metadata)) = &opening.metadata {
            let path = metadata_dir.join(REPO_METADATA_FILE_NAME);
            rewrite_repository_metadata_if_needed(&state.root, &path, metadata, repo_root, None)?;
        } else if prepared {
            // 元数据文件丢了，补一份，不然下次打开还要重建、删除时也认不出来。
            let backend = &opening.backend;
            write_repository_metadata(
                &metadata_dir,
                &opening.library_id,
                &opening.name,
                repo_root,
                &backend.plugin_id,
                &backend.config,
                kept_created_at(&metadata_dir, &opening.library_id, &KnownLibrary::default()),
            )?;
            log_repository_management(
                "warn",
                "metadataFileRestored",
                "导入的文件夹里没有元数据文件，补了一份。",
                serde_json::json!({
                    "repoId": opening.repo_id.as_str(),
                    "path": repo_root.to_string_lossy(),
                }),
            );
        }
    }
    if !prepared {
        initialize_repository_directory(&state.root, repo_root, &seed, &opening.backend)?;
    }

    let transaction = begin(&registry)?;
    if let Some(away) = &opening.displaces {
        displace(&transaction, away)?;
        log_repository_management(
            "warn",
            "awayEntryDisplaced",
            "这个位置登记给的资源库不在这里，先收着，位置给现在加进来的。",
            serde_json::json!({
                "repoId": away,
                "nowRepoId": opening.repo_id.as_str(),
                "path": repo_root.to_string_lossy(),
            }),
        );
    }
    let entry = match &opening.place {
        Place::Moved(record) => {
            bring_back(&transaction, record, repo_root)?;
            Entry::Moved
        }
        _ => Entry::New,
    };
    register_repository(&transaction, repo_root, &seed, &opening.backend, entry)?;
    transaction.commit().map_err(db_error)?;
    gather::libraries_changed(state);
    if opening.importing || !opening.skip_initial_sync {
        sync_repository(
            state,
            SyncRequest {
                repo_id: opening.repo_id.clone(),
            },
        )?;
    }

    let repository = state.load_repository_record(&opening.repo_id)?.summary;
    let (action, message) = match opening.importing {
        true => ("importSuccess", "资源库导入完成。"),
        false => ("createSuccess", "资源库创建完成。"),
    };
    log_repository_management(
        "info",
        action,
        message,
        serde_json::json!({
            "repoId": repository.repo_id.as_str(),
            "path": repository.path.as_str(),
            "backendPluginId": repository.backend.plugin_id.as_str(),
            "assetCount": repository.asset_count,
        }),
    );
    Ok(RepositoryMutationResponse { repository })
}

/// 库内编号和登记着的一样、又当另一个资源库加入时记一笔，查问题时知道这两个文件夹里的素材编号会一样。
fn log_same_library_id(state: &RepositoryState, opening: &Opening) -> Result<(), String> {
    if !matches!(opening.place, Place::New) {
        return Ok(());
    }
    for other in state.load_repository_records()? {
        if other.library.id == opening.library_id {
            log_repository_management(
                "info",
                "joinedBesideSameId",
                "文件夹里写着的编号和登记着的一样，另起本机编号加入，两个各用各的。",
                serde_json::json!({
                    "repoId": opening.repo_id,
                    "path": opening.repo_root.to_string_lossy(),
                    "libraryId": opening.library_id.as_str(),
                    "registeredRepoId": other.summary.repo_id,
                    "registeredPath": other.summary.path,
                }),
            );
        }
    }
    Ok(())
}

/// 一个位置只能登记给一个资源库，两条登记写同一个数据库会互相顶。
fn refuse_place_of_another(
    state: &RepositoryState,
    repo: &RepositoryRecord,
    place: &Path,
) -> Result<(), String> {
    let registered = state.load_repository_records()?.into_iter().find(|other| {
        other.summary.repo_id != repo.summary.repo_id
            && same_place(Path::new(&other.summary.path), place)
    });
    match registered {
        Some(other) => Err(format!(
            "这个文件夹已经是资源库「{}」：{}",
            other.summary.name, other.summary.path
        )),
        None => Ok(()),
    }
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

    let repo = state.load_repository_entry(&request.repo_id)?;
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
    let metadata_dir = repository_meta_dir(&repo_root);
    if metadata.repo_id != repo.library.id
        || !matches!(
            find_library(&metadata_dir, &repo.library.id, &repo.known),
            Found::Same
        )
    {
        return Err("selected folder belongs to a different repository".to_string());
    }
    refuse_place_of_another(state, &repo, &repo_root)?;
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
                SET path = ?2, status = 'ready', updated_at = ?3, library_volume = NULL,
                  library_volume_path = NULL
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
            created_at: kept_created_at(
                &repository_meta_dir(&repo_root),
                &repo.library.id,
                &repo.known,
            ),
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

    let repo = state.load_repository_entry(&request.repo_id)?;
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
    refuse_place_of_another(state, &repo, &cache_root)?;
    fs::create_dir_all(&cache_root).map_err(io_error)?;
    let storage_paths = ensure_repository_storage_paths(
        &state.root,
        &repo.summary.repo_id,
        &cache_root,
        &repo.backend_record.plugin_id,
    )?;
    hide_repository_meta_dir(&storage_paths.metadata_dir);
    // 这个文件夹里已经有记录的，数据库和编号都用它的。
    let written = read_repository_metadata(&storage_paths.metadata_dir)
        .ok()
        .flatten();
    let library_id = written.map_or_else(|| repo.library.id.clone(), |metadata| metadata.repo_id);
    let known = match library_id == repo.library.id {
        true => repo.known.clone(),
        false => KnownLibrary::default(),
    };

    let old_state_dir = repository_state_storage_dir(&state.root, &repo.summary.repo_id)?;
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
        &library_id,
        &repo.summary.name,
        &cache_root,
        &repo.backend_record.plugin_id,
        &backend_config,
        kept_created_at(&storage_paths.metadata_dir, &library_id, &known),
    )?;

    let registry = open_registry_connection(&state.registry_path)?;
    registry
        .execute(
            r#"
                UPDATE repositories
                SET path = ?2, backend_config_json = ?3, status = 'ready', updated_at = ?4,
                  library_id = ?5, library_created_at = NULL, library_db_created_at = NULL,
                  library_volume = NULL, library_volume_path = NULL
                WHERE repo_id = ?1
                "#,
            params![
                repo.summary.repo_id.as_str(),
                cache_root.to_string_lossy().to_string(),
                backend_config.to_string(),
                now_rfc3339(),
                library_id,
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

/// 在别的写操作里顺带同步：调用方已经拿着写锁，也就不等别的同步，见 `sync_gate.rs`。
pub(super) fn sync_repository(
    state: &RepositoryState,
    request: SyncRequest,
) -> Result<SyncResult, String> {
    log_sync_start(&request.repo_id);
    let result = sync_whole_repository(state, &request.repo_id, None, &NeverCancelled, &|| false)?;
    log_sync_success(&result);
    Ok(result)
}

/// 单独的一次同步。扫描时不占写锁，每写一段用 `locked` 占一次；这个资源库已经在同步的话并到那一次里。
pub(super) fn sync_repository_in_steps(
    state: &RepositoryState,
    request: SyncRequest,
    locked: Locked<'_>,
    cancellation: &dyn CancellationCheck,
) -> Result<SyncResult, String> {
    let repo_id = request.repo_id.as_str();
    // 不管取消在哪一步，都不自己重做；等着的正是自己重做的那次，它也跟着停。
    let stop_if_cancelled = |_: &String| {
        if cancellation.is_cancelled() {
            state.sync_gate.stop_follow_ups(|id| id == repo_id);
        }
    };
    let entered = cancellation
        .checkpoint()
        .and_then(|()| state.sync_gate.enter(repo_id, cancellation));
    let pass = match entered.inspect_err(stop_if_cancelled)? {
        Turn::Mine(pass) => pass,
        Turn::Shared(result) => return Ok(result),
    };
    state.sync_gate.restart(repo_id);
    log_sync_start(repo_id);
    let again = || pass.wanted_again();
    let result = sync_whole_repository(state, repo_id, Some(locked), cancellation, &again)
        .inspect_err(stop_if_cancelled)?;
    log_sync_success(&result);
    pass.finish(&result);
    Ok(result)
}

/// 上次同步留着没写的搬家，现在再整库同步一次。没有留着的、现在不该来的返回 `None`。`pass` 是调用方占着的那一次。
pub(super) fn sync_held_moves(
    state: &RepositoryState,
    repo_id: &str,
    pass: &SyncPass<'_>,
    locked: Locked<'_>,
) -> Option<Result<SyncResult, String>> {
    let follow_up = state.sync_gate.begin_follow_up(repo_id)?;
    log_sync_start(repo_id);
    let again = || pass.wanted_again();
    let result = sync_whole_repository(state, repo_id, Some(locked), &follow_up, &again);
    match &result {
        Ok(result) => log_sync_success(result),
        Err(_) if follow_up.is_cancelled() => log_repository_management(
            "info",
            "heldMovesSyncStopped",
            "为留着的搬家再同步，做到一半停下了。",
            serde_json::json!({ "repoId": repo_id }),
        ),
        Err(error) => log_repository_management(
            "warn",
            "heldMovesSyncFailed",
            "为留着的搬家再同步一次时失败。",
            serde_json::json!({ "repoId": repo_id, "error": error }),
        ),
    }
    Some(result)
}

fn log_sync_start(repo_id: &str) {
    log_repository_management(
        "info",
        "syncStart",
        "开始同步资源库。",
        serde_json::json!({ "repoId": repo_id }),
    );
}

fn log_sync_success(result: &SyncResult) {
    log_repository_management(
        "info",
        "syncSuccess",
        "资源库同步完成。",
        serde_json::json!({
            "repoId": result.repo_id.as_str(),
            "scannedFiles": result.scanned_files,
            "createdAssets": result.created_assets,
            "updatedAssets": result.updated_assets,
            "unchangedAssets": result.unchanged_assets,
            "deletedAssets": result.deleted_assets,
            "changed": result.changed,
        }),
    );
}

pub(super) fn sync_repository_changed_paths(
    state: &RepositoryState,
    repo_id: &str,
    changed_paths: &std::collections::BTreeSet<String>,
    settled: &HashMap<String, KnownContent>,
) -> Result<SyncResult, String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(repo_id)?;
    let mut connection = state.open_repository_connection(&repo)?;
    let tx = connection.transaction().map_err(db_error)?;

    let sync =
        sync_repository_changed_paths_incremental(&state.root, &tx, &repo, changed_paths, settled)
            .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok(sync)
}

fn sync_whole_repository(
    state: &RepositoryState,
    repo_id: &str,
    locked: Option<Locked<'_>>,
    cancellation: &dyn CancellationCheck,
    wanted_again: &dyn Fn() -> bool,
) -> Result<SyncResult, String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(repo_id)?;
    // 缺了数据库的先在这里建好，后面每一段只管打开。
    drop(state.open_repository_connection(&repo)?);
    let store = InSteps::new(state, &repo.library, locked);
    let mut held = HeldMoves::default();
    let result = sync_repository_files(
        &state.root,
        &repo,
        &store,
        cancellation,
        wanted_again,
        &mut held,
    );
    let ended = match &result {
        Ok(_) => Ended::Finished,
        Err(_) if cancellation.is_cancelled() => Ended::Cancelled,
        Err(_) => Ended::Failed,
    };
    state.sync_gate.note_held(repo_id, held, ended);
    let result = result?;
    let mut remember = || {
        let registry = open_registry_connection(&state.registry_path)?;
        remember_library(&state.root, &registry, &repo).map(|_| ())
    };
    match locked {
        Some(locked) => locked(&mut remember)?,
        None => remember()?,
    }
    Ok(result)
}
