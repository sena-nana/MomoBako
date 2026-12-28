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

    let disk = Disk::of(repo);
    for raw_path in changed_paths {
        let Ok(path) = normalize_entry_path(raw_path) else {
            continue;
        };
        // 导入一个项目时，拷进来的每个文件都会报到这里。
        if is_unlisted_path(&path) {
            continue;
        }
        // 不分大小写的磁盘上只改了大小写：旧写法还打得开，其实已经没有了。
        if disk.respelled(&path) {
            missing_paths.insert(path);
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
    let mirror_keys = source_metadata_mirror_keys(service_root, &repo.backend_record.plugin_id);
    let store = Within(tx);
    let run = SyncRun::new(
        service_root,
        repo,
        &store,
        &NeverCancelled,
        "watcher",
        mirror_keys,
    );
    let mut known = run.load_known(tx)?;
    let gone = |path: &str| {
        let mut missing = missing_paths.iter();
        missing.any(|missing| path_matches_changed_root(path, missing))
    };
    for folder in disturbed_folders(&files, &known.existing, gone) {
        note_folder(tx, &repo.library, folder)?;
    }
    let is_missing =
        |path: &str, record: &ExistingAssetRecord| record.status == "deleted" || gone(path);
    let moves = find_moves(tx, repo, &files, &known.existing, is_missing)?;
    let paths = files.iter().map(|file| file.relative_path.as_str());
    let paths = paths.collect::<HashSet<_>>();
    let mut moved = HashSet::new();
    let mut trashed = TrashedPlaces::new(&repo.library, &repo_root);
    for group in moves.into_groups() {
        let existing = &mut known.existing;
        let carried = carry_moved(tx, repo, &group, &paths, &mut trashed, existing)?;
        moved.extend(carried);
    }
    drop(paths);
    let settled = |path: &str| settled.contains_key(path);
    run.write_changed(&mut files, &known, &moved, &HeldMoves::default(), &settled)
        .map_err(sync_sql_error)?;

    let now = now_rfc3339();
    let mut result = run.finish(files.len());

    for path in &missing_paths {
        if found_paths
            .iter()
            .any(|found_path| path_matches_changed_root(found_path, path))
        {
            continue;
        }
        let deletion = mark_changed_path_assets_deleted(tx, repo, path, &now, "watcher")?;
        result.deleted_assets += deletion.deleted_assets;
        result.created_events += deletion.created_events;
        forget_directory_tree(tx, &repo.library, path)?;
    }

    upsert_changed_directory_records(
        tx,
        &repo_root,
        &repo.library,
        &files,
        &existing_directory_paths,
        &missing_paths,
    )?;

    result.hardlink_candidates = count_pending_hardlink_candidates(tx, &repo.library).unwrap_or(0);
    // 文件夹的增减在提交以后由监听照发一次更新，这里不另外比。
    result.changed = true;
    Ok(result)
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
    repo_id: &LibraryKey,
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
    let rows = stmt.query_map([repo_id.as_str(), &from, &to], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    rows.collect::<Result<Vec<_>, _>>()
}

fn mark_changed_path_assets_deleted(
    tx: &Transaction<'_>,
    repo: &RepositoryRecord,
    path: &str,
    now: &str,
    event_origin: &str,
) -> Result<AssetDeletionResult, rusqlite::Error> {
    let assets = active_assets_for_missing_path(tx, &repo.library, path)?;
    let mut result = AssetDeletionResult::default();
    for (asset_id, asset_path) in assets {
        mark_scanned_asset_missing(tx, repo, &asset_id, &asset_path, now, event_origin)?;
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

/// 记下变化碰到的文件夹。这里只看了其中几个文件，时间只往后改；真变早了的由整库同步改。
pub(super) fn upsert_changed_directory_records(
    tx: &Transaction<'_>,
    repo_root: &Path,
    repo_id: &LibraryKey,
    files: &[DiscoveredFile],
    existing_directory_paths: &std::collections::BTreeSet<String>,
    missing_paths: &std::collections::BTreeSet<String>,
) -> Result<(), rusqlite::Error> {
    let mut directories = BTreeMap::<String, DirectoryRecord>::new();
    insert_directory_record(repo_root, "", &mut directories).map_err(sync_sql_error)?;
    for path in existing_directory_paths {
        collect_directory_records_for_path(repo_root, path, true, &mut directories)
            .map_err(sync_sql_error)?;
    }
    for path in missing_paths {
        collect_directory_records_for_path(repo_root, path, false, &mut directories)
            .map_err(sync_sql_error)?;
    }

    // 文件夹的时间看里面最晚的文件，磁盘上文件夹自己的时间写完再比。
    supplement_directory_records_from_files(&mut directories, files);

    for mut directory in directory_records_from_map(directories).map_err(sync_sql_error)? {
        let recorded = load_directory_record(tx, repo_id, &directory.path)?;
        if let Some(recorded) = recorded.filter(|known| known.updated_at > directory.updated_at) {
            directory.updated_at = recorded.updated_at;
        }
        upsert_directory_record(tx, repo_id, &directory)?;
    }
    Ok(())
}
