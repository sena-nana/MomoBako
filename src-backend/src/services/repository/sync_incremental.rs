//! Watcher-driven incremental repository synchronization.

use super::*;

/// 只看这些路径。`settled` 里的是刚写进来的，带着算好的哈希；和别的素材内容一样时，不再记下来问用户要不要
/// 合成硬链接。
pub(super) fn sync_repository_changed_paths(
    service_root: &Path,
    tx: &Transaction<'_>,
    repo: &RepositoryRecord,
    changed_paths: &std::collections::BTreeSet<String>,
    settled: &HashMap<String, KnownContent>,
) -> Result<SyncResult, rusqlite::Error> {
    let repo_root = PathBuf::from(&repo.summary.path);
    operation::settle_interrupted_steps(tx, service_root, repo).map_err(sync_sql_error)?;
    let mut files = Vec::new();
    let mut existing_paths = std::collections::BTreeSet::new();
    let mut visited_directories = std::collections::BTreeSet::new();
    let mut existing_directory_paths = std::collections::BTreeSet::new();
    let mut missing_paths = std::collections::BTreeSet::new();

    for raw_path in changed_paths {
        let Ok(path) = normalize_entry_path(raw_path) else {
            continue;
        };
        // 导入一个项目时，拷进来的每个文件都会报到这里。
        if is_unlisted_path(&path) {
            continue;
        }
        match stat_backend_entry(service_root, repo, &repo_root, &path) {
            Ok(entry) => match entry.kind {
                FileSystemEntryKind::File => {
                    let file = entry
                        .into_discovered_file(&repo_root)
                        .map_err(sync_sql_error)?;
                    if existing_paths.insert(file.relative_path.clone()) {
                        files.push(file);
                    }
                }
                FileSystemEntryKind::Directory => {
                    existing_directory_paths.insert(entry.path.clone());
                    supplement_hint_path_files(
                        service_root,
                        repo,
                        &repo_root,
                        &entry.path,
                        &mut existing_paths,
                        &mut visited_directories,
                        &mut files,
                    )
                    .map_err(sync_sql_error)?;
                }
            },
            Err(_) => {
                missing_paths.insert(path);
            }
        }
    }

    for file in &mut files {
        file.trust(settled.get(&file.relative_path));
    }
    files.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
    let found_paths = files
        .iter()
        .map(|file| file.relative_path.clone())
        .collect::<std::collections::BTreeSet<_>>();
    let mut existing_by_path = load_existing_asset_records(tx, &repo.summary.repo_id)?;
    adopt_moved_files(tx, repo, &files, &mut existing_by_path, |path| {
        missing_paths
            .iter()
            .any(|missing| path_matches_changed_root(path, missing))
    })?;
    let existing_metadata_by_path = load_metadata_by_path(tx, &existing_by_path)?;
    let source_metadata_keys =
        source_metadata_mirror_keys(service_root, &repo.backend_record.plugin_id);
    let reread = RereadPlan::make(service_root, tx, &files, &existing_by_path, &NeverCancelled)?;
    let plugin_defaults_by_path = metadata_defaults_for_files(
        service_root,
        &files,
        &existing_metadata_by_path,
        &source_metadata_keys,
        &reread,
        &NeverCancelled,
    )
    .map_err(sync_sql_error)?;

    let now = now_rfc3339();
    let mut created_assets = 0_i64;
    let mut updated_assets = 0_i64;
    let mut deleted_assets = 0_i64;
    let mut created_events = 0_i64;

    for file in &files {
        let apply_result = upsert_discovered_asset(
            tx,
            repo,
            file,
            existing_by_path.remove(&file.relative_path),
            settled.contains_key(&file.relative_path),
            reread.update_of(&file.relative_path, &plugin_defaults_by_path),
            &source_metadata_keys,
            &now,
            "watcher",
        )?;
        created_assets += apply_result.created_assets;
        updated_assets += apply_result.updated_assets;
        created_events += apply_result.created_events;
    }

    for path in &missing_paths {
        if found_paths
            .iter()
            .any(|found_path| path_matches_changed_root(found_path, path))
        {
            continue;
        }
        let deletion = mark_changed_path_assets_deleted(tx, &repo.summary, path, &now, "watcher")?;
        deleted_assets += deletion.deleted_assets;
        created_events += deletion.created_events;
        forget_directory_tree(tx, &repo.summary.repo_id, path)?;
    }

    upsert_changed_directory_records(
        tx,
        &repo_root,
        &repo.summary.repo_id,
        &files,
        &existing_directory_paths,
        &missing_paths,
    )?;

    let hardlink_candidates =
        count_pending_hardlink_candidates(tx, &repo.summary.repo_id).unwrap_or(0);

    Ok(SyncResult {
        repo_id: repo.summary.repo_id.clone(),
        scanned_files: files.len() as i64,
        created_assets,
        updated_assets,
        deleted_assets,
        created_events,
        hardlink_candidates,
    })
}

