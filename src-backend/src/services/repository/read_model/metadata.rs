//! 资源元数据、标签、别名路径的批量读取与事务内更新。

use super::*;
use crate::services::repository::progress::{overlay_progress_maps, related_metadata_keys};

/// 用户改了元数据：写进去，记一条修订。值没变的来源也不变。
pub(in super::super) fn update_metadata_for_asset_in_transaction(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    asset_id: &str,
    metadata: &BTreeMap<String, serde_json::Value>,
    source: &str,
) -> Result<(), rusqlite::Error> {
    write_in_transaction(tx, repo_id, asset_id, metadata, None, source)
}

/// 收进来时带着的元数据：`origins` 里的字段记成是谁填的，别的都是用户的，插件先填过一样的也算用户的。
pub(in super::super) fn write_metadata_for_asset_in_transaction(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    asset_id: &str,
    metadata: &BTreeMap<String, serde_json::Value>,
    origins: &Origins,
    source: &str,
) -> Result<(), rusqlite::Error> {
    write_in_transaction(tx, repo_id, asset_id, metadata, Some(origins), source)
}

fn write_in_transaction(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    asset_id: &str,
    metadata: &BTreeMap<String, serde_json::Value>,
    origins: Option<&Origins>,
    source: &str,
) -> Result<(), rusqlite::Error> {
    let target_asset_ids = load_alias_member_asset_ids(tx, repo_id, asset_id)?;
    let sync_tags = metadata.contains_key("tagGroups");
    let synced_tags = if sync_tags {
        metadata_tags_from_tag_groups(metadata.get("tagGroups"))
    } else {
        Vec::new()
    };
    let now = now_rfc3339();
    for target_asset_id in target_asset_ids {
        let before = MetadataState::load(tx, &target_asset_id)?;
        for (key, value) in metadata {
            // 代表哪个文件夹要看文件在哪，不写给别名。
            if key == whole_folder::FOLDER_LEVELS_KEY && target_asset_id != asset_id {
                continue;
            }
            let Some(origins) = origins else {
                asset_store::put_metadata(tx, &target_asset_id, key, value, &now)?;
                continue;
            };
            let by = origins.get(key).map(String::as_str);
            // 拿文件名顶上的标题不盖插件已经读出来的；用户起的名字照样盖。
            let known = before
                .origins
                .get(key)
                .filter(|_| by == Some(FILENAME_ORIGIN));
            if known.is_some_and(|by| by != FILENAME_ORIGIN) {
                continue;
            }
            asset_store::fill_metadata(tx, &target_asset_id, key, value, by, &now)?;
        }
        if sync_tags {
            asset_store::replace_tags(tx, &target_asset_id, &synced_tags)?;
        }
        let version = asset_store::bump_asset_version(tx, &target_asset_id, &now)?;
        let revision = NewRevision {
            repo_id,
            asset_id: &target_asset_id,
            version,
            at: &now,
            operation: "metadata.updated",
            source,
        };
        let after = MetadataState::load(tx, &target_asset_id)?;
        record_revision(tx, &revision, before, after)?;
    }
    Ok(())
}

