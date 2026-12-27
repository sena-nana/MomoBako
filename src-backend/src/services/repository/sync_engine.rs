//! Repository full-scan synchronization and shared asset upsert helpers.

use super::*;

pub(super) fn build_directory_records_from_tree(
    repo_root: &Path,
    tree: &[FileTreeNode],
    files: &[DiscoveredFile],
) -> Result<Vec<DirectoryRecord>, String> {
    let mut directories = BTreeMap::<String, DirectoryRecord>::new();
    insert_directory_record(repo_root, "", &mut directories)?;
    for node in tree {
        collect_directory_records_from_tree(repo_root, node, &mut directories)?;
    }
    supplement_directory_records_from_files(&mut directories, files);
    directory_records_from_map(directories)
}

pub(super) fn supplement_directory_records_from_files(
    directories: &mut BTreeMap<String, DirectoryRecord>,
    files: &[DiscoveredFile],
) {
    for file in files {
        let mut current = Path::new(&file.relative_path).parent();
        while let Some(parent) = current {
            let raw = parent.to_string_lossy().replace('\\', "/");
            let path = if raw == "." { String::new() } else { raw };
            let parent_path = parent_relative_path(&path);
            let name = if path.is_empty() {
                String::new()
            } else {
                Path::new(&path)
                    .file_name()
                    .map(|value| value.to_string_lossy().to_string())
                    .unwrap_or_default()
            };
            directories
                .entry(path.clone())
                .and_modify(|record| {
                    if record.updated_at < file.modified_at {
                        record.updated_at = file.modified_at.clone();
                    }
                })
                .or_insert_with(|| DirectoryRecord {
                    path: path.clone(),
                    parent_path,
                    name,
                    updated_at: file.modified_at.clone(),
                });
            current = parent.parent();
        }
    }
}

pub(super) fn directory_records_from_map(
    directories: BTreeMap<String, DirectoryRecord>,
) -> Result<Vec<DirectoryRecord>, String> {
    let mut values = directories.into_values().collect::<Vec<_>>();
    values.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(values)
}

fn collect_directory_records_from_tree(
    repo_root: &Path,
    node: &FileTreeNode,
    directories: &mut BTreeMap<String, DirectoryRecord>,
) -> Result<(), String> {
    let path = normalize_repository_relative_path(&node.path);
    if !path.is_empty() {
        insert_directory_record(repo_root, &path, directories)?;
    }
    for child in &node.children {
        collect_directory_records_from_tree(repo_root, child, directories)?;
    }
    Ok(())
}

pub(super) fn insert_directory_record(
    repo_root: &Path,
    raw_path: &str,
    directories: &mut BTreeMap<String, DirectoryRecord>,
) -> Result<(), String> {
    let path = normalize_repository_relative_path(raw_path);
    let parent_path = parent_relative_path(&path);
    let name = directory_record_name(&path);
    let updated_at = directory_updated_at(repo_root, &path)?;
    directories.insert(
        path.clone(),
        DirectoryRecord {
            path,
            parent_path,
            name,
            updated_at,
        },
    );
    Ok(())
}

pub(super) fn normalize_repository_relative_path(path: &str) -> String {
    path.trim()
        .replace('\\', "/")
        .trim_matches('/')
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
}

fn directory_record_name(path: &str) -> String {
    if path.is_empty() {
        String::new()
    } else {
        Path::new(path)
            .file_name()
            .map(|value| value.to_string_lossy().to_string())
            .unwrap_or_default()
    }
}

fn directory_updated_at(repo_root: &Path, path: &str) -> Result<String, String> {
    let directory_path = if path.is_empty() {
        repo_root.to_path_buf()
    } else {
        repo_root.join(Path::new(path))
    };
    let updated_at = fs::metadata(directory_path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .map(system_time_to_rfc3339)
        .transpose()
        .map_err(time_error)?
        .unwrap_or_else(now_rfc3339);
    Ok(updated_at)
}

#[derive(Debug, Default)]
pub(super) struct AssetSyncApplyResult {
    pub(super) created_assets: i64,
    pub(super) updated_assets: i64,
    pub(super) created_events: i64,
}

pub(super) fn sync_sql_error(message: impl Into<String>) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
        std::io::ErrorKind::Other,
        message.into(),
    )))
}

