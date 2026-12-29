//! 播放集里的一项、快捷入口、进度和自定义封面在操作记录里的样子。合并重复时跟着素材换到留下的那份上，都能撤。

use super::*;
use crate::services::repository::operation::{Named, RecordKind, Row, Site};
use serde_json::Value;

/// 播放集里的一项，`id` 是 `<播放集编号>/<这一项的编号>`。
pub(in super::super) static PLAYLIST_ITEM: RecordKind = RecordKind {
    name: "playlistItem",
    sparse: false,
    read: |_, connection, id| {
        read_row(
            connection,
            "SELECT asset_id AS assetId, sort_order AS sortOrder, added_at AS addedAt
             FROM playlist_items WHERE playlist_item_id = ?1",
            playlist_item(id)?.1,
        )
    },
    write: write_playlist_item,
    named: |site, connection, id, row| {
        let now = (PLAYLIST_ITEM.read)(site, connection, id)?;
        let asset_id = [now.as_ref(), row]
            .into_iter()
            .flatten()
            .find_map(|row| text(row, "assetId"));
        Named::asset(connection, &asset_id.unwrap_or_default())
    },
};

/// 一个快捷入口，`id` 是它的编号。
pub(in super::super) static SHORTCUT: RecordKind = RecordKind {
    name: "shortcut",
    sparse: false,
    read: |_, connection, id| {
        read_row(
            connection,
            "SELECT label, target_kind AS targetKind, target_path AS targetPath,
                    target_id AS targetId, sort_order AS sortOrder, created_at AS createdAt
             FROM repository_shortcuts WHERE shortcut_id = ?1",
            id,
        )
    },
    write: write_shortcut,
    named: |site, connection, id, row| {
        let now = (SHORTCUT.read)(site, connection, id)?;
        let label = [now.as_ref(), row]
            .into_iter()
            .flatten()
            .find_map(|row| text(row, "label"));
        Ok(Named::Other(format!(
            "快捷入口「{}」",
            label.unwrap_or_default()
        )))
    },
};

/// 一件素材看到、听到哪里了，`id` 是素材编号。
pub(in super::super) static PROGRESS: RecordKind = RecordKind {
    name: "progress",
    sparse: false,
    read: |_, connection, id| {
        read_row(
            connection,
            "SELECT status, percent, position_ms AS positionMs, duration_ms AS durationMs,
                    position_label AS positionLabel, last_opened_at AS lastOpenedAt
             FROM asset_progress WHERE asset_id = ?1",
            id,
        )
    },
    write: write_progress,
    named: |_, connection, id, _| Named::asset(connection, id),
};

/// 用户给一件素材换的封面，`id` 是素材编号。只记图在哪，图留在缩略图目录里，撤销不删它。
pub(in super::super) static COVER: RecordKind = RecordKind {
    name: "cover",
    sparse: false,
    read: |_, connection, id| {
        read_row(
            connection,
            "SELECT cover.thumbnail_path AS thumbnailPath FROM entry_thumbnails cover
             JOIN assets ON assets.repo_id = cover.repo_id AND assets.path = cover.path
             WHERE assets.asset_id = ?1 AND cover.kind = 'file' AND cover.custom != 0",
            id,
        )
    },
    write: write_cover,
    named: |_, connection, id, _| Named::asset(connection, id),
};

fn playlist_item(id: &str) -> Result<(&str, &str), String> {
    id.rsplit_once('/')
        .ok_or_else(|| format!("操作记录里少了播放集编号：{id}"))
}

fn text(row: &Row, key: &str) -> Option<String> {
    row.get(key).and_then(Value::as_str).map(str::to_string)
}

fn number(row: &Row, key: &str) -> Option<i64> {
    row.get(key).and_then(Value::as_i64)
}

/// 读一行，列名照查询里起的，空着的列不放进去。
fn read_row(connection: &Connection, sql: &str, id: &str) -> Result<Option<Row>, String> {
    let read = || {
        let mut statement = connection.prepare_cached(sql)?;
        let names: Vec<_> = statement
            .column_names()
            .into_iter()
            .map(str::to_string)
            .collect();
        statement
            .query_row([id], |row| {
                let mut found = Row::new();
                for (at, name) in names.iter().enumerate() {
                    let value = match row.get_ref(at)? {
                        rusqlite::types::ValueRef::Integer(value) => value.into(),
                        rusqlite::types::ValueRef::Real(value) => value.into(),
                        rusqlite::types::ValueRef::Text(_) => row.get::<_, String>(at)?.into(),
                        _ => continue,
                    };
                    found.insert(name.clone(), value);
                }
                Ok(found)
            })
            .optional()
    };
    read().map_err(db_error)
}

