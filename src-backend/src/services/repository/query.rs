//! Repository query and playback source preparation workflows.

use super::*;

const MAX_RECENT_ACCESS_ENTRIES: i64 = 50;

pub(super) fn load_snapshot(
    state: &RepositoryState,
    repo_id: &str,
) -> Result<RepositorySnapshot, String> {
    state.ensure_initialized()?;

    let repo = state.load_repository_record(repo_id)?;
    let repo_root = PathBuf::from(&repo.summary.path);
    let connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let asset_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE status != 'deleted'",
            [],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    let trash_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE status = 'deleted'",
            [],
            |row| row.get(0),
        )
        .map_err(db_error)?;

    let thumbnail_root = state.repository_thumbnail_root(&repo)?;
    let folders = load_folder_summaries(&connection, repo_id).map_err(db_error)?;
    let assets = normalize_asset_summaries(
        &connection,
        &repo,
        &thumbnail_root,
        load_assets(&connection, repo_id).map_err(db_error)?,
    )?;
    let quick_access = load_repository_shortcuts(&connection, repo_id).map_err(db_error)?;
    let tag_groups = load_repository_tag_groups(&connection, repo_id).map_err(db_error)?;
    let playlists = load_playlists(&connection, repo_id).map_err(db_error)?;
    let metadata_fields = load_metadata_fields(&connection).map_err(db_error)?;
    let recent_revision_count: i64 = connection
        .query_row("SELECT COUNT(*) FROM revisions", [], |row| row.get(0))
        .map_err(db_error)?;
    let overview = build_repository_overview(&repo_root, &assets, trash_count)?;

    Ok(RepositorySnapshot {
        repository: RepositorySummary {
            asset_count,
            ..repo.summary
        },
        folder_label: dominant_folder_label(&folders, &assets),
        folders,
        assets,
        playlists,
        quick_access,
        tag_groups,
        metadata_fields,
        recent_revision_count,
        overview,
    })
}

pub(super) fn load_asset_detail(
    state: &RepositoryState,
    repo_id: &str,
    asset_id: &str,
) -> Result<AssetDetail, String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(repo_id)?;
    let connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    load_asset_detail_from_connection(&connection, repo_id, asset_id, &AssetKinds::load(state))
        .map_err(db_error)
}

pub(super) fn list_group_members(
    state: &RepositoryState,
    repo_id: &str,
    asset_id: &str,
) -> Result<Option<AssetGroupMembers>, String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(repo_id)?;
    let connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let mut found = AssetKinds::load(state)
        .group_members(&connection, repo_id, asset_id)
        .map_err(db_error)?;
    if let Some(group) = &mut found {
        let paths = group
            .members
            .iter()
            .map(|member| member.path.clone())
            .collect::<Vec<_>>();
        // 缩略图读不出来不影响列出成员。
        match file_thumbnails(state, &repo, &connection, &paths) {
            Ok(mut thumbnails) => {
                for member in &mut group.members {
                    member.thumbnail_path = thumbnails.remove(&member.path).map(|(path, _)| path);
                }
            }
            Err(error) => eprintln!("读取同组素材的缩略图失败：{asset_id}：{error}"),
        }
    }
    Ok(found)
}

pub(super) fn read_file(
    state: &RepositoryState,
    request: FileReadRequest,
) -> Result<Vec<u8>, String> {
    fs::read(resolve_file_path(state, request)?).map_err(io_error)
}

/// 仓库内相对路径换成本机绝对路径，检查和 `read_file` 相同。只查不改，不记访问。
pub(super) fn resolve_file_path(
    state: &RepositoryState,
    request: FileReadRequest,
) -> Result<PathBuf, String> {
    state.ensure_initialized()?;

    let repo = state.load_repository_record(&request.repo_id)?;
    if !repository_supports_local_read_access(&repo) {
        return Err(format!(
            "file preview read is not available for backend: {}",
            repo.summary.backend.plugin_id
        ));
    }

    let entry_path = normalize_entry_path(&request.path)?;
    let repo_root = PathBuf::from(&repo.summary.path);
    let file_path = resolve_repository_relative_path(&repo_root, &entry_path)?;
    if !file_path.exists() {
        return Err(format!("file not found: {entry_path}"));
    }
    if !file_path.is_file() {
        return Err(format!("path is not a file: {entry_path}"));
    }

    Ok(file_path)
}