fn sync_file_sample_paths(files: &[DiscoveredFile]) -> Vec<String> {
    files
        .iter()
        .take(12)
        .map(|file| file.relative_path.clone())
        .collect()
}

fn write_sync_log(
    repo_id: &str,
    level: &str,
    action: &str,
    message: &str,
    context: serde_json::Value,
) {
    let _ = crate::services::logging::write_log(SystemLogWriteRequest {
        level: level.to_string(),
        category: "repository.sync".to_string(),
        action: action.to_string(),
        message: message.to_string(),
        context: Some(context),
        repo_id: Some(repo_id.to_string()),
        plugin_id: None,
        source_kind: Some("host".to_string()),
        source_label: Some("MomoBako".to_string()),
        location: Some(SystemLogLocationInput {
            module_path: Some(module_path!().to_string()),
            file: Some(file!().to_string()),
            line: Some(line!()),
        }),
    });
}

/// 库里已有的素材记录，按路径找。删掉的也在里面，文件回来时接着用。
pub(super) fn load_existing_asset_records(
    tx: &Transaction<'_>,
    repo_id: &str,
) -> Result<BTreeMap<String, ExistingAssetRecord>, rusqlite::Error> {
    let mut existing_stmt = tx.prepare(
        r#"
        SELECT
          asset_id,
          path,
          status,
          thumbnail_path,
          size_bytes,
          created_at,
          modified_at,
          hash,
          is_virtual,
          provider_id,
          provider_item_id,
          source_payload_json,
          local_absolute_path,
          missing_since
        FROM assets
        WHERE repo_id = ?1
        "#,
    )?;
    let existing_rows = existing_stmt.query_map([repo_id], |row| {
        Ok((
            row.get::<_, String>(1)?,
            ExistingAssetRecord {
                asset_id: row.get::<_, String>(0)?,
                status: row.get::<_, String>(2)?,
                thumbnail_path: row.get::<_, Option<String>>(3)?,
                size_bytes: row.get::<_, i64>(4)?,
                created_at: row.get::<_, String>(5)?,
                modified_at: row.get::<_, String>(6)?,
                hash: row.get::<_, Option<String>>(7)?,
                is_virtual: row.get::<_, i64>(8)? != 0,
                provider_id: row.get::<_, Option<String>>(9)?,
                provider_item_id: row.get::<_, Option<String>>(10)?,
                source_payload: parse_json_column_nullable(row.get::<_, Option<String>>(11)?)?,
                local_absolute_path: row.get::<_, Option<String>>(12)?,
                missing_since: row.get::<_, Option<String>>(13)?,
            },
        ))
    })?;
    existing_rows.collect()
}

/// 已有素材的元数据，按路径找，给插件算默认值时参考。
pub(super) fn load_metadata_by_path(
    tx: &Transaction<'_>,
    existing: &BTreeMap<String, ExistingAssetRecord>,
) -> Result<BTreeMap<String, BTreeMap<String, serde_json::Value>>, rusqlite::Error> {
    let asset_ids = existing
        .values()
        .map(|record| record.asset_id.clone())
        .collect::<Vec<_>>();
    let mut by_asset_id = load_metadata_maps_for_assets(tx, &asset_ids)?;
    Ok(existing
        .iter()
        .filter_map(|(path, record)| Some((path.clone(), by_asset_id.remove(&record.asset_id)?)))
        .collect())
}

fn discovered_file_absolute_path(file: &DiscoveredFile) -> Result<&Path, rusqlite::Error> {
    file.absolute_path
        .as_deref()
        .ok_or_else(|| sync_sql_error("missing absolute path for non-virtual file"))
}

/// 文件的内容哈希。大小和修改时间都和 `existing_record` 一样时用它记着的。
pub(super) fn discovered_file_content_hash(
    file: &DiscoveredFile,
    existing_record: Option<&ExistingAssetRecord>,
) -> Result<String, rusqlite::Error> {
    if file.is_virtual {
        return Ok(existing_record
            .and_then(|record| record.hash.clone())
            .unwrap_or_default());
    }

    if let Some(record) = existing_record {
        if record.size_bytes == file.size_bytes && record.modified_at == file.modified_at {
            if let Some(hash) = record.hash.as_ref().filter(|hash| is_content_hash(hash)) {
                return Ok(hash.clone());
            }
        }
    }

    file_sha256_hash(discovered_file_absolute_path(file)?).map_err(sync_sql_error)
}

