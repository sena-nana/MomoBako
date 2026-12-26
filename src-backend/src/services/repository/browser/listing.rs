//! 目录缓存快照、网易云目录分页与文件浏览、仓库目录树的读取。

use super::ordering::{sort_by_path, sort_directory_entries, DirectorySort, MetadataValues};
use super::*;

pub(super) const NETEASE_DIRECTORY_CACHE_TTL_SECS: i64 = 24 * 60 * 60;

pub(super) fn local_repository_cache_snapshot(
    connection: &Connection,
    repo_id: &str,
    refreshing: bool,
) -> Result<RepositoryStructureCacheSnapshot, String> {
    let has_cache = has_directory_cache(connection, repo_id).map_err(db_error)?;
    let indexed_at = latest_directory_indexed_at(connection, repo_id).map_err(db_error)?;
    Ok(RepositoryStructureCacheSnapshot {
        cache_state: if !has_cache {
            RepositoryStructureCacheState::Warming
        } else if refreshing {
            RepositoryStructureCacheState::Refreshing
        } else {
            RepositoryStructureCacheState::Ready
        },
        indexed_at,
    })
}

pub(super) fn build_tree_from_directory_records(
    records: Vec<DirectoryRecord>,
    direct_file_counts: &BTreeMap<String, usize>,
) -> Vec<FileTreeNode> {
    let mut grouped = BTreeMap::<String, Vec<DirectoryRecord>>::new();
    for record in records.into_iter().filter(|record| !record.path.is_empty()) {
        grouped
            .entry(record.parent_path.clone())
            .or_default()
            .push(record);
    }

    fn build_nodes(
        parent_path: &str,
        grouped: &mut BTreeMap<String, Vec<DirectoryRecord>>,
        direct_file_counts: &BTreeMap<String, usize>,
    ) -> Vec<FileTreeNode> {
        let mut children = grouped.remove(parent_path).unwrap_or_default();
        children.sort_by(|left, right| left.name.to_lowercase().cmp(&right.name.to_lowercase()));
        children
            .into_iter()
            .map(|record| FileTreeNode {
                path: record.path.clone(),
                label: record.name.clone(),
                file_count: direct_file_counts.get(&record.path).copied().unwrap_or(0),
                children: build_nodes(&record.path, grouped, direct_file_counts),
            })
            .collect()
    }

    build_nodes("", &mut grouped, direct_file_counts)
}

/// 从目录缓存拼出文件夹树，当成一件的文件夹不在里面。
fn cached_tree(
    connection: &Connection,
    repo_id: &str,
    whole: &WholeFolders,
) -> Result<Vec<FileTreeNode>, rusqlite::Error> {
    let mut file_counts = load_direct_file_counts_by_parent(connection, repo_id)?;
    let mut records = load_directory_records(connection, repo_id)?;
    whole.trim_tree(&mut records, &mut file_counts);
    Ok(build_tree_from_directory_records(records, &file_counts))
}