/// 这几个路径上各是哪个素材。
pub(super) fn asset_ids_at(
    state: &RepositoryState,
    repo_id: &str,
    paths: &[String],
) -> Result<BTreeMap<String, String>, String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(repo_id)?;
    let connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let mut statement = connection
        .prepare(
            "SELECT asset_id FROM assets WHERE repo_id = ?1 AND path = ?2 AND status != 'deleted'",
        )
        .map_err(db_error)?;
    let mut known = BTreeMap::new();
    for path in paths {
        let found = statement
            .query_row(params![repo.summary.repo_id, path], |row| row.get(0))
            .optional()
            .map_err(db_error)?;
        if let Some(asset_id) = found {
            known.insert(path.clone(), asset_id);
        }
    }
    Ok(known)
}

pub(super) fn prepare_preview_file_source(
    state: &RepositoryState,
    request: FileReadRequest,
) -> Result<FilePreviewSourceResponse, String> {
    state.ensure_initialized()?;

    let repo = state.load_repository_record(&request.repo_id)?;
    if !repository_supports_local_read_access(&repo) {
        return Err(format!(
            "file preview source is not available for backend: {}",
            repo.summary.backend.plugin_id
        ));
    }

    let entry_path = normalize_entry_path(&request.path)?;
    let connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let repo_root = PathBuf::from(&repo.summary.path);
    let file_path = resolve_repository_relative_path(&repo_root, &entry_path)?;
    if !file_path.exists() {
        return Err(format!("file not found: {entry_path}"));
    }
    if !file_path.is_file() {
        return Err(format!("path is not a file: {entry_path}"));
    }
    record_entry_access_in_connection(&connection, &request.repo_id, &entry_path)
        .map_err(db_error)?;

    preview_source_of(&repo, request.repo_id, entry_path, &file_path)
}

/// 压缩包里取出来的文件 `file` 的预览来源，`request.path` 带着 `//`。访问记在最外面的包上。
pub(super) fn prepare_archive_preview(
    state: &RepositoryState,
    request: FileReadRequest,
    file: &Path,
) -> Result<FilePreviewSourceResponse, String> {
    let repo = state.load_repository_record(&request.repo_id)?;
    let connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let outer = normalize_entry_path(outer_archive(&request.path))?;
    record_entry_access_in_connection(&connection, &request.repo_id, &outer).map_err(db_error)?;
    preview_source_of(&repo, request.repo_id, request.path, file)
}

fn preview_source_of(
    repo: &RepositoryRecord,
    repo_id: String,
    entry_path: String,
    file_path: &Path,
) -> Result<FilePreviewSourceResponse, String> {
    let metadata = fs::metadata(file_path).map_err(io_error)?;
    let modified_at = metadata
        .modified()
        .ok()
        .map(system_time_to_rfc3339)
        .transpose()
        .map_err(time_error)?;
    let extension = file_path
        .extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let media_type = preview_media_type_for_extension(&extension).to_string();
    let token = preview_file_token(
        &repo.summary.repo_id,
        &repo.summary.path,
        &entry_path,
        metadata.len(),
        modified_at.as_deref().unwrap_or_default(),
    );

    Ok(FilePreviewSourceResponse {
        repo_id,
        path: entry_path,
        token,
        local_path: Some(file_path.to_string_lossy().to_string()),
        media_type,
        size_bytes: metadata.len() as i64,
        modified_at,
    })
}