fn merged_discovered_source_payload(
    file: &DiscoveredFile,
    existing_record: Option<&ExistingAssetRecord>,
) -> Option<serde_json::Value> {
    let fallback = file
        .source_payload
        .clone()
        .or_else(|| existing_record.and_then(|record| record.source_payload.clone()));
    let Some(shared_asset_id) = file.shared_asset_id.as_deref() else {
        return fallback;
    };
    let mut map = fallback
        .as_ref()
        .and_then(serde_json::Value::as_object)
        .cloned()
        .unwrap_or_default();
    map.insert(
        "sharedAssetId".to_string(),
        serde_json::Value::String(shared_asset_id.to_string()),
    );
    Some(serde_json::Value::Object(map))
}

fn sync_discovered_entry_thumbnail(
    connection: &Connection,
    repo_id: &str,
    asset_id: &str,
    relative_path: &str,
    thumbnail_local_absolute_path: Option<&str>,
    managed_by_source: bool,
) -> Result<(), rusqlite::Error> {
    if let Some(thumbnail_path) = thumbnail_local_absolute_path {
        upsert_entry_thumbnail_record(
            connection,
            repo_id,
            relative_path,
            "file",
            thumbnail_path,
            false,
        )?;
        asset_store::set_asset_thumbnail(connection, asset_id, Some(thumbnail_path))?;
        return Ok(());
    }
    if managed_by_source {
        remove_entry_thumbnail_record(connection, repo_id, relative_path, "file")?;
        asset_store::set_asset_thumbnail(connection, asset_id, None)?;
    }
    Ok(())
}

fn clear_source_shared_asset_relations(
    tx: &Transaction<'_>,
    repo_id: &str,
) -> Result<(), rusqlite::Error> {
    tx.execute(
        "DELETE FROM hardlink_candidates WHERE repo_id = ?1",
        [repo_id],
    )?;
    tx.execute("DELETE FROM hardlink_members WHERE repo_id = ?1", [repo_id])?;
    tx.execute("DELETE FROM hardlink_groups WHERE repo_id = ?1", [repo_id])?;
    tx.execute(
        "DELETE FROM asset_alias_members WHERE repo_id = ?1",
        [repo_id],
    )?;
    tx.execute(
        "DELETE FROM asset_alias_groups WHERE repo_id = ?1",
        [repo_id],
    )?;
    Ok(())
}

pub(super) fn rebuild_source_shared_asset_relations(
    tx: &Transaction<'_>,
    repo_id: &str,
    files: &[DiscoveredFile],
    now: &str,
) -> Result<(), rusqlite::Error> {
    let mut groups = BTreeMap::<String, Vec<&DiscoveredFile>>::new();
    for file in files {
        let Some(shared_asset_id) = file.shared_asset_id.as_deref() else {
            continue;
        };
        groups
            .entry(shared_asset_id.to_string())
            .or_default()
            .push(file);
    }
    if groups.is_empty() {
        return Ok(());
    }

    clear_source_shared_asset_relations(tx, repo_id)?;
    for (shared_asset_id, members) in groups {
        if members.len() <= 1 {
            continue;
        }
        let alias_group_id = format!(
            "source-alias-{}",
            sha256_hex(&[repo_id.as_bytes(), shared_asset_id.as_bytes()])
        );
        tx.execute(
            r#"
            INSERT INTO asset_alias_groups (alias_group_id, repo_id, source, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5)
            "#,
            params![alias_group_id, repo_id, "source-shared-asset", now, now],
        )?;

        for (index, file) in members.iter().enumerate() {
            // 搬过家的文件带着原来的编号，不能由路径推。
            let Some(asset_id) = asset_id_at(tx, repo_id, &file.relative_path)? else {
                continue;
            };
            let role = if index == 0 { "primary" } else { "alias" };
            tx.execute(
                r#"
                INSERT INTO asset_alias_members (alias_group_id, repo_id, asset_id, path, role, created_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                "#,
                params![alias_group_id, repo_id, asset_id, file.relative_path, role, now],
            )?;

            let hash_and_size = tx
                .query_row(
                    r#"
                    SELECT hash, size_bytes
                    FROM assets
                    WHERE repo_id = ?1 AND asset_id = ?2
                    "#,
                    params![repo_id, asset_id],
                    |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, i64>(1)?)),
                )
                .optional()?;
            let Some((Some(content_hash), size_bytes)) = hash_and_size else {
                continue;
            };
            if content_hash.is_empty() {
                continue;
            }
            upsert_hardlink_member(
                tx,
                repo_id,
                &asset_id,
                &file.relative_path,
                &content_hash,
                size_bytes,
                if index == 0 { "primary" } else { "linked" },
            )?;
        }
    }
    Ok(())
}