pub(super) fn load_cached_directory_entries(
    connection: &Connection,
    repo_id: &str,
    current_path: &str,
) -> Result<Vec<FileSystemEntry>, String> {
    let directory_entries = load_directory_records_for_parent(connection, repo_id, current_path)
        .map_err(db_error)?
        .into_iter()
        .map(|record| FileSystemEntry {
            path: record.path,
            name: record.name,
            kind: FileSystemEntryKind::Directory,
            extension: None,
            size_bytes: None,
            modified_at: Some(record.updated_at),
            is_virtual: false,
            provider_id: None,
            provider_item_id: None,
            source_payload: None,
            local_absolute_path: None,
            status: None,
            shared_asset_id: None,
            tags: None,
            thumbnail_local_absolute_path: None,
        })
        .collect::<Vec<_>>();

    let mut stmt = connection
        .prepare(
            r#"
        SELECT
          path,
          filename,
          extension,
          size_bytes,
          modified_at,
          is_virtual,
          provider_id,
          provider_item_id,
          source_payload_json,
          local_absolute_path
        FROM assets
        WHERE repo_id = ?1
          AND status != 'deleted'
          AND (
            (?2 = '' AND INSTR(path, '/') = 0)
            OR (?2 != '' AND path LIKE (?2 || '/%') AND SUBSTR(path, LENGTH(?2) + 2) NOT LIKE '%/%')
          )
        ORDER BY filename COLLATE NOCASE
        "#,
        )
        .map_err(db_error)?;
    let file_entries = stmt
        .query_map(params![repo_id, current_path], |row| {
            Ok(FileSystemEntry {
                path: row.get(0)?,
                name: row.get(1)?,
                kind: FileSystemEntryKind::File,
                extension: row.get(2)?,
                size_bytes: row.get(3)?,
                modified_at: row.get(4)?,
                is_virtual: row.get::<_, i64>(5)? != 0,
                provider_id: row.get(6)?,
                provider_item_id: row.get(7)?,
                source_payload: parse_json_column_nullable(row.get::<_, Option<String>>(8)?)?,
                local_absolute_path: row.get(9)?,
                status: None,
                shared_asset_id: None,
                tags: None,
                thumbnail_local_absolute_path: None,
            })
        })
        .map_err(db_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_error)?;

    let mut entries = directory_entries;
    entries.extend(file_entries);
    Ok(entries)
}

pub(super) fn paginate_listed_entries(
    entries: Vec<FileSystemEntry>,
    offset: usize,
    limit: Option<usize>,
) -> (Vec<FileSystemEntry>, usize, usize, Option<usize>, bool) {
    let total_entries = entries.len();
    let start = offset.min(total_entries);
    let limit = limit.unwrap_or(total_entries.saturating_sub(start));
    let paged_entries = entries
        .into_iter()
        .skip(start)
        .take(limit)
        .collect::<Vec<_>>();
    let loaded_count = start.saturating_add(paged_entries.len()).min(total_entries);
    let has_more = loaded_count < total_entries;
    let next_offset = has_more.then_some(loaded_count);
    (
        paged_entries,
        total_entries,
        loaded_count,
        next_offset,
        has_more,
    )
}

pub(super) fn netease_cache_fresh(record: &NeteaseDirectoryCacheRecord) -> bool {
    let Ok(refreshed_at) = OffsetDateTime::parse(&record.refreshed_at, &Rfc3339) else {
        return false;
    };
    let age = OffsetDateTime::now_utc() - refreshed_at;
    age.whole_seconds() <= NETEASE_DIRECTORY_CACHE_TTL_SECS
}