pub(in super::super) fn load_assets(
    connection: &Connection,
    repo_id: &LibraryKey,
    only: Option<&[String]>,
) -> Result<Vec<AssetSummary>, rusqlite::Error> {
    let (among, only) = among("a.asset_id", only);
    // 只读一部分时要按编号找；`+` 让 `repo_id` 不走索引，不然会把整个库翻一遍。
    let (repo, order) = if among.is_empty() {
        (
            "a.repo_id",
            "ORDER BY a.modified_at DESC, a.filename COLLATE NOCASE",
        )
    } else {
        ("+a.repo_id", "")
    };
    let mut stmt = connection.prepare(&format!(
        r#"
        SELECT
          a.asset_id,
          a.repo_id,
          a.path,
          a.filename,
          a.extension,
          a.size_bytes,
          a.status,
          a.modified_at,
          a.last_accessed_at,
          a.version,
          a.thumbnail_path,
          hm.group_id,
          hm.link_state,
          a.is_virtual,
          a.provider_id,
          a.provider_item_id,
          a.source_payload_json,
          a.local_absolute_path,
          CASE WHEN json_type(added.value_json) = 'text' THEN json_extract(added.value_json, '$') END
        FROM assets a
        LEFT JOIN hardlink_members hm ON hm.repo_id = a.repo_id AND hm.asset_id = a.asset_id
        LEFT JOIN metadata added ON added.asset_id = a.asset_id AND added.key = 'addedToLibraryAt'
        WHERE {repo} = ? AND a.status != 'deleted' {among}
        {order}
        "#
    ))?;

    let params = std::iter::once(repo_id.as_str()).chain(only.as_deref());
    let rows = stmt.query_map(rusqlite::params_from_iter(params), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, i64>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, String>(7)?,
            row.get::<_, Option<String>>(8)?,
            row.get::<_, i64>(9)?,
            row.get::<_, Option<String>>(10)?,
            row.get::<_, Option<String>>(11)?,
            row.get::<_, Option<String>>(12)?,
            row.get::<_, i64>(13)?,
            row.get::<_, Option<String>>(14)?,
            row.get::<_, Option<String>>(15)?,
            row.get::<_, Option<String>>(16)?,
            row.get::<_, Option<String>>(17)?,
            row.get::<_, Option<String>>(18)?,
        ))
    })?;

    let base_assets = rows.collect::<Result<Vec<_>, _>>()?;
    let mut tags_by_asset = load_repository_tags(connection, repo_id, only.as_deref())?;

    base_assets
        .into_iter()
        .map(
            |(
                asset_id,
                _,
                path,
                filename,
                extension,
                size_bytes,
                status,
                modified_at,
                last_accessed_at,
                version,
                thumbnail_path,
                hardlink_group_id,
                hardlink_state,
                is_virtual,
                provider_id,
                provider_item_id,
                source_payload_json,
                local_absolute_path,
                added_to_library_at,
            )| {
                let tags = tags_by_asset.remove(&asset_id).unwrap_or_default();

                Ok(AssetSummary {
                    work_folder: None,
                    within_work: false,
                    added_to_library_at,
                    asset_id,
                    repo_id: repo_id.repo_id().to_string(),
                    path,
                    filename,
                    extension,
                    size_bytes,
                    size_label: format_size_label(size_bytes),
                    status,
                    modified_at,
                    last_accessed_at,
                    version,
                    tags,
                    thumbnail_path,
                    hardlink_group_id,
                    hardlink_state,
                    is_virtual: is_virtual != 0,
                    provider_id,
                    provider_item_id,
                    source_payload: parse_json_column_nullable(source_payload_json)?,
                    local_absolute_path,
                })
            },
        )
        .collect::<Result<Vec<_>, _>>()
}

/// 只读这些素材时要接在 `WHERE` 后面的条件，和它的参数。编号整份当一个 JSON 参数传，不受参数个数限制。
pub(in super::super) fn among(column: &str, only: Option<&[String]>) -> (String, Option<String>) {
    match only {
        Some(ids) => (
            format!("AND {column} IN (SELECT value FROM json_each(?))"),
            Some(serde_json::json!(ids).to_string()),
        ),
        None => (String::new(), None),
    }
}

/// 一次读出整个资源库的标签（或只读 `only` 里那些素材的），列出全部素材时不用每个文件查一次。
fn load_repository_tags(
    connection: &Connection,
    repo_id: &LibraryKey,
    only: Option<&str>,
) -> Result<HashMap<String, Vec<String>>, rusqlite::Error> {
    let (source, param) = match only {
        Some(ids) => (
            "FROM tags WHERE tags.asset_id IN (SELECT value FROM json_each(?1))",
            ids,
        ),
        None => (
            "FROM tags JOIN assets ON assets.asset_id = tags.asset_id WHERE assets.repo_id = ?1",
            repo_id.as_str(),
        ),
    };
    let mut statement = connection.prepare(&format!(
        "SELECT tags.asset_id, tags.tag {source} ORDER BY tags.normalized_tag COLLATE NOCASE"
    ))?;
    let mut rows = statement.query([param])?;
    let mut map = HashMap::<String, Vec<String>>::new();
    while let Some(row) = rows.next()? {
        map.entry(row.get(0)?).or_default().push(row.get(1)?);
    }
    Ok(map)
}

pub(in super::super) fn load_tags(
    connection: &Connection,
    asset_id: &str,
) -> Result<Vec<String>, rusqlite::Error> {
    let mut stmt = connection.prepare(
        r#"
        SELECT tag
        FROM tags
        WHERE asset_id = ?1
        ORDER BY normalized_tag COLLATE NOCASE
        "#,
    )?;

    let rows = stmt.query_map([asset_id], |row| row.get(0))?;
    rows.collect::<Result<Vec<_>, _>>()
}

