//! Smart-folder tree management and query workflows.

use super::*;

pub(super) fn list_smart_folders(
    state: &RepositoryState,
    repo_id: &str,
) -> Result<Vec<SmartFolderTreeNode>, String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(repo_id)?;
    let connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let folders = load_smart_folders(&connection, repo_id).map_err(db_error)?;
    Ok(build_smart_folder_tree(folders))
}

pub(super) fn create_smart_folder(
    state: &RepositoryState,
    request: SmartFolderMutationRequest,
) -> Result<SmartFolderMutationResponse, String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(&request.repo_id)?;
    let mut connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let tx = connection.transaction().map_err(db_error)?;
    let name = validate_smart_folder_name(&request.name)?;
    validate_smart_folder_parent(&tx, &request.repo_id, request.parent_id.as_deref(), None)
        .map_err(db_error)?;
    let smart_folder_id = request
        .smart_folder_id
        .as_deref()
        .map(validate_smart_folder_id)
        .transpose()?
        .unwrap_or_else(|| {
            smart_folder_id_for(&request.repo_id, request.parent_id.as_deref(), &name)
        });
    let now = now_rfc3339();
    let sort_order =
        next_smart_folder_sort_order(&tx, &request.repo_id, request.parent_id.as_deref())
            .map_err(db_error)?;
    save_smart_folder(
        &tx,
        &SmartFolder {
            smart_folder_id: smart_folder_id.clone(),
            repo_id: request.repo_id.clone(),
            parent_id: normalized_optional_id(request.parent_id.as_deref()),
            name,
            query: request.query,
            inherits: request.inherits,
            detached_by_upgrade: false,
            sort_order,
            created_at: now.clone(),
            updated_at: now,
        },
    )
    .map_err(db_error)?;
    let snapshot =
        load_source_repository_state_snapshot(&tx, &request.repo_id).map_err(db_error)?;
    let _ = write_backend_repository_state(
        &state.root,
        &repo,
        Path::new(&repo.summary.path),
        &snapshot,
    )?;
    tx.commit().map_err(db_error)?;
    let folders = load_smart_folders(&connection, &request.repo_id).map_err(db_error)?;
    let smart_folder = folders
        .iter()
        .find(|folder| folder.smart_folder_id == smart_folder_id)
        .cloned();
    Ok(SmartFolderMutationResponse {
        smart_folders: build_smart_folder_tree(folders),
        smart_folder,
    })
}

pub(super) fn update_smart_folder(
    state: &RepositoryState,
    request: SmartFolderUpdateRequest,
) -> Result<SmartFolderMutationResponse, String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(&request.repo_id)?;
    let mut connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let tx = connection.transaction().map_err(db_error)?;
    let smart_folder_id = validate_smart_folder_id(&request.smart_folder_id)?;
    let name = validate_smart_folder_name(&request.name)?;
    let existing = load_smart_folder(&tx, &request.repo_id, &smart_folder_id)
        .map_err(db_error)?
        .ok_or_else(|| format!("smart folder not found: {smart_folder_id}"))?;
    validate_smart_folder_parent(
        &tx,
        &request.repo_id,
        request.parent_id.as_deref(),
        Some(&smart_folder_id),
    )
    .map_err(db_error)?;
    let sort_order = if normalized_optional_id(request.parent_id.as_deref()) == existing.parent_id {
        existing.sort_order
    } else {
        next_smart_folder_sort_order(&tx, &request.repo_id, request.parent_id.as_deref())
            .map_err(db_error)?
    };
    // 用户存过一次，条件就是看过的了，不再提示要不要改成继承。
    save_smart_folder(
        &tx,
        &SmartFolder {
            parent_id: normalized_optional_id(request.parent_id.as_deref()),
            name,
            query: request.query,
            inherits: request.inherits,
            detached_by_upgrade: false,
            sort_order,
            updated_at: now_rfc3339(),
            ..existing
        },
    )
    .map_err(db_error)?;
    let snapshot =
        load_source_repository_state_snapshot(&tx, &request.repo_id).map_err(db_error)?;
    let _ = write_backend_repository_state(
        &state.root,
        &repo,
        Path::new(&repo.summary.path),
        &snapshot,
    )?;
    tx.commit().map_err(db_error)?;
    let folders = load_smart_folders(&connection, &request.repo_id).map_err(db_error)?;
    let smart_folder = folders
        .iter()
        .find(|folder| folder.smart_folder_id == smart_folder_id)
        .cloned();
    Ok(SmartFolderMutationResponse {
        smart_folders: build_smart_folder_tree(folders),
        smart_folder,
    })
}

pub(super) fn delete_smart_folder(
    state: &RepositoryState,
    repo_id: &str,
    smart_folder_id: &str,
) -> Result<SmartFolderMutationResponse, String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(repo_id)?;
    let mut connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let tx = connection.transaction().map_err(db_error)?;
    let smart_folder_id = validate_smart_folder_id(smart_folder_id)?;
    load_smart_folder(&tx, repo_id, &smart_folder_id)
        .map_err(db_error)?
        .ok_or_else(|| format!("smart folder not found: {smart_folder_id}"))?;
    tx.execute(
        r#"
            WITH RECURSIVE deleting(id) AS (
              SELECT smart_folder_id
              FROM smart_folders
              WHERE repo_id = ?1 AND smart_folder_id = ?2
              UNION ALL
              SELECT child.smart_folder_id
              FROM smart_folders child
              INNER JOIN deleting ON child.parent_id = deleting.id
              WHERE child.repo_id = ?1
            )
            DELETE FROM smart_folders
            WHERE repo_id = ?1 AND smart_folder_id IN (SELECT id FROM deleting)
            "#,
        params![repo_id, smart_folder_id],
    )
    .map_err(db_error)?;
    let snapshot = load_source_repository_state_snapshot(&tx, repo_id).map_err(db_error)?;
    let _ = write_backend_repository_state(
        &state.root,
        &repo,
        Path::new(&repo.summary.path),
        &snapshot,
    )?;
    tx.commit().map_err(db_error)?;
    let folders = load_smart_folders(&connection, repo_id).map_err(db_error)?;
    Ok(SmartFolderMutationResponse {
        smart_folders: build_smart_folder_tree(folders),
        smart_folder: None,
    })
}