/// 将分页返回的网易云歌曲水合为资产，并仅补齐 Parser 默认元数据。
pub(in super::super) fn mirror_netease_entries_to_assets(
    tx: &Transaction<'_>,
    repo_id: &str,
    entries: &[FileSystemEntry],
    synced_at: &str,
    source_metadata_keys: &[String],
    plugin_defaults_by_path: &BTreeMap<String, BTreeMap<String, serde_json::Value>>,
) -> Result<(), rusqlite::Error> {
    for entry in entries {
        if !matches!(entry.kind, FileSystemEntryKind::File) {
            continue;
        }
        if entry.provider_id.as_deref() != Some(NETEASE_CLOUD_MUSIC_PROVIDER_ID) {
            continue;
        }
        let asset_id = asset_id_for_path(repo_id, &entry.path);
        let extension = entry.extension.clone().unwrap_or_else(|| "mp3".to_string());
        let modified_at = entry
            .modified_at
            .clone()
            .unwrap_or_else(|| synced_at.to_string());
        tx.execute(
            r#"
            INSERT INTO assets (
              asset_id, repo_id, path, filename, extension, size_bytes,
              created_at, modified_at, hash, status, version, updated_at, thumbnail_path,
              is_virtual, provider_id, provider_item_id, source_payload_json, local_absolute_path
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, 'synced', 1, ?9, NULL, ?10, ?11, ?12, ?13, ?14)
            ON CONFLICT(repo_id, path)
            DO UPDATE SET
              filename = excluded.filename,
              extension = excluded.extension,
              size_bytes = excluded.size_bytes,
              modified_at = excluded.modified_at,
              status = 'synced',
              updated_at = excluded.updated_at,
              is_virtual = excluded.is_virtual,
              provider_id = excluded.provider_id,
              provider_item_id = excluded.provider_item_id,
              source_payload_json = excluded.source_payload_json,
              local_absolute_path = excluded.local_absolute_path
            "#,
            params![
                asset_id,
                repo_id,
                entry.path,
                entry.name,
                extension,
                entry.size_bytes.unwrap_or(0),
                synced_at,
                modified_at,
                synced_at,
                if entry.is_virtual { 1 } else { 0 },
                entry.provider_id,
                entry.provider_item_id,
                entry.source_payload.as_ref().map(|value| value.to_string()),
                entry.local_absolute_path
            ],
        )?;
        ensure_default_metadata(
            tx,
            &asset_id,
            &entry.path,
            &entry.name,
            &extension,
            synced_at,
            Some(&modified_at),
            &[],
            plugin_defaults_by_path.get(&entry.path),
            false,
        )?;
        sync_mirrored_source_metadata(
            tx,
            &asset_id,
            entry.source_payload.as_ref(),
            source_metadata_keys,
        )?;
    }
    Ok(())
}