pub(super) fn record_entry_access(
    state: &RepositoryState,
    request: EntryAccessRecordRequest,
) -> Result<EntryAccessRecordResponse, String> {
    state.ensure_initialized()?;

    let repo = state.load_repository_record(&request.repo_id)?;
    let connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let entry_path = normalize_entry_path(&request.path)?;
    let recorded_at = record_entry_access_in_connection(&connection, &request.repo_id, &entry_path)
        .map_err(db_error)?;

    Ok(EntryAccessRecordResponse {
        repo_id: request.repo_id,
        path: entry_path,
        recorded_at,
    })
}

pub(super) fn clear_recent_access_history(
    state: &RepositoryState,
    request: RecentAccessHistoryClearRequest,
) -> Result<RecentAccessHistoryClearResponse, String> {
    state.ensure_initialized()?;

    let repo = state.load_repository_record(&request.repo_id)?;
    let connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let cleared_count = connection
        .execute(
            r#"
            UPDATE assets
            SET last_accessed_at = NULL
            WHERE repo_id = ?1 AND last_accessed_at IS NOT NULL
            "#,
            [&request.repo_id],
        )
        .map_err(db_error)?;

    Ok(RecentAccessHistoryClearResponse {
        repo_id: request.repo_id,
        cleared_count,
    })
}

pub(super) fn prepare_entry_playback_source_with_progress(
    state: &RepositoryState,
    request: EntryPlaybackRequest,
    emit: &mut dyn FnMut(EntryPlaybackProgressEvent) -> Result<(), String>,
) -> Result<EntryPlaybackSourceResponse, String> {
    state.prepare_entry_playback_source_internal(request, Some(emit))
}

pub(super) fn search_assets(
    state: &RepositoryState,
    request: SearchRequest,
) -> Result<SearchResponse, String> {
    state.ensure_initialized()?;

    let normalized_query = request.query.trim().to_lowercase();
    if normalized_query.is_empty()
        && request.tag.is_none()
        && request
            .tags
            .as_ref()
            .map(|items| items.iter().all(|item| item.trim().is_empty()))
            .unwrap_or(true)
        && request.metadata_key.is_none()
        && request
            .exclude_query
            .as_ref()
            .map(|item| item.trim().is_empty())
            .unwrap_or(true)
        && request
            .exclude_path_prefixes
            .as_ref()
            .map(|items| items.iter().all(|item| item.trim().is_empty()))
            .unwrap_or(true)
        && request
            .exclude_tags
            .as_ref()
            .map(|items| items.iter().all(|item| item.trim().is_empty()))
            .unwrap_or(true)
        && request
            .exclude_formats
            .as_ref()
            .map(|items| items.iter().all(|item| item.trim().is_empty()))
            .unwrap_or(true)
        && request
            .exclude_metadata_filters
            .as_ref()
            .map(|items| {
                items
                    .iter()
                    .all(|item| item.key.trim().is_empty() || item.value.trim().is_empty())
            })
            .unwrap_or(true)
        && request
            .exclude_number_filters
            .as_ref()
            .map(|items| {
                items.iter().all(|item| {
                    item.key.trim().is_empty() || (item.min.is_none() && item.max.is_none())
                })
            })
            .unwrap_or(true)
        && request
            .exclude_date_filters
            .as_ref()
            .map(|items| {
                items.iter().all(|item| {
                    item.key.trim().is_empty() || (item.from.is_none() && item.to.is_none())
                })
            })
            .unwrap_or(true)
        && request
            .metadata_filters
            .as_ref()
            .map(|items| {
                items
                    .iter()
                    .all(|item| item.key.trim().is_empty() || item.value.trim().is_empty())
            })
            .unwrap_or(true)
        && request
            .formats
            .as_ref()
            .map(|items| items.iter().all(|item| item.trim().is_empty()))
            .unwrap_or(true)
        && active_kinds(request.asset_kinds.as_ref()).is_none()
        && active_kinds(request.exclude_asset_kinds.as_ref()).is_none()
        && request.min_rating.is_none()
        && field_values::normalize_facet_filters(request.facet_filters.clone()).is_none()
    {
        return Ok(SearchResponse {
            query: request.query,
            results: Vec::new(),
        });
    }

    let repositories = state.load_repository_records()?;
    let kinds = AssetKinds::load(state);
    let mut results = Vec::new();

    for repo in repositories {
        if let Some(filter_repo_id) = &request.repo_id {
            if &repo.summary.repo_id != filter_repo_id {
                continue;
            }
        }
        let connection = state.open_repository_connection(
            &repo.summary.repo_id,
            &repo.summary.path,
            &repo.backend_record,
        )?;
        let mut repo_results = search_repository_assets(
            &connection,
            &repo.summary,
            &normalized_query,
            &request,
            &kinds,
        )
        .map_err(db_error)?;
        apply_custom_covers(state, &connection, &repo, &mut repo_results)?;
        results.extend(repo_results);
    }

    Ok(SearchResponse {
        query: request.query,
        results,
    })
}