pub(in super::super) fn load_metadata_entries(
    connection: &Connection,
    asset_id: &str,
) -> Result<Vec<MetadataEntry>, rusqlite::Error> {
    let mut stmt = connection.prepare(
        r#"
        SELECT key, value_type, value_json, version, updated_at
        FROM metadata
        WHERE asset_id = ?1
        ORDER BY key COLLATE NOCASE
        "#,
    )?;

    let rows = stmt.query_map([asset_id], |row| {
        let value_json: String = row.get(2)?;
        let value = parse_json_column(&value_json)?;
        Ok(MetadataEntry {
            key: row.get(0)?,
            value_type: row.get(1)?,
            value,
            version: row.get(3)?,
            updated_at: row.get(4)?,
        })
    })?;

    rows.collect::<Result<Vec<_>, _>>()
}

pub(in super::super) fn load_metadata_map(
    connection: &Connection,
    asset_id: &str,
) -> Result<BTreeMap<String, serde_json::Value>, rusqlite::Error> {
    let entries = load_metadata_entries(connection, asset_id)?;
    let mut metadata = entries
        .into_iter()
        .map(|entry| (entry.key, entry.value))
        .collect::<BTreeMap<_, _>>();
    normalize_loaded_metadata(&mut metadata);
    Ok(metadata)
}

/// 一次读出资源库里这些键的值（`None` 是全部），按素材归好，并叠上播放和阅读进度。
///
/// 有的字段要参照别的键才算得对，所以会连同那些键一起读，保证只读几个键和读全部得到的值一样。
pub(in super::super) fn load_repository_metadata(
    connection: &Connection,
    repo_id: &LibraryKey,
    keys: Option<&HashSet<String>>,
    only: Option<&[String]>,
) -> Result<HashMap<String, BTreeMap<String, serde_json::Value>>, rusqlite::Error> {
    let (among, only_param) = among("metadata.asset_id", only);
    // 只读一部分时按编号直接找；整库读才需要对着素材表筛。
    let mut sql =
        String::from("SELECT metadata.asset_id, metadata.key, metadata.value_json FROM metadata ");
    let mut values = Vec::new();
    match &only_param {
        Some(ids) => {
            sql.push_str(&format!("WHERE 1 {among}"));
            values.push(ids.as_str());
        }
        None => {
            sql.push_str(
                "JOIN assets ON assets.asset_id = metadata.asset_id
                 WHERE assets.repo_id = ? AND assets.status != 'deleted'",
            );
            values.push(repo_id.as_str());
        }
    }
    if let Some(keys) = keys {
        let keys = keys
            .iter()
            .map(String::as_str)
            .flat_map(|key| related_metadata_keys(key).iter().copied().chain([key]))
            .collect::<HashSet<_>>();
        let marks = vec!["?"; keys.len()].join(", ");
        sql.push_str(&format!(" AND metadata.key IN ({marks})"));
        values.extend(keys);
    }
    let mut statement = connection.prepare(&sql)?;
    let mut rows = statement.query(rusqlite::params_from_iter(values))?;
    let mut map = HashMap::<String, BTreeMap<String, serde_json::Value>>::new();
    while let Some(row) = rows.next()? {
        let value = parse_json_column(row.get_ref(2)?.as_str()?)?;
        let asset_id = row.get_ref(0)?.as_str()?;
        if !map.contains_key(asset_id) {
            map.insert(asset_id.to_string(), BTreeMap::new());
        }
        if let Some(metadata) = map.get_mut(asset_id) {
            metadata.insert(row.get(1)?, value);
        }
    }
    map.values_mut().for_each(normalize_loaded_metadata);
    overlay_progress_maps(connection, repo_id, only, &mut map)?;
    Ok(map)
}

pub(in super::super) fn load_metadata_maps_for_assets(
    connection: &Connection,
    asset_ids: &[String],
) -> Result<BTreeMap<String, BTreeMap<String, serde_json::Value>>, rusqlite::Error> {
    if asset_ids.is_empty() {
        return Ok(BTreeMap::new());
    }

    let (among, ids) = among("asset_id", Some(asset_ids));
    let mut stmt = connection.prepare(&format!(
        r#"
        SELECT asset_id, key, value_json
        FROM metadata
        WHERE 1 {among}
        ORDER BY key COLLATE NOCASE
        "#
    ))?;
    let rows = stmt.query_map(rusqlite::params_from_iter(ids), |row| {
        let value_json: String = row.get(2)?;
        let value = parse_json_column(&value_json)?;
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, value))
    })?;

    let mut map = BTreeMap::new();
    for row in rows {
        let (asset_id, key, value) = row?;
        map.entry(asset_id)
            .or_insert_with(BTreeMap::new)
            .insert(key, value);
    }
    for metadata in map.values_mut() {
        normalize_loaded_metadata(metadata);
    }
    Ok(map)
}

