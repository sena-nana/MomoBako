//! Repository metadata, revision and event synchronization helpers.

use super::*;

/// 把元数据整份换成 `target`，写一条修订。
///
/// 每一项的来源按 `origins` 写。换回来的记成等着重读：那时的值可能是文件换内容以前读的，下次同步核对一遍。
/// 以前的修订没有记来源（`origins` 为空）时，值没变的保留现在的来源，换回旧值的当成用户填的。
pub(super) fn apply_revision_state(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    asset_id: &str,
    target: &serde_json::Value,
    origins: Option<&Origins>,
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
        let member_before = MetadataState::load(tx, &target_asset_id)?;
        // 没变的值保留原来的修改时间：收听状态要靠它和播放时间比先后，撤销别的字段不能算改过状态。
        let known = load_known_rows(tx, &target_asset_id)?;
        // 代表哪个文件夹要看文件在哪，互为别名的几个素材各写各的。
        let mut target_map = target_map.clone();
        if target_asset_id != asset_id {
            target_map.remove(whole_folder::FOLDER_LEVELS_KEY);
            if let Some(levels) = known.get(whole_folder::FOLDER_LEVELS_KEY) {
                target_map.insert(whole_folder::FOLDER_LEVELS_KEY.into(), levels.value.clone());
            }
        }
        asset_store::replace_metadata(
            tx,
            &target_asset_id,
            target_map.iter().map(|(key, value)| {
                let kept = known.get(key).filter(|kept| kept.value == *value);
                let filled_by = match (origins, kept) {
                    (Some(origins), _) => origins.get(key).map(String::as_str),
                    (None, kept) => kept.and_then(|kept| kept.filled_by.as_deref()),
                };
                let same = kept.filter(|kept| kept.filled_by.as_deref() == filled_by);
                asset_store::MetadataRow {
                    key,
                    value,
                    at: kept.map_or(&now, |kept| &kept.updated_at),
                    filled_by,
                    stale: same.map_or_else(|| can_be_reread(key, filled_by), |same| same.stale),
                }
            }),
        )?;
        if target_map.contains_key("tagGroups") {
            asset_store::replace_tags(
                tx,
                &target_asset_id,
                &metadata_tags_from_tag_groups(target_map.get("tagGroups")),
            )?;
        }

        let version = asset_store::bump_asset_version(tx, &target_asset_id, &now)?;
        let after = MetadataState {
            values: target_map,
            origins: MetadataState::load(tx, &target_asset_id)?.origins,
        };
        let revision = NewRevision {
            repo_id,
            asset_id: &target_asset_id,
            version,
            at: &now,
            operation,
            source,
        };
        record_revision(tx, &revision, member_before, after)?;
    }

    Ok(())
}

/// 恢复以前库里的一行，值没变的原样留着。
struct KnownRow {
    value: serde_json::Value,
    updated_at: String,
    filled_by: Option<String>,
    stale: bool,
}

fn load_known_rows(
    tx: &Transaction<'_>,
    asset_id: &str,
) -> Result<HashMap<String, KnownRow>, rusqlite::Error> {
    tx.prepare_cached(
        "SELECT key, value_json, updated_at, filled_by, stale FROM metadata WHERE asset_id = ?1",
    )?
    .query_map([asset_id], |row| {
        Ok((
            row.get(0)?,
            KnownRow {
                value: parse_json_column(&row.get::<_, String>(1)?)?,
                updated_at: row.get(2)?,
                filled_by: row.get(3)?,
                stale: row.get(4)?,
            },
        ))
    })?
    .collect()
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

/// 把来源条目里允许公开的字段照写到元数据，记成来源插件 `source_plugin` 填的。
/// 这些字段每次同步都以来源为准，不看以前是谁填的；只有在线条目有来源条目，界面上不能改它们的元数据。
pub(super) fn sync_mirrored_source_metadata(
    connection: &Connection,
    asset_id: &str,
    source_plugin: &str,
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
            asset_store::fill_metadata(
                connection,
                asset_id,
                key,
                &value,
                source_plugin,
                &now_rfc3339(),
            )?;
        }
    }
    Ok(())
}

/// 网易云目录缓存的内容，什么时候读的不算。
const NETEASE_CACHE_TABLES: [(&str, &str); 2] = [
    ("netease_directory_cache", "directory_path, total_entries"),
    (
        "netease_directory_entries",
        "directory_path, order_index, path, name, kind, extension, size_bytes, modified_at, is_virtual, provider_id, provider_item_id, source_payload_json, local_absolute_path",
    ),
];

