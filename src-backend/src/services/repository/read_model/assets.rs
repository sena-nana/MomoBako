//! 修订记录、元数据字段与资源详情、摘要的读取。

use super::*;
use crate::services::repository::progress::{load_progress, overlay_progress_entries};

/// 最近的 30 条修订，新的在前，给详情的修改历史用。
pub(in super::super) fn load_revision_entries(
    connection: &Connection,
    asset_id: &str,
) -> Result<Vec<RevisionEntry>, rusqlite::Error> {
    let mut stmt = connection.prepare(
        r#"
        SELECT revision_id, asset_id, timestamp, operation, before_json, after_json, source
        FROM revisions
        WHERE asset_id = ?1
        ORDER BY timestamp DESC, rowid DESC
        LIMIT 30
        "#,
    )?;

    let rows = stmt.query_map([asset_id], revision_from_row)?;
    rows.collect::<Result<Vec<_>, _>>()
}

pub(in super::super) fn load_metadata_fields(
    connection: &Connection,
) -> Result<Vec<String>, rusqlite::Error> {
    let mut stmt = connection.prepare(
        r#"
        SELECT DISTINCT key
        FROM metadata
        ORDER BY key COLLATE NOCASE
        "#,
    )?;

    let rows = stmt.query_map([], |row| row.get(0))?;
    rows.collect::<Result<Vec<_>, _>>()
}

pub(in super::super) fn load_asset_detail_from_connection(
    connection: &Connection,
    repo_id: &LibraryKey,
    asset_id: &str,
    kinds: &AssetKinds,
    session_id: &str,
) -> Result<AssetDetail, rusqlite::Error> {
    let mut summary = load_asset_summary(connection, repo_id, asset_id)?
        .ok_or_else(|| rusqlite::Error::QueryReturnedNoRows)?;
    WholeFolders::load(connection, repo_id, kinds)?.state_folder(
        connection,
        repo_id,
        &mut summary,
    )?;
    let asset_kind = kinds.resolve(
        &summary.extension,
        &load_metadata_map(connection, asset_id)?,
    );
    let mut metadata = normalize_metadata_entries(load_metadata_entries(connection, asset_id)?);
    overlay_progress_entries(connection, asset_id, &mut metadata)?;
    let revisions = load_revision_entries(connection, asset_id)?;
    let (can_undo, can_redo) =
        operation::load_asset_availability(connection, repo_id, session_id, asset_id)?;

    Ok(AssetDetail {
        summary,
        asset_kind,
        metadata,
        revisions,
        can_undo,
        can_redo,
        progress: load_progress(connection, asset_id)?,
    })
}

pub(in super::super) fn load_asset_summary(
    connection: &Connection,
    repo_id: &LibraryKey,
    asset_id: &str,
) -> Result<Option<AssetSummary>, rusqlite::Error> {
    connection
        .query_row(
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
            WHERE a.repo_id = ?1 AND a.asset_id = ?2
            "#,
            params![repo_id, asset_id],
            |row| {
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
            },
        )
        .optional()?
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
                let tags = load_tags(connection, &asset_id)?;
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
        .transpose()
}

pub(in super::super) fn load_asset_summary_from_transaction(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    asset_id: &str,
) -> Result<Option<AssetSummary>, rusqlite::Error> {
    let base = tx
        .query_row(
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
            WHERE a.repo_id = ?1 AND a.asset_id = ?2
            "#,
            params![repo_id, asset_id],
            |row| {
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
            },
        )
        .optional()?;

    let Some((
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
    )) = base
    else {
        return Ok(None);
    };

    let mut tag_stmt = tx.prepare(
        r#"
        SELECT tag
        FROM tags
        WHERE asset_id = ?1
        ORDER BY normalized_tag COLLATE NOCASE
        "#,
    )?;
    let tag_rows = tag_stmt.query_map([asset_id.as_str()], |row| row.get(0))?;
    let tags = tag_rows.collect::<Result<Vec<String>, _>>()?;

    Ok(Some(AssetSummary {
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
    }))
}