/// 有自定义缩略图的命中换成自定义的那张。路径分批查，不撞 SQLite 的参数个数上限。
fn apply_custom_covers(
    state: &RepositoryState,
    connection: &Connection,
    repo: &RepositoryRecord,
    hits: &mut [SearchHit],
) -> Result<(), String> {
    const BATCH: usize = 400;
    let thumbnail_root = state.repository_thumbnail_root(repo)?;
    for batch in hits.chunks_mut(BATCH) {
        let entries = batch
            .iter()
            .map(|hit| (hit.path.clone(), "file".to_string()))
            .collect::<Vec<_>>();
        let custom = normalize_entry_thumbnail_map(
            connection,
            repo,
            &thumbnail_root,
            load_entry_thumbnail_map_for_paths(connection, &repo.summary.repo_id, &entries)
                .map_err(db_error)?,
        )?;
        for (hit, entry) in batch.iter_mut().zip(&entries) {
            if let Some(thumbnail) = custom.get(entry) {
                hit.thumbnail_path = Some(thumbnail.path.clone());
            }
        }
    }
    Ok(())
}

pub(super) fn update_asset_metadata(
    state: &RepositoryState,
    request: MetadataUpdateRequest,
) -> Result<MetadataUpdateResponse, String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(&request.repo_id)?;
    let mut connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let current_version: i64 = connection
        .query_row(
            "SELECT version FROM assets WHERE repo_id = ?1 AND asset_id = ?2",
            params![request.repo_id, request.asset_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?
        .ok_or_else(|| format!("asset not found: {}", request.asset_id))?;

    if current_version != request.expected_version {
        let asset = load_asset_detail_from_connection(
            &connection,
            &request.repo_id,
            &request.asset_id,
            &AssetKinds::load(state),
        )
        .map_err(db_error)?;
        return Ok(MetadataUpdateResponse {
            outcome: "conflict".to_string(),
            asset,
        });
    }

    let source = request.source.unwrap_or_else(|| "desktop".to_string());
    revision::change_metadata(
        state,
        &repo,
        &mut connection,
        &request.asset_id,
        &source,
        |tx| {
            update_metadata_for_asset_in_transaction(
                tx,
                &request.repo_id,
                &request.asset_id,
                &request.metadata,
                &source,
            )
            .map_err(db_error)
        },
    )?;
    let asset = state.load_asset_detail(&request.repo_id, &request.asset_id)?;

    Ok(MetadataUpdateResponse {
        outcome: "success".to_string(),
        asset,
    })
}

impl RepositoryState {
    fn prepare_entry_playback_source_internal(
        &self,
        request: EntryPlaybackRequest,
        mut emit: Option<&mut dyn FnMut(EntryPlaybackProgressEvent) -> Result<(), String>>,
    ) -> Result<EntryPlaybackSourceResponse, String> {
        self.ensure_initialized()?;

        let repo = self.load_repository_record(&request.repo_id)?;
        let entry_path = normalize_entry_path(&request.path)?;
        emit_entry_playback_progress(
            &mut emit,
            "resolve",
            &request.repo_id,
            &entry_path,
            8,
            "解析媒体条目",
            false,
            None,
            None,
        )?;
        let connection = self.open_repository_connection(
            &repo.summary.repo_id,
            &repo.summary.path,
            &repo.backend_record,
        )?;
        let asset_map = load_asset_path_map(&connection, &request.repo_id).map_err(db_error)?;

        if let Some(asset) = asset_map.get(&entry_path) {
            if !asset.is_virtual {
                emit_entry_playback_progress(
                    &mut emit,
                    "preview",
                    &request.repo_id,
                    &entry_path,
                    82,
                    "准备本地预览源",
                    false,
                    Some(true),
                    None,
                )?;
                let preview = self.prepare_preview_file_source(FileReadRequest {
                    repo_id: request.repo_id.clone(),
                    path: entry_path.clone(),
                })?;
                let response = EntryPlaybackSourceResponse {
                    repo_id: request.repo_id,
                    path: entry_path,
                    media_type: preview.media_type,
                    source_url: None,
                    local_path: asset.local_absolute_path.clone(),
                    temp_file_path: None,
                    lyric_path: None,
                    word_lyric_path: None,
                    expires_at: None,
                    size_bytes: Some(preview.size_bytes),
                    modified_at: preview.modified_at,
                };
                emit_entry_playback_progress(
                    &mut emit,
                    "ready",
                    &response.repo_id,
                    &response.path,
                    100,
                    "播放源已就绪",
                    false,
                    Some(true),
                    None,
                )?;
                return Ok(response);
            }

            let metadata = load_metadata_map(&connection, &asset.asset_id).map_err(db_error)?;
            let source_payload = asset
                .source_payload
                .clone()
                .or_else(|| metadata.get("sourcePayload").cloned())
                .unwrap_or_else(|| serde_json::json!({}));
            let response = self.prepare_virtual_entry_playback_source(
                &repo,
                request.repo_id.clone(),
                entry_path.clone(),
                source_payload,
                &metadata,
                emit,
            )?;
            // 和本地预览源一样，播放源准备好了才记访问：来源下载失败（登录失效、网络错误）不进「最近使用」。
            record_entry_access_in_connection(&connection, &request.repo_id, &entry_path)
                .map_err(db_error)?;
            return Ok(response);
        }

        emit_entry_playback_progress(
            &mut emit,
            "resolve",
            &request.repo_id,
            &entry_path,
            18,
            "从来源补取媒体信息",
            true,
            None,
            None,
        )?;
        let repo_root = PathBuf::from(&repo.summary.path);
        let entry = stat_backend_entry(&self.root, &repo, &repo_root, &entry_path)?;
        if !entry.is_virtual {
            return Err(format!("asset not found: {entry_path}"));
        }
        let metadata = BTreeMap::new();
        let source_payload = entry
            .source_payload
            .unwrap_or_else(|| serde_json::json!({}));
        self.prepare_virtual_entry_playback_source(
            &repo,
            request.repo_id,
            entry_path,
            source_payload,
            &metadata,
            emit,
        )
    }

    fn prepare_virtual_entry_playback_source(
        &self,
        repo: &RepositoryRecord,
        repo_id: String,
        entry_path: String,
        source_payload: serde_json::Value,
        metadata: &BTreeMap<String, serde_json::Value>,
        mut emit: Option<&mut dyn FnMut(EntryPlaybackProgressEvent) -> Result<(), String>>,
    ) -> Result<EntryPlaybackSourceResponse, String> {
        let song_id = source_payload
            .get("songId")
            .or_else(|| metadata.get("songId"))
            .and_then(serde_json::Value::as_i64)
            .or_else(|| {
                source_payload
                    .get("songId")
                    .or_else(|| metadata.get("songId"))
                    .and_then(serde_json::Value::as_str)
                    .and_then(|value| value.parse::<i64>().ok())
            })
            .ok_or_else(|| "virtual entry is missing songId".to_string())?;
        emit_entry_playback_progress(
            &mut emit,
            "download",
            &repo_id,
            &entry_path,
            28,
            "下载临时音频",
            true,
            None,
            None,
        )?;
        let managed_cache_root = match repo.summary.local_cache.as_ref() {
            Some(cache) if cache.status == "ready" => cache.path.clone(),
            Some(cache) if cache.required => {
                return Err("来源资源库缓存目录不可用，请在插件设置中重新指定".to_string())
            }
            _ => None,
        };
        let mut payload = source_payload.as_object().cloned().unwrap_or_default();
        payload.retain(|key, _| {
            let normalized = key.to_ascii_lowercase();
            !normalized.contains("cookie")
                && !normalized.contains("password")
                && !normalized.contains("secret")
                && normalized != "token"
        });
        payload.insert("songId".to_string(), serde_json::json!(song_id));
        payload.insert("repoId".to_string(), serde_json::json!(repo_id));
        payload.insert("entryPath".to_string(), serde_json::json!(entry_path));
        payload.insert("config".to_string(), repo.backend_record.config.clone());
        if let Some(path) = managed_cache_root {
            payload.insert("managedCacheRoot".to_string(), serde_json::json!(path));
        }
        let response = call_source_prepare_entry_playback(
            &self.root,
            &repo.backend_record.plugin_id,
            serde_json::Value::Object(payload),
        )?;
        let cached = response.get("cached").and_then(serde_json::Value::as_bool);
        emit_entry_playback_progress(
            &mut emit,
            "preview",
            &repo_id,
            &entry_path,
            88,
            if cached == Some(true) {
                "使用已缓存音频"
            } else {
                "下载完成，准备预览源"
            },
            false,
            cached,
            None,
        )?;
        let media_type = response
            .get("mediaType")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("audio/mpeg")
            .to_string();
        let playback = EntryPlaybackSourceResponse {
            repo_id,
            path: entry_path,
            media_type,
            source_url: response
                .get("sourceUrl")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            local_path: response
                .get("localPath")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            temp_file_path: response
                .get("tempFilePath")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            lyric_path: response
                .get("lyricPath")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            word_lyric_path: response
                .get("wordLyricPath")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            expires_at: response
                .get("expiresAt")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            size_bytes: response
                .get("sizeBytes")
                .and_then(serde_json::Value::as_i64),
            modified_at: response
                .get("modifiedAt")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
        };
        emit_entry_playback_progress(
            &mut emit,
            "ready",
            &playback.repo_id,
            &playback.path,
            100,
            "播放源已就绪",
            false,
            cached,
            None,
        )?;
        Ok(playback)
    }
}

fn record_entry_access_in_connection(
    connection: &Connection,
    repo_id: &str,
    entry_path: &str,
) -> Result<String, rusqlite::Error> {
    let recorded_at = now_rfc3339();
    connection.execute(
        r#"
        UPDATE assets
        SET last_accessed_at = ?3
        WHERE repo_id = ?1 AND path = ?2 AND status != 'deleted'
        "#,
        params![repo_id, entry_path, recorded_at],
    )?;
    connection.execute(
        r#"
        UPDATE assets
        SET last_accessed_at = NULL
        WHERE repo_id = ?1
          AND asset_id NOT IN (
            SELECT asset_id
            FROM assets
            WHERE repo_id = ?1 AND last_accessed_at IS NOT NULL
            ORDER BY last_accessed_at DESC, path COLLATE NOCASE
            LIMIT ?2
          )
          AND last_accessed_at IS NOT NULL
        "#,
        params![repo_id, MAX_RECENT_ACCESS_ENTRIES],
    )?;
    Ok(recorded_at)
}