fn write_playlist_item(
    site: &Site<'_>,
    tx: &Transaction<'_>,
    id: &str,
    _: Option<&Row>,
    row: Option<&Row>,
) -> Result<(), String> {
    let (playlist_id, item_id) = playlist_item(id)?;
    let Some(row) = row else {
        return tx
            .execute(
                "DELETE FROM playlist_items WHERE playlist_item_id = ?1",
                [item_id],
            )
            .map(|_| ())
            .map_err(db_error);
    };
    let there = |sql: &str, values: &[&dyn rusqlite::ToSql]| {
        tx.prepare_cached(sql)
            .and_then(|mut statement| statement.exists(values))
            .map_err(db_error)
    };
    if !there(
        "SELECT 1 FROM playlists WHERE playlist_id = ?1",
        &[&playlist_id],
    )? {
        return Err("播放集已经不在了".to_string());
    }
    let asset_id = text(row, "assetId").unwrap_or_default();
    // 后来又加进去过的，不能有两项。
    if there(
        "SELECT 1 FROM playlist_items
         WHERE playlist_id = ?1 AND asset_id = ?2 AND playlist_item_id != ?3",
        &[&playlist_id, &asset_id, &item_id],
    )? {
        return Err("播放集里已经有这一件了".to_string());
    }
    tx.execute(
        "INSERT INTO playlist_items (
           playlist_item_id, repo_id, playlist_id, asset_id, sort_order, added_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(playlist_item_id) DO UPDATE SET
           asset_id = excluded.asset_id, sort_order = excluded.sort_order,
           added_at = excluded.added_at",
        params![
            item_id,
            site.library(),
            playlist_id,
            asset_id,
            number(row, "sortOrder").unwrap_or_default(),
            text(row, "addedAt").unwrap_or_else(now_rfc3339),
        ],
    )
    .map(|_| ())
    .map_err(db_error)
}

fn write_shortcut(
    site: &Site<'_>,
    tx: &Transaction<'_>,
    id: &str,
    _: Option<&Row>,
    row: Option<&Row>,
) -> Result<(), String> {
    let Some(row) = row else {
        return tx
            .execute(
                "DELETE FROM repository_shortcuts WHERE shortcut_id = ?1",
                [id],
            )
            .map(|_| ())
            .map_err(db_error);
    };
    tx.execute(
        "INSERT INTO repository_shortcuts (
           shortcut_id, repo_id, label, target_kind, target_path, target_id, sort_order, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(shortcut_id) DO UPDATE SET
           label = excluded.label, target_kind = excluded.target_kind,
           target_path = excluded.target_path, target_id = excluded.target_id,
           sort_order = excluded.sort_order, created_at = excluded.created_at",
        params![
            id,
            site.library(),
            text(row, "label").unwrap_or_default(),
            text(row, "targetKind").unwrap_or_default(),
            text(row, "targetPath"),
            text(row, "targetId"),
            number(row, "sortOrder").unwrap_or_default(),
            text(row, "createdAt").unwrap_or_else(now_rfc3339),
        ],
    )
    .map(|_| ())
    .map_err(db_error)
}

fn write_progress(
    site: &Site<'_>,
    tx: &Transaction<'_>,
    id: &str,
    _: Option<&Row>,
    row: Option<&Row>,
) -> Result<(), String> {
    let Some(row) = row else {
        return tx
            .execute("DELETE FROM asset_progress WHERE asset_id = ?1", [id])
            .map(|_| ())
            .map_err(db_error);
    };
    tx.execute(
        "INSERT INTO asset_progress (
           asset_id, repo_id, status, percent, position_ms, duration_ms, position_label,
           last_opened_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(asset_id) DO UPDATE SET
           status = excluded.status, percent = excluded.percent,
           position_ms = excluded.position_ms, duration_ms = excluded.duration_ms,
           position_label = excluded.position_label, last_opened_at = excluded.last_opened_at",
        params![
            id,
            site.library(),
            text(row, "status").unwrap_or_default(),
            row.get("percent").and_then(Value::as_f64).unwrap_or(0.0),
            number(row, "positionMs"),
            number(row, "durationMs"),
            text(row, "positionLabel"),
            text(row, "lastOpenedAt").unwrap_or_else(now_rfc3339),
        ],
    )
    .map(|_| ())
    .map_err(db_error)
}

/// 封面按路径存，素材改过名、挪过地方的写到现在的位置上。从封面取的颜色跟着换。
fn write_cover(
    site: &Site<'_>,
    tx: &Transaction<'_>,
    id: &str,
    _: Option<&Row>,
    row: Option<&Row>,
) -> Result<(), String> {
    let (path, own) = tx
        .query_row(
            "SELECT path, thumbnail_path FROM assets WHERE asset_id = ?1",
            [id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()
        .map_err(db_error)?
        .ok_or("素材已经不在了")?;
    let cover = row.and_then(|row| text(row, "thumbnailPath"));
    match &cover {
        Some(cover) if !Path::new(cover).is_file() => {
            return Err("那张封面已经不在了".to_string());
        }
        Some(cover) => {
            upsert_entry_thumbnail_record(tx, site.library(), &path, "file", cover, true)
        }
        None => remove_entry_thumbnail_record(tx, site.library(), &path, "file"),
    }
    .map_err(db_error)?;
    let shown = cover.or(own).filter(|path| Path::new(path).is_file());
    if let Err(error) = sync_thumbnail_palette_metadata(tx, id, shown.as_deref()) {
        crate::app_log!(
            "warn",
            "repository.duplicates",
            "coverColorsFailed",
            "换了封面，但没能从里面取出颜色。",
            serde_json::json!({ "assetId": id, "error": error.to_string() })
        );
    }
    Ok(())
}