/// 新文件的素材编号。编号平时由路径算出来；曾经在这条路径上的文件改名或移走以后仍带着它的编号，
/// 这时换一个，不然新文件插不进库，整次同步都会失败。
fn unused_asset_id(
    tx: &Transaction<'_>,
    repo_id: &str,
    path: &str,
) -> Result<String, rusqlite::Error> {
    let mut asset_id = asset_id_for_path(repo_id, path);
    let mut taken = tx.prepare_cached("SELECT 1 FROM assets WHERE asset_id = ?1")?;
    let mut attempt = 1;
    while taken.exists([&asset_id])? {
        attempt += 1;
        asset_id = asset_id_for_path(repo_id, &format!("{path}#{attempt}"));
    }
    Ok(asset_id)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn upsert_discovered_asset(
    tx: &Transaction<'_>,
    repo: &RepositoryRecord,
    file: &DiscoveredFile,
    existing_record: Option<ExistingAssetRecord>,
    skip_hardlink_candidate: bool,
    update: FileUpdate<'_>,
    source_metadata_keys: &[String],
    now: &str,
    event_origin: &str,
) -> Result<AssetSyncApplyResult, rusqlite::Error> {
    let mut result = AssetSyncApplyResult::default();
    let status = file.status.as_deref().unwrap_or("synced");
    let source_payload = merged_discovered_source_payload(file, existing_record.as_ref());
    let thumbnail_path = file.thumbnail_local_absolute_path.clone().or_else(|| {
        // 内容变了，按旧内容画的那张不能再用。
        existing_record
            .as_ref()
            .filter(|_| !update.changed())
            .and_then(|record| record.thumbnail_path.clone())
    });
    let local_absolute_path = file.local_absolute_path.as_deref();
    let source_manages_thumbnail =
        file.thumbnail_local_absolute_path.is_some() || file.shared_asset_id.is_some();

    if let Some(existing_record) = existing_record {
        let asset_id = existing_record.asset_id.clone();
        let asset_created_at = existing_record.created_at.clone();
        let content_hash = match update.hash {
            Some(hash) => hash.to_string(),
            None => discovered_file_content_hash(file, Some(&existing_record))?,
        };
        asset_store::update_scanned_asset(
            tx,
            &asset_store::AssetRow {
                asset_id: &asset_id,
                repo_id: &repo.summary.repo_id,
                path: &file.relative_path,
                filename: &file.filename,
                extension: &file.extension,
                size_bytes: file.size_bytes,
                modified_at: &file.modified_at,
                hash: Some(content_hash.as_str()).filter(|hash| !hash.is_empty()),
                status,
                thumbnail_path: thumbnail_path.as_deref(),
                is_virtual: file.is_virtual,
                provider_id: file.provider_id.as_deref(),
                provider_item_id: file.provider_item_id.as_deref(),
                source_payload: source_payload.as_ref(),
                local_absolute_path,
            },
            now,
        )?;
        if !file.is_virtual && !content_hash.is_empty() {
            update_hardlink_member_verification(
                tx,
                &repo.summary.repo_id,
                &asset_id,
                &file.relative_path,
                &content_hash,
            )?;
        }
        let palette = update.palette(file);
        let rereading = update
            .reread
            .map(|_| {
                Rereading::begin(
                    tx,
                    &repo.summary.repo_id,
                    &asset_id,
                    &repo.backend_record.plugin_id,
                    &update,
                    &palette,
                    now,
                )
            })
            .transpose()?;
        ensure_default_metadata(
            tx,
            &asset_id,
            &file.relative_path,
            &file.filename,
            &file.extension,
            &asset_created_at,
            file.created_at.as_deref(),
            &palette,
            update.answer,
            false,
        )?;
        sync_mirrored_source_metadata(
            tx,
            &asset_id,
            &repo.backend_record.plugin_id,
            source_payload.as_ref(),
            source_metadata_keys,
        )?;
        if let Some(tags) = &file.tags {
            asset_store::replace_tags(tx, &asset_id, tags)?;
        }
        sync_discovered_entry_thumbnail(
            tx,
            &repo.summary.repo_id,
            &asset_id,
            &file.relative_path,
            thumbnail_path.as_deref(),
            source_manages_thumbnail,
        )?;
        if let Some(rereading) = rereading {
            if update.changed() && !source_manages_thumbnail {
                drop_generated_thumbnail(
                    tx,
                    &repo.summary.repo_id,
                    &asset_id,
                    &file.relative_path,
                )?;
            }
            rereading.finish(tx, now)?;
        }
        insert_event(
            tx,
            &repo.summary,
            &asset_id,
            "asset.scanned",
            &file.relative_path,
            serde_json::json!({
                "sizeBytes": file.size_bytes,
                "modifiedAt": file.modified_at,
                "origin": event_origin
            }),
        )?;
        result.updated_assets = 1;
        result.created_events = 1;
        return Ok(result);
    }

    let asset_id = unused_asset_id(tx, &repo.summary.repo_id, &file.relative_path)?;
    let content_hash = discovered_file_content_hash(file, None)?;
    asset_store::insert_asset(
        tx,
        &asset_store::AssetRow {
            asset_id: &asset_id,
            repo_id: &repo.summary.repo_id,
            path: &file.relative_path,
            filename: &file.filename,
            extension: &file.extension,
            size_bytes: file.size_bytes,
            modified_at: &file.modified_at,
            hash: Some(content_hash.as_str()).filter(|hash| !hash.is_empty()),
            status,
            thumbnail_path: thumbnail_path.as_deref(),
            is_virtual: file.is_virtual,
            provider_id: file.provider_id.as_deref(),
            provider_item_id: file.provider_item_id.as_deref(),
            source_payload: source_payload.as_ref(),
            local_absolute_path,
        },
        now,
        asset_store::OnExisting::Fail,
    )?;
    if !file.is_virtual && !skip_hardlink_candidate {
        record_hardlink_candidate_for_new_asset(
            tx,
            &repo.summary.repo_id,
            &asset_id,
            &file.relative_path,
            &content_hash,
            file.size_bytes,
        )?;
    }
    let palette = if file.is_virtual {
        Vec::new()
    } else {
        extract_image_palette(discovered_file_absolute_path(file)?, &file.extension)
    };
    insert_default_metadata(
        tx,
        &asset_id,
        &file.relative_path,
        &file.filename,
        &file.extension,
        now,
        file.created_at.as_deref(),
        &palette,
        update.answer,
    )?;
    sync_mirrored_source_metadata(
        tx,
        &asset_id,
        &repo.backend_record.plugin_id,
        source_payload.as_ref(),
        source_metadata_keys,
    )?;
    if let Some(tags) = &file.tags {
        asset_store::replace_tags(tx, &asset_id, tags)?;
    }
    sync_discovered_entry_thumbnail(
        tx,
        &repo.summary.repo_id,
        &asset_id,
        &file.relative_path,
        thumbnail_path.as_deref(),
        source_manages_thumbnail,
    )?;
    insert_event(
        tx,
        &repo.summary,
        &asset_id,
        "asset.created",
        &file.relative_path,
        serde_json::json!({
            "origin": event_origin
        }),
    )?;
    result.created_assets = 1;
    result.created_events = 1;
    Ok(result)
}

pub(super) fn sync_repository_files(
    service_root: &Path,
    tx: &Transaction<'_>,
    repo: &RepositoryRecord,
    skip_hardlink_candidate_paths: &HashSet<String>,
    hint_paths: &std::collections::BTreeSet<String>,
    cancellation: &dyn CancellationCheck,
) -> Result<SyncResult, rusqlite::Error> {
    cancellation.checkpoint().map_err(cancellation_sql_error)?;
    let repo_root = PathBuf::from(&repo.summary.path);
    operation::settle_interrupted_steps(tx, service_root, repo).map_err(sync_sql_error)?;
    write_sync_log(
        &repo.summary.repo_id,
        "info",
        "scanStart",
        "开始扫描资源库文件。",
        serde_json::json!({
            "repoPath": repo.summary.path.as_str(),
            "backendPluginId": repo.backend_record.plugin_id.as_str(),
            "hintPathCount": hint_paths.len(),
        }),
    );
    let files = list_backend_files(service_root, repo, &repo_root).map_err(|error| {
        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
            std::io::ErrorKind::Other,
            error,
        )))
    })?;
    cancellation.checkpoint().map_err(cancellation_sql_error)?;
    let files = supplement_discovered_files_with_hint_paths(
        service_root,
        repo,
        &repo_root,
        files,
        hint_paths,
    )
    .map_err(|error| {
        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
            std::io::ErrorKind::Other,
            error,
        )))
    })?;
    write_sync_log(
        &repo.summary.repo_id,
        "info",
        "scanFilesDiscovered",
        "资源库文件扫描完成。",
        serde_json::json!({
            "scannedFiles": files.len(),
            "samplePaths": sync_file_sample_paths(&files),
        }),
    );

    let mut existing_by_path = load_existing_asset_records(tx, &repo.summary.repo_id)?;
    adopt_moved_files(tx, repo, &files, &mut existing_by_path, |_| true)?;
    let existing_metadata_by_path = load_metadata_by_path(tx, &existing_by_path)?;
    write_sync_log(
        &repo.summary.repo_id,
        "info",
        "metadataDefaultsStart",
        "开始计算默认元数据。",
        serde_json::json!({
            "scannedFiles": files.len(),
            "existingAssets": existing_metadata_by_path.len(),
        }),
    );
    let source_metadata_keys =
        source_metadata_mirror_keys(service_root, &repo.backend_record.plugin_id);
    let reread = RereadPlan::make(service_root, tx, &files, &existing_by_path, cancellation)?;
    let plugin_defaults_by_path = metadata_defaults_for_files(
        service_root,
        &files,
        &existing_metadata_by_path,
        &source_metadata_keys,
        &reread,
        cancellation,
    )
    .map_err(|error| {
        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
            std::io::ErrorKind::Other,
            error,
        )))
    })?;
    cancellation.checkpoint().map_err(cancellation_sql_error)?;
    write_sync_log(
        &repo.summary.repo_id,
        "info",
        "metadataDefaultsSuccess",
        "默认元数据计算完成。",
        serde_json::json!({
            "defaultPathCount": plugin_defaults_by_path.len(),
        }),
    );
    let tree = list_backend_tree(service_root, repo, &repo_root).map_err(|error| {
        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
            std::io::ErrorKind::Other,
            error,
        )))
    })?;
    cancellation.checkpoint().map_err(cancellation_sql_error)?;
    let directory_records =
        build_directory_records_from_tree(&repo_root, &tree, &files).map_err(|error| {
            rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                std::io::ErrorKind::Other,
                error,
            )))
        })?;

    let now = now_rfc3339();
    let mut created_assets = 0_i64;
    let mut updated_assets = 0_i64;
    let mut deleted_assets = 0_i64;
    let mut created_events = 0_i64;
    write_sync_log(
        &repo.summary.repo_id,
        "info",
        "writeIndexStart",
        "开始写入资源索引。",
        serde_json::json!({
            "scannedFiles": files.len(),
            "directoryCount": directory_records.len(),
        }),
    );

    for file in &files {
        cancellation.checkpoint().map_err(cancellation_sql_error)?;
        let apply_result = upsert_discovered_asset(
            tx,
            repo,
            file,
            existing_by_path.remove(&file.relative_path),
            skip_hardlink_candidate_paths.contains(&file.relative_path),
            reread.update_of(&file.relative_path, &plugin_defaults_by_path),
            &source_metadata_keys,
            &now,
            "scan",
        )?;
        created_assets += apply_result.created_assets;
        updated_assets += apply_result.updated_assets;
        created_events += apply_result.created_events;
    }

    for (path, record) in existing_by_path {
        cancellation.checkpoint().map_err(cancellation_sql_error)?;
        if record.status == "deleted" {
            continue;
        }
        asset_store::mark_asset_missing(tx, &record.asset_id, &now)?;
        mark_hardlink_member_missing(tx, &repo.summary.repo_id, &record.asset_id)?;
        insert_event(
            tx,
            &repo.summary,
            &record.asset_id,
            "asset.deleted",
            &path,
            serde_json::json!({
                "origin": "scan"
            }),
        )?;
        deleted_assets += 1;
        created_events += 1;
    }

    let hardlink_candidates =
        count_pending_hardlink_candidates(tx, &repo.summary.repo_id).unwrap_or(0);
    replace_directory_records(tx, &repo.summary.repo_id, &directory_records)?;
    rebuild_source_shared_asset_relations(tx, &repo.summary.repo_id, &files, &now)?;
    if let Some(repository_state) =
        describe_backend_repository_state(service_root, repo, &repo_root).map_err(sync_sql_error)?
    {
        replace_source_repository_state(tx, &repo.summary.repo_id, &repository_state)?;
    }
    rebuild_netease_directory_cache(tx, &repo.summary.repo_id, &files)?;
    write_sync_log(
        &repo.summary.repo_id,
        "info",
        "syncComplete",
        "资源库同步写入完成。",
        serde_json::json!({
            "scannedFiles": files.len(),
            "createdAssets": created_assets,
            "updatedAssets": updated_assets,
            "deletedAssets": deleted_assets,
            "createdEvents": created_events,
            "hardlinkCandidates": hardlink_candidates,
            "samplePaths": sync_file_sample_paths(&files),
        }),
    );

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