/// 全量同步带来了网易云目录的最新内容：不一样才重写。一样的只在快过半个有效期时续上，免得浏览时又去联网。
pub(super) fn refresh_netease_directory_cache(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    files: &[DiscoveredFile],
) -> Result<(), rusqlite::Error> {
    let changed = rewrite_if_different(tx, repo_id, &NETEASE_CACHE_TABLES, || {
        rebuild_netease_directory_cache(tx, repo_id, files)
    })?;
    if changed {
        return Ok(());
    }
    let half = time::Duration::seconds(browser::NETEASE_DIRECTORY_CACHE_TTL_SECS / 2);
    let old = (OffsetDateTime::now_utc() - half)
        .format(&Rfc3339)
        .map_err(|error| sync_sql_error(error.to_string()))?;
    tx.execute(
        "UPDATE netease_directory_cache SET refreshed_at = ?3
         WHERE repo_id = ?1 AND refreshed_at < ?2",
        params![repo_id, old, now_rfc3339()],
    )?;
    Ok(())
}

fn rebuild_netease_directory_cache(
    connection: &Connection,
    repo_id: &LibraryKey,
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

pub(super) fn insert_event(
    tx: &Transaction<'_>,
    repo: &RepositoryRecord,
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
            repo.library,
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
    plugin_defaults: Option<&FileDefaults>,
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
    plugin_defaults: Option<&FileDefaults>,
    overwrite_existing: bool,
) -> Result<(), rusqlite::Error> {
    if let Some(plugin_defaults) = plugin_defaults {
        for (key, filled) in &plugin_defaults.fields {
            let by = Some(filled.by.as_str());
            asset_store::seed_metadata(tx, asset_id, key, &filled.value, by, added_to_library_at)?;
        }
        if let Some(title) = plugin_defaults.fields.get("title") {
            fill_seeded_title(tx, asset_id, title, added_to_library_at)?;
        }
        for by in &plugin_defaults.partial {
            asset_store::owe_metadata(tx, asset_id, by)?;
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
        // 主色和色板是宿主从画面里取的，标题是文件名，别的是通用的初值。
        let by = match key.as_str() {
            "color" | "palette" => Some(HOST_ORIGIN),
            "title" => Some(FILENAME_ORIGIN),
            _ => None,
        };
        if overwrite_existing
            && !plugin_defaults.is_some_and(|defaults| defaults.fields.contains_key(&key))
        {
            asset_store::reset_metadata(tx, asset_id, &key, &value, by, added_to_library_at)?;
        } else {
            asset_store::seed_metadata(tx, asset_id, &key, &value, by, added_to_library_at)?;
        }
    }
    Ok(())
}

pub(super) fn sync_thumbnail_palette_metadata(
    connection: &Connection,
    asset_id: &str,
    thumbnail_path: Option<&str>,
) -> Result<(), rusqlite::Error> {
    let Some(thumbnail_path) = thumbnail_path else {
        return asset_store::remove_metadata(connection, asset_id, THUMBNAIL_PALETTE);
    };

    let colors = extract_thumbnail_palette(Path::new(thumbnail_path)).map_err(|error| {
        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
            std::io::ErrorKind::Other,
            error,
        )))
    })?;
    if colors.is_empty() {
        return asset_store::remove_metadata(connection, asset_id, THUMBNAIL_PALETTE);
    }

    asset_store::fill_metadata(
        connection,
        asset_id,
        THUMBNAIL_PALETTE,
        &serde_json::json!(colors),
        HOST_ORIGIN,
        &now_rfc3339(),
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

/// 入库时标题种的是文件名（[`FILENAME_ORIGIN`]），插件后来读出真正的标题时换掉它。只认来源不比文字：
/// 用户自己写成文件名或清空的没有来源，不动。
fn fill_seeded_title(
    tx: &Transaction<'_>,
    asset_id: &str,
    title: &FilledField,
    now: &str,
) -> Result<(), rusqlite::Error> {
    let seeded: bool = tx
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM metadata
             WHERE asset_id = ?1 AND key = 'title' AND filled_by = ?2)",
        )?
        .query_row([asset_id, FILENAME_ORIGIN], |row| row.get(0))?;
    if seeded {
        asset_store::fill_metadata(tx, asset_id, "title", &title.value, title.by.as_str(), now)?;
    }
    Ok(())
}
