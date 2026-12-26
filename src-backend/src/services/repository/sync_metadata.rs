//! Repository metadata, revision and event synchronization helpers.

use super::*;

pub(super) fn apply_revision_state(
    tx: &Transaction<'_>,
    repo_id: &str,
    asset_id: &str,
    target: &serde_json::Value,
    operation: &str,
    source: &str,
) -> Result<(), rusqlite::Error> {
    let target_map = target
        .as_object()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .collect::<BTreeMap<_, _>>();
    let target_asset_ids = load_alias_member_asset_ids(tx, repo_id, asset_id)?;
    let now = now_rfc3339();

    for target_asset_id in target_asset_ids {
        let member_before = load_metadata_map_from_transaction(tx, &target_asset_id)?;
        // 没变的值保留原来的修改时间：收听状态要靠它和播放时间比先后，撤销别的字段不能算改过状态。
        let changed_at = load_metadata_entries(tx, &target_asset_id)?
            .into_iter()
            .map(|entry| (entry.key, (entry.value, entry.updated_at)))
            .collect::<HashMap<_, _>>();
        tx.execute(
            "DELETE FROM metadata WHERE asset_id = ?1",
            [&target_asset_id],
        )?;
        // 代表哪个文件夹要看文件在哪，互为别名的几个素材各写各的。
        let mut target_map = target_map.clone();
        if target_asset_id != asset_id {
            target_map.remove(whole_folder::FOLDER_LEVELS_KEY);
            if let Some((levels, _)) = changed_at.get(whole_folder::FOLDER_LEVELS_KEY) {
                target_map.insert(whole_folder::FOLDER_LEVELS_KEY.into(), levels.clone());
            }
        }
        for (key, value) in &target_map {
            let updated_at = changed_at
                .get(key)
                .filter(|(before, _)| before == value)
                .map_or(&now, |(_, updated_at)| updated_at);
            tx.execute(
                r#"
                INSERT INTO metadata (asset_id, key, value_type, value_json, version, updated_at)
                VALUES (?1, ?2, ?3, ?4, 1, ?5)
                "#,
                params![
                    target_asset_id,
                    key,
                    infer_value_type(value),
                    value.to_string(),
                    updated_at
                ],
            )?;
        }
        if target_map.contains_key("tagGroups") {
            replace_asset_tags(
                tx,
                &target_asset_id,
                &metadata_tags_from_tag_groups(target_map.get("tagGroups")),
            )?;
        }

        let next_version: i64 = tx.query_row(
            "SELECT version + 1 FROM assets WHERE repo_id = ?1 AND asset_id = ?2",
            params![repo_id, target_asset_id],
            |row| row.get(0),
        )?;

        tx.execute(
            "UPDATE assets SET version = ?3, updated_at = ?4, modified_at = ?4 WHERE repo_id = ?1 AND asset_id = ?2",
            params![repo_id, target_asset_id, next_version, now],
        )?;
        let revision_id = format!("rev-{}-{}", target_asset_id, next_version);
        tx.execute(
            r#"
            INSERT INTO revisions (
              revision_id, repo_id, asset_id, timestamp, operation, before_json, after_json, source
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            "#,
            params![
                revision_id,
                repo_id,
                target_asset_id,
                now,
                operation,
                serde_json::to_string(&member_before)
                    .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?,
                serde_json::to_string(&target_map)
                    .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?,
                source
            ],
        )?;
        save_revision_cursor(tx, repo_id, &target_asset_id, Some(&revision_id), None)?;
    }

    Ok(())
}

pub(super) fn source_metadata_mirror_keys(service_root: &Path, plugin_id: &str) -> Vec<String> {
    plugin_catalog(service_root)
        .manifest(plugin_id)
        .and_then(|manifest| manifest.contributes.as_object())
        .and_then(|contributes| contributes.get("source"))
        .and_then(serde_json::Value::as_object)
        .and_then(|source| source.get("metadataMirrorKeys"))
        .and_then(serde_json::Value::as_array)
        .map(|keys| {
            keys.iter()
                .filter_map(serde_json::Value::as_str)
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn sync_mirrored_source_metadata(
    connection: &Connection,
    asset_id: &str,
    source_payload: Option<&serde_json::Value>,
    metadata_keys: &[String],
) -> Result<(), rusqlite::Error> {
    if metadata_keys.is_empty() {
        return Ok(());
    }
    let Some(source_payload) = source_payload else {
        return Ok(());
    };
    for key in metadata_keys {
        if let Some(value) = source_payload.get(key).cloned() {
            upsert_metadata_value(connection, asset_id, key, &value)?;
        }
    }
    Ok(())
}

pub(super) fn rebuild_netease_directory_cache(
    connection: &Connection,
    repo_id: &str,
    files: &[DiscoveredFile],
) -> Result<(), rusqlite::Error> {
    clear_netease_directory_cache(connection, repo_id)?;
    let mut groups = BTreeMap::<String, Vec<FileSystemEntry>>::new();
    for file in files {
        if file.provider_id.as_deref() != Some(NETEASE_CLOUD_MUSIC_PROVIDER_ID) {
            continue;
        }
        let directory_path = parent_relative_path(&file.relative_path);
        if directory_path.is_empty() {
            continue;
        }
        groups
            .entry(directory_path)
            .or_default()
            .push(FileSystemEntry {
                path: file.relative_path.clone(),
                name: file.filename.clone(),
                kind: FileSystemEntryKind::File,
                extension: Some(file.extension.clone()),
                size_bytes: Some(file.size_bytes),
                modified_at: Some(file.modified_at.clone()),
                is_virtual: file.is_virtual,
                provider_id: file.provider_id.clone(),
                provider_item_id: file.provider_item_id.clone(),
                source_payload: file.source_payload.clone(),
                local_absolute_path: file.local_absolute_path.clone(),
                status: file.status.clone(),
                shared_asset_id: file.shared_asset_id.clone(),
                tags: file.tags.clone(),
                thumbnail_local_absolute_path: file.thumbnail_local_absolute_path.clone(),
            });
    }
    let refreshed_at = now_rfc3339();
    for (directory_path, entries) in groups {
        replace_netease_directory_cache_page(
            connection,
            repo_id,
            &directory_path,
            0,
            &entries,
            entries.len(),
            &refreshed_at,
        )?;
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub(super) struct RevisionCursor {
    pub(super) current_revision_id: Option<String>,
    pub(super) redo_revision_id: Option<String>,
}

pub(super) fn revision_from_row(row: &rusqlite::Row<'_>) -> Result<RevisionEntry, rusqlite::Error> {
    let before_json: Option<String> = row.get(4)?;
    let after_json: Option<String> = row.get(5)?;
    Ok(RevisionEntry {
        revision_id: row.get(0)?,
        asset_id: row.get(1)?,
        timestamp: row.get(2)?,
        operation: row.get(3)?,
        before: parse_json_column_optional(before_json)?,
        after: parse_json_column_optional(after_json)?,
        source: row.get(6)?,
    })
}

pub(super) fn load_revision_cursor(
    connection: &Connection,
    repo_id: &str,
    asset_id: &str,
) -> Result<Option<RevisionCursor>, rusqlite::Error> {
    connection.query_row(
        "SELECT current_revision_id, redo_revision_id FROM revision_cursors WHERE repo_id = ?1 AND asset_id = ?2",
        params![repo_id, asset_id],
        |row| {
            Ok(RevisionCursor {
                current_revision_id: row.get(0)?,
                redo_revision_id: row.get(1)?,
            })
        },
    )
    .optional()
}

pub(super) fn save_revision_cursor(
    tx: &Transaction<'_>,
    repo_id: &str,
    asset_id: &str,
    current_revision_id: Option<&str>,
    redo_revision_id: Option<&str>,
) -> Result<(), rusqlite::Error> {
    tx.execute(
        r#"
        INSERT INTO revision_cursors (repo_id, asset_id, current_revision_id, redo_revision_id)
        VALUES (?1, ?2, ?3, ?4)
        ON CONFLICT(repo_id, asset_id) DO UPDATE SET
          current_revision_id = excluded.current_revision_id,
          redo_revision_id = excluded.redo_revision_id
        "#,
        params![repo_id, asset_id, current_revision_id, redo_revision_id],
    )?;
    Ok(())
}

pub(super) fn load_revision_by_id(
    connection: &Connection,
    revision_id: &str,
) -> Result<Option<RevisionEntry>, rusqlite::Error> {
    connection
        .query_row(
            r#"
        SELECT revision_id, asset_id, timestamp, operation, before_json, after_json, source
        FROM revisions WHERE revision_id = ?1
        "#,
            [revision_id],
            revision_from_row,
        )
        .optional()
}

/// 素材在某个时间、某种操作的修订。多归属组一次修改给每个成员写的修订时间和操作相同，用来互相对应。
pub(super) fn load_revision_at(
    connection: &Connection,
    asset_id: &str,
    timestamp: &str,
    operation: &str,
) -> Result<Option<RevisionEntry>, rusqlite::Error> {
    connection
        .query_row(
            r#"
        SELECT revision_id, asset_id, timestamp, operation, before_json, after_json, source
        FROM revisions
        WHERE asset_id = ?1 AND timestamp = ?2 AND operation = ?3
        ORDER BY revision_id DESC
        LIMIT 1
        "#,
            [asset_id, timestamp, operation],
            revision_from_row,
        )
        .optional()
}

pub(super) fn load_latest_revision(
    connection: &Connection,
    asset_id: &str,
) -> Result<Option<RevisionEntry>, rusqlite::Error> {
    connection
        .query_row(
            r#"
        SELECT revision_id, asset_id, timestamp, operation, before_json, after_json, source
        FROM revisions
        WHERE asset_id = ?1 AND operation NOT IN ('revision.undo', 'revision.redo')
        ORDER BY timestamp DESC, revision_id DESC
        LIMIT 1
        "#,
            [asset_id],
            revision_from_row,
        )
        .optional()
}

pub(super) fn load_previous_revision(
    connection: &Connection,
    revision: &RevisionEntry,
) -> Result<Option<RevisionEntry>, rusqlite::Error> {
    let before_json = serde_json::to_string(&revision.before)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
    connection
        .query_row(
            r#"
        SELECT revision_id, asset_id, timestamp, operation, before_json, after_json, source
        FROM revisions
        WHERE asset_id = ?1
          AND (timestamp < ?2 OR (timestamp = ?2 AND revision_id < ?4))
          AND operation NOT IN ('revision.undo', 'revision.redo')
          AND after_json = ?3
        ORDER BY timestamp DESC, revision_id DESC
        LIMIT 1
        "#,
            params![
                revision.asset_id,
                revision.timestamp,
                before_json,
                revision.revision_id
            ],
            revision_from_row,
        )
        .optional()
}

/// 导入时写下的初始快照。它是历史的起点，撤销到这里为止。
const SEED_OPERATION: &str = "metadata.seeded";

/// 现在撤销会退回哪一次修订；没有可撤销的为 `None`。
///
/// 有游标时认游标，没有时（旧资源库还没撤销过）取最近一次修订。初始快照不能撤销，否则会清空导入的元数据。
pub(super) fn load_undo_revision(
    connection: &Connection,
    repo_id: &str,
    asset_id: &str,
) -> Result<Option<RevisionEntry>, rusqlite::Error> {
    let revision = match load_revision_cursor(connection, repo_id, asset_id)? {
        Some(cursor) => match cursor.current_revision_id {
            Some(revision_id) => load_revision_by_id(connection, &revision_id)?,
            None => None,
        },
        None => load_latest_revision(connection, asset_id)?,
    };
    Ok(revision.filter(|revision| revision.operation != SEED_OPERATION))
}

/// 现在能不能撤销、能不能重做。和撤销、重做取修订用同一套规则。
pub(super) fn load_revision_availability(
    connection: &Connection,
    repo_id: &str,
    asset_id: &str,
) -> Result<(bool, bool), rusqlite::Error> {
    let can_undo = load_undo_revision(connection, repo_id, asset_id)?.is_some();
    let can_redo = load_revision_cursor(connection, repo_id, asset_id)?
        .and_then(|cursor| cursor.redo_revision_id)
        .is_some();
    Ok((can_undo, can_redo))
}

/// 重做了 `revision` 以后，下一次重做该应用哪一次修订。
///
/// 撤销沿「上一次修订」（[`load_previous_revision`]）往回走，重做要沿同一条路走回来，所以下一次修订必须
/// 满足「它的上一次修订就是 `revision`」。撤销后又改过时同一处会有几条分支：新的修改会清掉重做游标，
/// 只有最晚的那条分支还能走到，因此从晚到早取第一条。
pub(super) fn load_next_revision(
    connection: &Connection,
    revision: &RevisionEntry,
) -> Result<Option<RevisionEntry>, rusqlite::Error> {
    let after_json = serde_json::to_string(&revision.after)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
    let mut stmt = connection.prepare(
        r#"
        SELECT revision_id, asset_id, timestamp, operation, before_json, after_json, source
        FROM revisions
        WHERE asset_id = ?1
          AND (timestamp > ?2 OR (timestamp = ?2 AND revision_id > ?4))
          AND operation NOT IN ('revision.undo', 'revision.redo')
          AND before_json = ?3
        ORDER BY timestamp DESC, revision_id DESC
        "#,
    )?;
    let candidates = stmt
        .query_map(
            params![
                revision.asset_id,
                revision.timestamp,
                after_json,
                revision.revision_id
            ],
            revision_from_row,
        )?
        .collect::<Result<Vec<_>, _>>()?;
    for candidate in candidates {
        if load_previous_revision(connection, &candidate)?
            .is_some_and(|previous| previous.revision_id == revision.revision_id)
        {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

pub(super) fn insert_event(
    tx: &Transaction<'_>,
    repo: &RepositorySummary,
    asset_id: &str,
    event_type: &str,
    path: &str,
    payload: serde_json::Value,
) -> Result<(), rusqlite::Error> {
    let event_id = format!(
        "evt-{}-{}",
        event_type.replace('.', "-"),
        slugify_repo_id(asset_id, path)
    );
    tx.execute(
        r#"
        INSERT OR REPLACE INTO events (event_id, repo_id, asset_id, event_type, path, payload_json, created_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
        "#,
        params![
            event_id,
            repo.repo_id,
            asset_id,
            event_type,
            path,
            payload.to_string(),
            now_rfc3339()
        ],
    )?;
    Ok(())
}

pub(super) fn insert_default_metadata(
    tx: &Transaction<'_>,
    asset_id: &str,
    relative_path: &str,
    filename: &str,
    extension: &str,
    added_to_library_at: &str,
    file_created_at: Option<&str>,
    palette: &[String],
    plugin_defaults: Option<&BTreeMap<String, serde_json::Value>>,
) -> Result<(), rusqlite::Error> {
    ensure_default_metadata(
        tx,
        asset_id,
        relative_path,
        filename,
        extension,
        added_to_library_at,
        file_created_at,
        palette,
        plugin_defaults,
        true,
    )
}

pub(super) fn ensure_default_metadata(
    tx: &Transaction<'_>,
    asset_id: &str,
    _relative_path: &str,
    filename: &str,
    extension: &str,
    added_to_library_at: &str,
    file_created_at: Option<&str>,
    palette: &[String],
    plugin_defaults: Option<&BTreeMap<String, serde_json::Value>>,
    overwrite_existing: bool,
) -> Result<(), rusqlite::Error> {
    if let Some(plugin_defaults) = plugin_defaults {
        // 第一次入库就认出标题的也先种文件名再换掉：联网查询靠标题的版本分辨它是不是导入时的文件名，
        // 直接写进去的会一直被当成文件名，不能拿去查。
        let filename_title = serde_json::Value::String(filename.to_string());
        for (key, value) in plugin_defaults {
            let value = if key == "title" {
                &filename_title
            } else {
                value
            };
            tx.execute(
                r#"
                INSERT OR IGNORE INTO metadata (asset_id, key, value_type, value_json, version, updated_at)
                VALUES (?1, ?2, ?3, ?4, 1, ?5)
                "#,
                params![
                    asset_id,
                    key,
                    infer_value_type(value),
                    value.to_string(),
                    added_to_library_at
                ],
            )?;
        }
        if let Some(title) = plugin_defaults.get("title") {
            fill_seeded_title(tx, asset_id, filename, title, added_to_library_at)?;
        }
    }
    let mut defaults = vec![
        (
            "title".to_string(),
            serde_json::Value::String(filename.to_string()),
        ),
        ("favorite".to_string(), serde_json::Value::Bool(false)),
        (
            "type".to_string(),
            serde_json::Value::String(extension.to_string()),
        ),
        ("rating".to_string(), serde_json::json!(0)),
        (
            "comment".to_string(),
            serde_json::Value::String(String::new()),
        ),
        ("link".to_string(), serde_json::Value::String(String::new())),
        ("tagGroups".to_string(), serde_json::json!([])),
        (
            "addedToLibraryAt".to_string(),
            serde_json::Value::String(added_to_library_at.to_string()),
        ),
    ];
    if let Some(file_created_at) = file_created_at {
        defaults.push((
            "fileCreatedAt".to_string(),
            serde_json::Value::String(file_created_at.to_string()),
        ));
    }
    if let Some(primary_color) = palette.first() {
        defaults.push((
            "color".to_string(),
            serde_json::Value::String(primary_color.clone()),
        ));
        defaults.push(("palette".to_string(), serde_json::json!(palette)));
    }
    for (key, value) in defaults {
        if overwrite_existing
            && !plugin_defaults.is_some_and(|defaults| defaults.contains_key(&key))
        {
            tx.execute(
                r#"
                INSERT OR REPLACE INTO metadata (asset_id, key, value_type, value_json, version, updated_at)
                VALUES (?1, ?2, ?3, ?4, 1, ?5)
                "#,
                params![
                    asset_id,
                    key,
                    infer_value_type(&value),
                    value.to_string(),
                    added_to_library_at
                ],
            )?;
        } else {
            tx.execute(
                r#"
                INSERT OR IGNORE INTO metadata (asset_id, key, value_type, value_json, version, updated_at)
                VALUES (?1, ?2, ?3, ?4, 1, ?5)
                "#,
                params![
                    asset_id,
                    key,
                    infer_value_type(&value),
                    value.to_string(),
                    added_to_library_at
                ],
            )?;
        }
    }
    Ok(())
}

pub(super) fn upsert_metadata_value(
    connection: &Connection,
    asset_id: &str,
    key: &str,
    value: &serde_json::Value,
) -> Result<(), rusqlite::Error> {
    let now = now_rfc3339();
    connection.execute(
        r#"
        INSERT INTO metadata (asset_id, key, value_type, value_json, version, updated_at)
        VALUES (?1, ?2, ?3, ?4, 1, ?5)
        ON CONFLICT(asset_id, key)
        DO UPDATE SET
          value_type = excluded.value_type,
          value_json = excluded.value_json,
          version = metadata.version + 1,
          updated_at = excluded.updated_at
        "#,
        params![
            asset_id,
            key,
            infer_value_type(value),
            value.to_string(),
            now
        ],
    )?;
    Ok(())
}

pub(super) fn delete_metadata_value(
    connection: &Connection,
    asset_id: &str,
    key: &str,
) -> Result<(), rusqlite::Error> {
    connection.execute(
        "DELETE FROM metadata WHERE asset_id = ?1 AND key = ?2",
        params![asset_id, key],
    )?;
    Ok(())
}

pub(super) fn sync_thumbnail_palette_metadata(
    connection: &Connection,
    asset_id: &str,
    thumbnail_path: Option<&str>,
) -> Result<(), rusqlite::Error> {
    let Some(thumbnail_path) = thumbnail_path else {
        return delete_metadata_value(connection, asset_id, "thumbnailPalette");
    };

    let colors = extract_thumbnail_palette(Path::new(thumbnail_path)).map_err(|error| {
        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
            std::io::ErrorKind::Other,
            error,
        )))
    })?;
    if colors.is_empty() {
        return delete_metadata_value(connection, asset_id, "thumbnailPalette");
    }

    upsert_metadata_value(
        connection,
        asset_id,
        "thumbnailPalette",
        &serde_json::json!(colors),
    )
}

pub(super) fn extract_thumbnail_palette(path: &Path) -> Result<Vec<String>, String> {
    // 缓存里的缩略图都叫 .jpg，从来源或旧版本拷来的可能是 PNG：按内容认格式，不按扩展名。
    let image = image::ImageReader::open(path)
        .and_then(|reader| reader.with_guessed_format())
        .map_err(image::ImageError::IoError)
        .and_then(|reader| reader.decode())
        .map_err(|error| format!("thumbnail palette error: {error}"))?;
    let thumbnail = image.thumbnail(48, 48).to_rgb8();
    if thumbnail.width() == 0 || thumbnail.height() == 0 {
        return Ok(Vec::new());
    }

    let mut buckets = HashMap::<u16, (u64, u64, u64, usize)>::new();
    for pixel in thumbnail.pixels() {
        let [r, g, b] = pixel.0;
        let key = (((r as u16) >> 4) << 8) | (((g as u16) >> 4) << 4) | ((b as u16) >> 4);
        let entry = buckets.entry(key).or_insert((0, 0, 0, 0));
        entry.0 += r as u64;
        entry.1 += g as u64;
        entry.2 += b as u64;
        entry.3 += 1;
    }

    let mut ranked = buckets
        .into_values()
        .filter(|(_, _, _, count)| *count > 0)
        .map(|(r, g, b, count)| {
            (
                count,
                (r / count as u64) as u8,
                (g / count as u64) as u8,
                (b / count as u64) as u8,
            )
        })
        .collect::<Vec<_>>();
    ranked.sort_by(|left, right| right.0.cmp(&left.0));

    let mut palette = Vec::new();
    for (_, r, g, b) in ranked {
        if palette
            .iter()
            .any(|(pr, pg, pb)| color_distance_sq((r, g, b), (*pr, *pg, *pb)) < 720)
        {
            continue;
        }
        palette.push((r, g, b));
        if palette.len() == 5 {
            break;
        }
    }

    if palette.is_empty() {
        let mut totals = (0_u64, 0_u64, 0_u64, 0_u64);
        for pixel in thumbnail.pixels() {
            let [r, g, b] = pixel.0;
            totals.0 += r as u64;
            totals.1 += g as u64;
            totals.2 += b as u64;
            totals.3 += 1;
        }
        if totals.3 > 0 {
            palette.push((
                (totals.0 / totals.3) as u8,
                (totals.1 / totals.3) as u8,
                (totals.2 / totals.3) as u8,
            ));
        }
    }

    Ok(palette
        .into_iter()
        .map(|(r, g, b)| format!("#{r:02X}{g:02X}{b:02X}"))
        .collect())
}

pub(super) fn color_distance_sq(left: (u8, u8, u8), right: (u8, u8, u8)) -> i32 {
    let dr = left.0 as i32 - right.0 as i32;
    let dg = left.1 as i32 - right.1 as i32;
    let db = left.2 as i32 - right.2 as i32;
    dr * dr + dg * dg + db * db
}

/// 入库时标题种的是文件名，插件后来读出真正的标题时换掉它；用户改过的不动。
/// 认不认空着和采纳候选时一样（[`candidate_field_vacant`]）。
fn fill_seeded_title(
    tx: &Transaction<'_>,
    asset_id: &str,
    filename: &str,
    title: &serde_json::Value,
    now: &str,
) -> Result<(), rusqlite::Error> {
    let seeded: Option<String> = tx
        .query_row(
            "SELECT value_json FROM metadata WHERE asset_id = ?1 AND key = 'title'",
            params![asset_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(seeded) = seeded else {
        return Ok(());
    };
    let current = BTreeMap::from([("title".to_string(), parse_json_column(&seeded)?)]);
    if candidate_field_vacant(&current, filename, "title") {
        tx.execute(
            "UPDATE metadata SET value_type = ?2, value_json = ?3, version = version + 1, updated_at = ?4 WHERE asset_id = ?1 AND key = 'title'",
            params![asset_id, infer_value_type(title), title.to_string(), now],
        )?;
    }
    Ok(())
}