pub(super) fn cancellation_sql_error(error: String) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
        std::io::ErrorKind::Interrupted,
        error,
    )))
}

/// 用 watcher 捕获到的变更路径补齐索引检索的短暂漏报，保证新增文件能立即入库。
pub(super) fn supplement_discovered_files_with_hint_paths(
    service_root: &Path,
    repo: &RepositoryRecord,
    repo_root: &Path,
    mut files: Vec<DiscoveredFile>,
    hint_paths: &std::collections::BTreeSet<String>,
) -> Result<Vec<DiscoveredFile>, String> {
    if hint_paths.is_empty() {
        return Ok(files);
    }

    let mut existing_paths = files
        .iter()
        .map(|file| file.relative_path.clone())
        .collect::<std::collections::BTreeSet<_>>();
    let mut visited_directories = std::collections::BTreeSet::new();
    for path in hint_paths {
        supplement_hint_path_files(
            service_root,
            repo,
            repo_root,
            path,
            &mut existing_paths,
            &mut visited_directories,
            &mut files,
        )?;
    }
    files.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
    Ok(files)
}

/// 将 watcher 提供的路径提示补偿为可入库的文件结果，支持目录递归展开。
pub(super) fn supplement_hint_path_files(
    service_root: &Path,
    repo: &RepositoryRecord,
    repo_root: &Path,
    hint_path: &str,
    existing_paths: &mut std::collections::BTreeSet<String>,
    visited_directories: &mut std::collections::BTreeSet<String>,
    files: &mut Vec<DiscoveredFile>,
) -> Result<(), String> {
    if is_unlisted_path(hint_path) {
        return Ok(());
    }
    let Ok(entry) = stat_backend_entry(service_root, repo, repo_root, hint_path) else {
        return Ok(());
    };

    match entry.kind {
        FileSystemEntryKind::File => {
            let file = entry.into_discovered_file(repo_root)?;
            if existing_paths.insert(file.relative_path.clone()) {
                files.push(file);
            }
        }
        FileSystemEntryKind::Directory => {
            if !visited_directories.insert(entry.path.clone()) {
                return Ok(());
            }
            let Ok(children) =
                list_backend_directory_entries(service_root, repo, repo_root, &entry.path)
            else {
                return Ok(());
            };
            for child in children {
                supplement_hint_path_files(
                    service_root,
                    repo,
                    repo_root,
                    &child.path,
                    existing_paths,
                    visited_directories,
                    files,
                )?;
            }
        }
    }

    Ok(())
}