/// 找到智能文件夹，和它连同父级一起的条件。
fn smart_folder_query(
    connection: &Connection,
    repo_id: &str,
    smart_folder_id: &str,
) -> Result<(SmartFolder, EntryQuery), String> {
    let smart_folder_id = validate_smart_folder_id(smart_folder_id)?;
    let folders = load_smart_folders(connection, repo_id).map_err(db_error)?;
    let smart_folder = folders
        .iter()
        .find(|folder| folder.smart_folder_id == smart_folder_id)
        .cloned()
        .ok_or_else(|| format!("smart folder not found: {smart_folder_id}"))?;
    let query = effective_query(&folders, &smart_folder);
    Ok((smart_folder, query))
}

fn open_repository(
    state: &RepositoryState,
    repo_id: &str,
) -> Result<(RepositoryRecord, Connection), String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(repo_id)?;
    let connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    Ok((repo, connection))
}

/// 列出智能文件夹的结果，只有编号、次序和排版要的几项。
pub(super) fn list_smart_folder(
    state: &RepositoryState,
    repo_id: &str,
    smart_folder_id: &str,
) -> Result<SmartFolderListSnapshot, String> {
    let (repo, connection) = open_repository(state, repo_id)?;
    let (smart_folder, query) = smart_folder_query(&connection, repo_id, smart_folder_id)?;
    let list =
        entry_list::list_entries(&connection, &repo.summary, &AssetKinds::load(state), &query)?;
    Ok(SmartFolderListSnapshot {
        repo_id: repo_id.to_string(),
        smart_folder,
        unread: unread_conditions(&query.condition),
        query,
        list,
    })
}

/// 按没有保存的条件列出结果，和打开一个写着同样条件的智能文件夹一样。
pub(super) fn list_entries(
    state: &RepositoryState,
    repo_id: &str,
    query: EntryQuery,
) -> Result<FilteredListSnapshot, String> {
    let (repo, connection) = open_repository(state, repo_id)?;
    let list =
        entry_list::list_entries(&connection, &repo.summary, &AssetKinds::load(state), &query)?;
    Ok(FilteredListSnapshot {
        repo_id: repo_id.to_string(),
        unread: unread_conditions(&query.condition),
        query,
        list,
    })
}

pub(super) fn query_smart_folder(
    state: &RepositoryState,
    repo_id: &str,
    smart_folder_id: &str,
) -> Result<SmartFolderResultSnapshot, String> {
    let (repo, connection) = open_repository(state, repo_id)?;
    let (smart_folder, query) = smart_folder_query(&connection, repo_id, smart_folder_id)?;
    let results = queried_entries(state, &repo, &connection, &query)?;
    Ok(SmartFolderResultSnapshot {
        repo_id: repo_id.to_string(),
        smart_folder,
        unread: unread_conditions(&query.condition),
        query,
        results,
    })
}

/// 按没有保存的条件查条目，和打开一个写着同样条件的智能文件夹结果一样。
pub(super) fn query_entries(
    state: &RepositoryState,
    repo_id: &str,
    query: EntryQuery,
) -> Result<FilteredEntriesSnapshot, String> {
    let (repo, connection) = open_repository(state, repo_id)?;
    let results = queried_entries(state, &repo, &connection, &query)?;
    Ok(FilteredEntriesSnapshot {
        repo_id: repo_id.to_string(),
        unread: unread_conditions(&query.condition),
        query,
        results,
    })
}

/// 执行查询并补齐文件条目：别名、缩略图、硬链接状态和成组信息。
fn queried_entries(
    state: &RepositoryState,
    repo: &RepositoryRecord,
    connection: &Connection,
    query: &EntryQuery,
) -> Result<Vec<FileBrowserEntry>, String> {
    let repo_id = &repo.summary.repo_id;
    let kinds = AssetKinds::load(state);
    let thumbnail_root = state.repository_thumbnail_root(repo)?;
    let selected = select_assets(connection, &repo.summary, &kinds, query)?;
    let asset_ids = selected
        .iter()
        .map(|item| item.asset.asset_id.clone())
        .collect::<Vec<_>>();
    let mut aliases =
        load_alias_paths_for_assets(connection, repo_id, &asset_ids).map_err(db_error)?;
    let mut entries = selected
        .into_iter()
        .map(FileBrowserEntry::from)
        .collect::<Vec<_>>();
    for (entry, asset_id) in entries.iter_mut().zip(&asset_ids) {
        entry.alias_paths = aliases.remove(asset_id).unwrap_or_default();
        if let Some(stored) = entry.thumbnail_path.clone() {
            let found = normalize_asset_thumbnail_path(
                connection,
                repo,
                &thumbnail_root,
                asset_id,
                &entry.path,
                Some(stored),
            )?;
            if found.is_some() {
                entry.thumbnail_path = found;
            }
        }
    }
    kinds.attach_groups(&mut entries);
    kinds
        .attach_library_gaps(connection, repo_id, &mut entries)
        .map_err(db_error)?;
    if let Some(limit) = query.limit.filter(|limit| *limit > 0) {
        entries.truncate(limit);
    }
    attach_thumbnail_sizes(&mut entries);
    Ok(entries)
}
