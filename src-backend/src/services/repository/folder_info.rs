//! 文件夹的说明、图标、颜色和「手动排」开没开。认文件夹编号，改名、移动以后还在。
//!
//! 挂载的资源库里来源也会给一份，存在 `source_*`，同步只换它们。用户写的盖在上面，一样一样地盖。

use super::*;
use crate::services::repository::operation::{Named, RecordKind, Row};
use serde_json::{json, Value};

/// 用户写的那几列，`id` 是文件夹编号，最外层是空的。来源给的不算，同步换了它们不挡着撤销。
pub(super) static FOLDER_INFO: RecordKind = RecordKind {
    name: "folderInfo",
    sparse: false,
    read: |site, connection, id| read_row(site.library(), connection, id),
    write: |site, tx, id, _, row| write_row(site.library(), tx, id, row),
    named: |site, connection, id, _| {
        let path = connection
            .query_row(
                "SELECT path FROM folder_ids WHERE repo_id = ?1 AND folder_id = ?2",
                params![site.library(), id],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_error)?;
        Ok(match path {
            Some(path) => Named::Entry {
                path,
                is_folder: true,
            },
            None => Named::Other(site.repo.summary.name.clone()),
        })
    },
};

/// 用户什么也没写过的当没有这一行。
fn read_row(
    library: &LibraryKey,
    connection: &Connection,
    folder_id: &str,
) -> Result<Option<Row>, String> {
    let row = connection
        .prepare_cached(
            "SELECT note, icon, color, manual_order FROM folder_info
             WHERE repo_id = ?1 AND folder_id = ?2",
        )
        .and_then(|mut statement| {
            statement
                .query_row(params![library, folder_id], |row| {
                    let text = |index| row.get::<_, Option<String>>(index);
                    let columns = [
                        ("note", json!(text(0)?)),
                        ("icon", json!(text(1)?)),
                        ("color", json!(text(2)?)),
                        ("manualOrder", json!(row.get::<_, bool>(3)?.then_some(true))),
                    ];
                    Ok(columns
                        .into_iter()
                        .filter(|(_, value)| !value.is_null())
                        .map(|(key, value)| (key.to_string(), value))
                        .collect::<Row>())
                })
                .optional()
        })
        .map_err(db_error)?;
    Ok(row.filter(|row| !row.is_empty()))
}

/// 写用户的那几列，都空了而来源也没有给的整行去掉。
fn write_row(
    library: &LibraryKey,
    tx: &Transaction<'_>,
    folder_id: &str,
    row: Option<&Row>,
) -> Result<(), String> {
    let text = |key| row.and_then(|row| row.get(key)).and_then(Value::as_str);
    let manual = row.is_some_and(|row| row.get("manualOrder") == Some(&json!(true)));
    tx.execute(
        "INSERT INTO folder_info (repo_id, folder_id, note, icon, color, manual_order, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(repo_id, folder_id) DO UPDATE SET
           note = excluded.note, icon = excluded.icon, color = excluded.color,
           manual_order = excluded.manual_order, updated_at = excluded.updated_at",
        params![
            library,
            folder_id,
            text("note"),
            text("icon"),
            text("color"),
            manual,
            now_rfc3339()
        ],
    )
    .and_then(|_| {
        tx.execute(
            "DELETE FROM folder_info
             WHERE repo_id = ?1 AND folder_id = ?2 AND manual_order = 0
               AND COALESCE(note, icon, color, source_note, source_icon, source_color) IS NULL",
            params![library, folder_id],
        )
    })
    .map(|_| ())
    .map_err(db_error)
}