pub(super) fn load_netease_directory_page(
    state: &RepositoryState,
    connection: &mut Connection,
    repo: &RepositoryRecord,
    repo_root: &Path,
    directory_path: &str,
    offset: usize,
    limit: usize,
) -> Result<DirectoryPageResult, String> {
    let cache_record =
        load_netease_directory_cache(connection, &repo.summary.repo_id, directory_path)
            .map_err(db_error)?;
    let cache_entries = load_netease_directory_entries_page(
        connection,
        &repo.summary.repo_id,
        directory_path,
        offset,
        limit,
    )
    .map_err(db_error)?;
    let cache_fresh = cache_record.as_ref().is_some_and(netease_cache_fresh);
    let has_full_page = if let Some(record) = &cache_record {
        if offset >= record.total_entries {
            true
        } else {
            cache_entries.len() == limit.min(record.total_entries.saturating_sub(offset))
        }
    } else {
        false
    };
    if cache_fresh && has_full_page {
        let cached_entries = cache_entries
            .iter()
            .map(|(_, entry)| entry.clone())
            .collect::<Vec<_>>();
        let source_metadata_keys =
            source_metadata_mirror_keys(&state.root, &repo.backend_record.plugin_id);
        let tx = connection.transaction().map_err(db_error)?;
        mirror_netease_entries_to_assets(
            &tx,
            &repo.summary.repo_id,
            &cached_entries,
            &now_rfc3339(),
            &source_metadata_keys,
            &BTreeMap::new(),
        )
        .map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        return Ok(DirectoryPageResult {
            entries: cached_entries,
            total_entries: cache_record.map(|record| record.total_entries).unwrap_or(0),
        });
    }

    if !cache_fresh {
        clear_netease_directory_cache_for_directory(
            connection,
            &repo.summary.repo_id,
            directory_path,
        )
        .map_err(db_error)?;
    }

    let page = list_backend_directory_entries_page(
        &state.root,
        repo,
        repo_root,
        directory_path,
        offset,
        limit,
    )?;
    let source_metadata_keys =
        source_metadata_mirror_keys(&state.root, &repo.backend_record.plugin_id);
    let page_asset_ids = page
        .entries
        .iter()
        .filter(|entry| matches!(entry.kind, FileSystemEntryKind::File))
        .map(|entry| asset_id_for_path(&repo.summary.repo_id, &entry.path))
        .collect::<Vec<_>>();
    let existing_metadata_by_asset_id =
        load_metadata_maps_for_assets(connection, &page_asset_ids).map_err(db_error)?;
    let existing_metadata_by_path = page
        .entries
        .iter()
        .filter_map(|entry| {
            existing_metadata_by_asset_id
                .get(&asset_id_for_path(&repo.summary.repo_id, &entry.path))
                .cloned()
                .map(|metadata| (entry.path.clone(), metadata))
        })
        .collect::<BTreeMap<_, _>>();
    let plugin_defaults_by_path = metadata_defaults_for_file_system_entries(
        &state.root,
        &page.entries,
        &existing_metadata_by_path,
        &source_metadata_keys,
    )?;
    let refreshed_at = now_rfc3339();
    let tx = connection.transaction().map_err(db_error)?;
    replace_netease_directory_cache_page(
        &tx,
        &repo.summary.repo_id,
        directory_path,
        offset,
        &page.entries,
        page.total_entries,
        &refreshed_at,
    )
    .map_err(db_error)?;
    mirror_netease_entries_to_assets(
        &tx,
        &repo.summary.repo_id,
        &page.entries,
        &refreshed_at,
        &source_metadata_keys,
        &plugin_defaults_by_path,
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok(page)
}

pub(in super::super) fn load_file_browser(
    state: &RepositoryState,
    request: FileBrowserRequest,
) -> Result<FileBrowserSnapshot, String> {
    state.ensure_initialized()?;

    let repo = state.load_repository_record(&request.repo_id)?;
    let repo_root = PathBuf::from(&repo.summary.path);
    let mut connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let thumbnail_root = state.repository_thumbnail_root(&repo)?;
    let special_location = normalize_special_location(request.special_location.as_deref())?;
    let source_trash_supported = if special_location.as_deref() == Some("trash")
        && !repository_supports_local_root_access(&repo)
    {
        repository_has_source_trash_entries(&connection, &request.repo_id).map_err(db_error)?
    } else {
        false
    };
    if special_location.is_some()
        && !repository_supports_local_root_access(&repo)
        && !source_trash_supported
    {
        return Err(format!(
            "trash browser is only supported for repositories with local root access, got: {}",
            repo.summary.backend.plugin_id
        ));
    }
    let current_path =
        normalize_directory_path(request.directory_path.as_deref().unwrap_or_default())?;
    let cache_snapshot = if repository_supports_local_root_access(&repo) {
        let snapshot = local_repository_cache_snapshot(
            &connection,
            &request.repo_id,
            state.repository_structure_refresh_in_progress(&request.repo_id),
        )?;
        if matches!(snapshot.cache_state, RepositoryStructureCacheState::Warming) {
            state.queue_repository_structure_refresh(request.repo_id.clone(), "cache-miss");
        }
        snapshot
    } else {
        RepositoryStructureCacheSnapshot {
            cache_state: RepositoryStructureCacheState::Ready,
            indexed_at: None,
        }
    };
    let kinds = AssetKinds::load(state);
    let whole = WholeFolders::load(&connection, &request.repo_id, &kinds).map_err(db_error)?;
    let tree = if special_location.is_some() {
        None
    } else if request.include_tree.unwrap_or(true) {
        Some(if repository_supports_local_root_access(&repo) {
            cached_tree(&connection, &request.repo_id, &whole).map_err(db_error)?
        } else {
            list_backend_tree(&state.root, &repo, &repo_root)?
        })
    } else {
        None
    };
    let sort = request
        .sort
        .as_ref()
        .map(DirectorySort::parse)
        .transpose()?;
    let sort_values = match &sort {
        Some(sort) => sort.load_values(&connection, &request.repo_id)?,
        None => MetadataValues::default(),
    };
    let mut applied_sort = request.sort.clone();
    let offset = request.offset.unwrap_or(0);
    let limit = request.limit.filter(|value| *value > 0);
    let (raw_entries, total_entries, loaded_count, next_offset, has_more) = if special_location
        .as_deref()
        == Some("trash")
    {
        let asset_map = normalize_asset_thumbnail_map(
            &connection,
            &repo,
            &thumbnail_root,
            load_asset_path_map(&connection, &request.repo_id).map_err(db_error)?,
        )?;
        let thumbnail_map = normalize_entry_thumbnail_map(
            &connection,
            &repo,
            &thumbnail_root,
            load_entry_thumbnail_map(&connection, &request.repo_id).map_err(db_error)?,
        )?;
        let entries = if repository_supports_local_root_access(&repo) {
            list_trash_directory_entries(&repo_root, &current_path, &asset_map, &thumbnail_map)?
        } else {
            let source_entries =
                load_source_trash_entries(&connection, &request.repo_id).map_err(db_error)?;
            list_source_trash_directory_entries(
                &current_path,
                &source_entries,
                &asset_map,
                &thumbnail_map,
            )
        };
        let mut entries = entries;
        sort_directory_entries(&mut entries, sort.as_ref(), &sort_values);
        let (entries, total_entries, loaded_count, next_offset, has_more) =
            paginate_file_browser_entries(entries, offset, limit);
        (entries, total_entries, loaded_count, next_offset, has_more)
    } else {
        let (mut listed_entries, total_entries, loaded_count, next_offset, has_more) =
            if repository_supports_local_root_access(&repo) {
                let mut entries =
                    load_cached_directory_entries(&connection, &request.repo_id, &current_path)?;
                whole
                    .fold_directories(&connection, &request.repo_id, &mut entries)
                    .map_err(db_error)?;
                match &sort {
                    Some(_) => sort_directory_entries(&mut entries, sort.as_ref(), &sort_values),
                    // 先排整个目录再分页，各页才接得上。
                    None => sort_by_path(&mut entries),
                }
                paginate_listed_entries(entries, offset, limit)
            } else if repo.backend_record.plugin_id == NETEASE_CLOUD_MUSIC_PLUGIN_ID
                && limit.is_some()
            {
                if sort.is_some() {
                    eprintln!(
                        "源插件分页的目录按来源顺序返回，忽略排序：{}",
                        request.repo_id
                    );
                    applied_sort = None;
                }
                let page = load_netease_directory_page(
                    state,
                    &mut connection,
                    &repo,
                    &repo_root,
                    &current_path,
                    offset,
                    limit.unwrap_or_default(),
                )?;
                let loaded_count = offset
                    .saturating_add(page.entries.len())
                    .min(page.total_entries);
                let has_more = loaded_count < page.total_entries;
                (
                    page.entries,
                    page.total_entries,
                    loaded_count,
                    has_more.then_some(loaded_count),
                    has_more,
                )
            } else {
                let mut entries = backend_adapter(&state.root, &repo).list_directory_entries(
                    &repo_root,
                    &current_path,
                    &repo.backend_record.config,
                )?;
                match &sort {
                    Some(_) => sort_directory_entries(&mut entries, sort.as_ref(), &sort_values),
                    // 先排整个目录再分页，各页才接得上。
                    None => sort_by_path(&mut entries),
                }
                paginate_listed_entries(entries, offset, limit)
            };
        if applied_sort.is_none() {
            sort_by_path(&mut listed_entries);
        }
        let entry_paths = listed_entries
            .iter()
            .map(|entry| entry.path.clone())
            .collect::<Vec<_>>();
        let entry_thumbnail_keys = listed_entries
            .iter()
            .map(|entry| {
                let kind = match entry.kind {
                    FileSystemEntryKind::Directory => "directory".to_string(),
                    FileSystemEntryKind::File => "file".to_string(),
                };
                (entry.path.clone(), kind)
            })
            .collect::<Vec<_>>();
        let directory_paths = listed_entries
            .iter()
            .filter(|entry| matches!(entry.kind, FileSystemEntryKind::Directory))
            .map(|entry| entry.path.clone())
            .collect::<Vec<_>>();
        let asset_map = normalize_asset_thumbnail_map(
            &connection,
            &repo,
            &thumbnail_root,
            load_asset_path_map_for_paths(&connection, &request.repo_id, &entry_paths)
                .map_err(db_error)?,
        )?;
        let thumbnail_map = normalize_entry_thumbnail_map(
            &connection,
            &repo,
            &thumbnail_root,
            load_entry_thumbnail_map_for_paths(
                &connection,
                &request.repo_id,
                &entry_thumbnail_keys,
            )
            .map_err(db_error)?,
        )?;
        let folder_metadata =
            load_folder_metadata_map_for_paths(&connection, &request.repo_id, &directory_paths)
                .map_err(db_error)?;
        (
            map_file_browser_entries(listed_entries, &asset_map, &thumbnail_map, &folder_metadata),
            total_entries,
            loaded_count,
            next_offset,
            has_more,
        )
    };
    let mut entries = attach_browser_entry_metadata(&connection, &request.repo_id, raw_entries)
        .map_err(db_error)?;
    attach_thumbnail_sizes(&mut entries);
    kinds.attach(&mut entries);
    if special_location.is_none() {
        whole
            .mark_entries(&connection, &request.repo_id, &current_path, &mut entries)
            .map_err(db_error)?;
        if offset == 0 && !has_more {
            kinds.attach_groups(&mut entries);
        } else {
            kinds
                .attach_directory_groups(
                    &connection,
                    &request.repo_id,
                    &current_path,
                    &whole,
                    &mut entries,
                )
                .map_err(db_error)?;
        }
        kinds
            .attach_library_gaps(&connection, &request.repo_id, &mut entries)
            .map_err(db_error)?;
    }

    Ok(FileBrowserSnapshot {
        repo_id: request.repo_id,
        root_path: repo.summary.path,
        backend_plugin_id: repo.backend_record.plugin_id.clone(),
        backend_kind: repo.summary.backend.kind,
        cache_state: cache_snapshot.cache_state,
        indexed_at: cache_snapshot.indexed_at,
        current_path,
        total_entries,
        loaded_count,
        next_offset,
        has_more,
        sort: applied_sort,
        special_location,
        tree,
        entries,
    })
}

pub(in super::super) fn load_repository_tree(
    state: &RepositoryState,
    repo_id: &str,
) -> Result<RepositoryTreeSnapshot, String> {
    state.ensure_initialized()?;

    let repo = state.load_repository_record(repo_id)?;
    let repo_root = PathBuf::from(&repo.summary.path);
    let connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let cache_snapshot = if repository_supports_local_root_access(&repo) {
        let snapshot = local_repository_cache_snapshot(
            &connection,
            repo_id,
            state.repository_structure_refresh_in_progress(repo_id),
        )?;
        if matches!(snapshot.cache_state, RepositoryStructureCacheState::Warming) {
            state.queue_repository_structure_refresh(repo_id.to_string(), "cache-miss");
        }
        snapshot
    } else {
        RepositoryStructureCacheSnapshot {
            cache_state: RepositoryStructureCacheState::Ready,
            indexed_at: None,
        }
    };
    let tree = if repository_supports_local_root_access(&repo) {
        let whole =
            WholeFolders::load(&connection, repo_id, &AssetKinds::load(state)).map_err(db_error)?;
        cached_tree(&connection, repo_id, &whole).map_err(db_error)?
    } else {
        list_backend_tree(&state.root, &repo, &repo_root)?
    };

    Ok(RepositoryTreeSnapshot {
        repo_id: repo.summary.repo_id.clone(),
        root_path: repo.summary.path.clone(),
        backend_plugin_id: repo.backend_record.plugin_id.clone(),
        backend_kind: repo.summary.backend.kind.clone(),
        cache_state: cache_snapshot.cache_state,
        indexed_at: cache_snapshot.indexed_at,
        tree,
    })
}