pub(in super::super) fn load_alias_paths_for_assets(
    connection: &Connection,
    repo_id: &LibraryKey,
    asset_ids: &[String],
) -> Result<BTreeMap<String, Vec<String>>, rusqlite::Error> {
    if asset_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let (among, ids) = among("asset_id", Some(asset_ids));
    let mut stmt = connection.prepare(&format!(
        r#"
        WITH selected_assets(asset_id) AS (
          SELECT asset_id FROM assets WHERE 1 {among}
        ),
        selected_groups(alias_group_id) AS (
          SELECT DISTINCT alias_group_id
          FROM asset_alias_members
          WHERE repo_id = ? AND asset_id IN (SELECT asset_id FROM selected_assets)
        )
        SELECT selected_assets.asset_id, member.path
        FROM selected_assets
        JOIN asset_alias_members selected_member
          ON selected_member.repo_id = ? AND selected_member.asset_id = selected_assets.asset_id
        JOIN asset_alias_members member
          ON member.repo_id = selected_member.repo_id
         AND member.alias_group_id = selected_member.alias_group_id
        JOIN selected_groups
          ON selected_groups.alias_group_id = member.alias_group_id
        ORDER BY member.role DESC, member.path COLLATE NOCASE
        "#
    ))?;
    let params = ids
        .as_deref()
        .into_iter()
        .chain(std::iter::once(repo_id.as_str()))
        .chain(std::iter::once(repo_id.as_str()));
    let rows = stmt.query_map(rusqlite::params_from_iter(params), |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in rows {
        let (asset_id, path) = row?;
        map.entry(asset_id).or_default().push(path);
    }
    Ok(map)
}

pub(in super::super) fn load_folder_metadata_map_for_paths(
    connection: &Connection,
    repo_id: &LibraryKey,
    paths: &[String],
) -> Result<BTreeMap<String, FolderMetadata>, rusqlite::Error> {
    if paths.is_empty() {
        return Ok(BTreeMap::new());
    }

    let placeholders = std::iter::repeat("?")
        .take(paths.len())
        .collect::<Vec<_>>()
        .join(", ");
    let mut stmt = connection.prepare(&format!(
        r#"
        SELECT path, protected, password_tip
        FROM folder_metadata
        WHERE repo_id = ?1
          AND path IN ({placeholders})
        "#
    ))?;
    let params = std::iter::once(repo_id.as_str()).chain(paths.iter().map(String::as_str));
    let rows = stmt.query_map(rusqlite::params_from_iter(params), |row| {
        Ok((
            row.get::<_, String>(0)?,
            FolderMetadata {
                protected: row.get::<_, i64>(1)? != 0,
                password_tip: row.get(2)?,
            },
        ))
    })?;
    rows.collect::<Result<BTreeMap<_, _>, _>>()
}

pub(in super::super) fn load_tags_for_assets(
    connection: &Connection,
    asset_ids: &[String],
) -> Result<BTreeMap<String, Vec<String>>, rusqlite::Error> {
    if asset_ids.is_empty() {
        return Ok(BTreeMap::new());
    }

    let placeholders = std::iter::repeat("?")
        .take(asset_ids.len())
        .collect::<Vec<_>>()
        .join(", ");
    let mut stmt = connection.prepare(&format!(
        r#"
        SELECT asset_id, tag
        FROM tags
        WHERE asset_id IN ({placeholders})
        ORDER BY normalized_tag COLLATE NOCASE
        "#
    ))?;
    let rows = stmt.query_map(rusqlite::params_from_iter(asset_ids.iter()), |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;

    let mut map = BTreeMap::new();
    for row in rows {
        let (asset_id, tag) = row?;
        map.entry(asset_id).or_insert_with(Vec::new).push(tag);
    }
    Ok(map)
}

pub(in super::super) fn load_metadata_map_from_transaction(
    tx: &Transaction<'_>,
    asset_id: &str,
) -> Result<BTreeMap<String, serde_json::Value>, rusqlite::Error> {
    let mut stmt = tx.prepare(
        r#"
        SELECT key, value_json
        FROM metadata
        WHERE asset_id = ?1
        ORDER BY key COLLATE NOCASE
        "#,
    )?;

    let rows = stmt.query_map([asset_id], |row| {
        let value_json: String = row.get(1)?;
        let value = parse_json_column(&value_json)?;
        Ok((row.get::<_, String>(0)?, value))
    })?;

    let pairs = rows.collect::<Result<Vec<_>, _>>()?;
    let mut metadata = pairs.into_iter().collect::<BTreeMap<_, _>>();
    normalize_loaded_metadata(&mut metadata);
    Ok(metadata)
}

pub(in super::super) fn normalize_loaded_metadata(
    metadata: &mut BTreeMap<String, serde_json::Value>,
) {
    let comment_is_empty = metadata
        .get("comment")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .unwrap_or_default()
        .is_empty();
    if comment_is_empty {
        if let Some(note) = metadata.get("note").and_then(|value| value.as_str()) {
            if !note.trim().is_empty() {
                metadata.insert(
                    "comment".to_string(),
                    serde_json::Value::String(note.to_string()),
                );
            }
        }
    }
}

pub(in super::super) fn normalize_metadata_entries(
    mut entries: Vec<MetadataEntry>,
) -> Vec<MetadataEntry> {
    let comment_is_empty = entries
        .iter()
        .find(|entry| entry.key == "comment")
        .and_then(|entry| entry.value.as_str())
        .map(str::trim)
        .unwrap_or_default()
        .is_empty();
    if !comment_is_empty {
        return entries;
    }
    let Some(note) = entries
        .iter()
        .find(|entry| entry.key == "note")
        .and_then(|entry| entry.value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
    else {
        return entries;
    };
    if let Some(comment) = entries.iter_mut().find(|entry| entry.key == "comment") {
        comment.value = serde_json::Value::String(note);
    } else {
        entries.push(MetadataEntry {
            key: "comment".to_string(),
            value_type: "string".to_string(),
            value: serde_json::Value::String(note),
            version: 1,
            updated_at: now_rfc3339(),
        });
        entries.sort_by(|left, right| left.key.to_lowercase().cmp(&right.key.to_lowercase()));
    }
    entries
}

pub(in super::super) fn load_alias_member_asset_ids(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    asset_id: &str,
) -> Result<Vec<String>, rusqlite::Error> {
    let alias_group_id = tx
        .query_row(
            r#"
            SELECT alias_group_id
            FROM asset_alias_members
            WHERE repo_id = ?1 AND asset_id = ?2
            "#,
            params![repo_id, asset_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?;

    let Some(alias_group_id) = alias_group_id else {
        return Ok(vec![asset_id.to_string()]);
    };

    let mut stmt = tx.prepare(
        r#"
        SELECT asset_id
        FROM asset_alias_members
        WHERE repo_id = ?1 AND alias_group_id = ?2
        ORDER BY role DESC, path COLLATE NOCASE
        "#,
    )?;
    let rows = stmt.query_map(params![repo_id, alias_group_id], |row| row.get(0))?;
    let mut asset_ids = rows.collect::<Result<Vec<String>, _>>()?;
    if !asset_ids.iter().any(|item| item == asset_id) {
        asset_ids.push(asset_id.to_string());
    }
    Ok(asset_ids)
}

pub(in super::super) fn metadata_tags_from_tag_groups(
    value: Option<&serde_json::Value>,
) -> Vec<String> {
    let mut tags = Vec::new();
    if let Some(value) = value {
        collect_metadata_tags(value, &mut tags);
    }
    let mut seen = HashSet::new();
    tags.into_iter()
        .map(|tag| tag.trim().to_string())
        .filter(|tag| !tag.is_empty())
        .filter(|tag| seen.insert(tag.to_lowercase()))
        .collect()
}

pub(in super::super) fn collect_metadata_tags(value: &serde_json::Value, tags: &mut Vec<String>) {
    match value {
        serde_json::Value::String(tag) => tags.push(tag.clone()),
        serde_json::Value::Array(items) => {
            for item in items {
                collect_metadata_tags(item, tags);
            }
        }
        serde_json::Value::Object(map) => {
            for key in ["tags", "items", "children"] {
                if let Some(value) = map.get(key) {
                    collect_metadata_tags(value, tags);
                }
            }
            if let Some(label) = map
                .get("label")
                .or_else(|| map.get("name"))
                .and_then(|value| value.as_str())
            {
                tags.push(label.to_string());
            }
        }
        _ => {}
    }
}