fn path_matches_changed_root(path: &str, root: &str) -> bool {
    path == root
        || path
            .strip_prefix(root)
            .is_some_and(|remaining| remaining.starts_with('/'))
}

#[derive(Debug, Default)]
struct AssetDeletionResult {
    deleted_assets: i64,
    created_events: i64,
}

fn active_assets_for_missing_path(
    tx: &Transaction<'_>,
    repo_id: &str,
    path: &str,
) -> Result<Vec<(String, String)>, rusqlite::Error> {
    let mut stmt = tx.prepare(
        r#"
        SELECT asset_id, path
        FROM assets
        WHERE repo_id = ?1 AND path = ?2 AND status != 'deleted'
        "#,
    )?;
    let exact_rows = stmt.query_map(params![repo_id, path], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let exact = exact_rows.collect::<Result<Vec<_>, _>>()?;
    if !exact.is_empty() {
        return Ok(exact);
    }

    let (from, to) = folders::below(path);
    let mut stmt = tx.prepare(
        r#"
        SELECT asset_id, path
        FROM assets
        WHERE repo_id = ?1 AND path >= ?2 AND path < ?3 AND status != 'deleted'
        "#,
    )?;
    let rows = stmt.query_map([repo_id, &from, &to], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    rows.collect::<Result<Vec<_>, _>>()
}

fn mark_changed_path_assets_deleted(
    tx: &Transaction<'_>,
    repo: &RepositorySummary,
    path: &str,
    now: &str,
    event_origin: &str,
) -> Result<AssetDeletionResult, rusqlite::Error> {
    let assets = active_assets_for_missing_path(tx, &repo.repo_id, path)?;
    let mut result = AssetDeletionResult::default();
    for (asset_id, asset_path) in assets {
        asset_store::mark_asset_missing(tx, &asset_id, now)?;
        mark_hardlink_member_missing(tx, &repo.repo_id, &asset_id)?;
        insert_event(
            tx,
            repo,
            &asset_id,
            "asset.deleted",
            &asset_path,
            serde_json::json!({
                "origin": event_origin
            }),
        )?;
        result.deleted_assets += 1;
        result.created_events += 1;
    }
    Ok(result)
}

fn collect_directory_records_for_path(
    repo_root: &Path,
    path: &str,
    include_self: bool,
    directories: &mut BTreeMap<String, DirectoryRecord>,
) -> Result<(), String> {
    let mut current = if include_self {
        normalize_repository_relative_path(path)
    } else {
        parent_relative_path(&normalize_repository_relative_path(path))
    };
    loop {
        insert_directory_record(repo_root, &current, directories)?;
        if current.is_empty() {
            break;
        }
        current = parent_relative_path(&current);
    }
    Ok(())
}

pub(super) fn upsert_changed_directory_records(
    tx: &Transaction<'_>,
    repo_root: &Path,
    repo_id: &str,
    files: &[DiscoveredFile],
    existing_directory_paths: &std::collections::BTreeSet<String>,
    missing_paths: &std::collections::BTreeSet<String>,
) -> Result<(), rusqlite::Error> {
    let mut directories = BTreeMap::<String, DirectoryRecord>::new();
    insert_directory_record(repo_root, "", &mut directories).map_err(sync_sql_error)?;
    supplement_directory_records_from_files(&mut directories, files);
    for path in existing_directory_paths {
        collect_directory_records_for_path(repo_root, path, true, &mut directories)
            .map_err(sync_sql_error)?;
    }
    for path in missing_paths {
        collect_directory_records_for_path(repo_root, path, false, &mut directories)
            .map_err(sync_sql_error)?;
    }

    for directory in directory_records_from_map(directories).map_err(sync_sql_error)? {
        upsert_directory_record(tx, repo_id, &directory)?;
    }
    Ok(())
}
