//! 文件夹的说明、图标、颜色和「手动排」开没开。认文件夹编号，改名、移动以后还在。
//!
//! 挂载的资源库里来源也会给一份，存在 `source_*`，同步只换它们。用户写的盖在上面，一样一样地盖。

use super::*;
use crate::services::repository::operation::{Named, RecordKind, Row, Touched};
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
    .and_then(|_| drop_empty(tx, library))
    .map(|_| ())
    .map_err(db_error)
}

/// 文件夹的编号，没有时给一个；最外层是空的。不在的文件夹不给。
pub(super) fn folder_id_for(
    connection: &Connection,
    library: &LibraryKey,
    path: &str,
) -> Result<String, String> {
    if path.is_empty() {
        return Ok(String::new());
    }
    let there = connection
        .prepare_cached("SELECT 1 FROM directories WHERE repo_id = ?1 AND path = ?2")
        .and_then(|mut statement| statement.exists(params![library, path]))
        .map_err(db_error)?;
    let folder_id = match there {
        true => folders::ensure_folder_id(connection, library, path).map_err(db_error)?,
        false => None,
    };
    folder_id.ok_or_else(|| format!("文件夹已经不在了：{path}"))
}

/// 只读的 [`folder_id_for`]：还没有编号的文件夹返回一个不会有东西的编号，里面自然什么都没排过。
pub(super) fn known_folder_id(
    connection: &Connection,
    library: &LibraryKey,
    path: &str,
) -> Result<Option<String>, rusqlite::Error> {
    if path.is_empty() {
        return Ok(Some(String::new()));
    }
    let known = folders::folder_id_at(connection, library, path)?;
    Ok(Some(known.unwrap_or_else(|| "unknown".to_string())))
}

/// 有说明、图标、颜色或者按手动排的全部文件夹，按路径取，用户写的已经盖在来源给的上面。
pub(super) fn list_folder_info(
    state: &RepositoryState,
    repo_id: &str,
) -> Result<BTreeMap<String, FolderInfo>, String> {
    let (repo, connection) = open_repository(state, repo_id)?;
    let covered = |own: Option<String>, source: Option<String>| {
        own.or(source).filter(|text| !text.is_empty())
    };
    let found = connection
        .prepare_cached(
            "SELECT COALESCE(f.path, ''), i.note, i.source_note, i.icon, i.source_icon,
                    i.color, i.source_color, i.manual_order
             FROM folder_info i
             LEFT JOIN folder_ids f ON f.repo_id = i.repo_id AND f.folder_id = i.folder_id
             WHERE i.repo_id = ?1
               AND (i.folder_id = '' OR (f.path IS NOT NULL AND f.missing_since IS NULL))",
        )
        .and_then(|mut statement| {
            statement
                .query_map([&repo.library], |row| {
                    let info = FolderInfo {
                        note: covered(row.get(1)?, row.get(2)?),
                        icon: covered(row.get(3)?, row.get(4)?),
                        color: covered(row.get(5)?, row.get(6)?),
                        manual_order: row.get(7)?,
                    };
                    Ok((row.get(0)?, info))
                })?
                .collect::<Result<BTreeMap<_, _>, _>>()
        });
    let mut found = found.map_err(db_error)?;
    found.retain(|_, info| *info != FolderInfo::default());
    Ok(found)
}

/// 改一个文件夹的说明、图标、颜色，交回改完的样子。
///
/// 去掉原来有的要存一个空文本：盖住来源给的，再导入一次也不补回来。写得和来源的一样就不存，来源以后换了还跟着换。
pub(super) fn set_folder_info(
    state: &RepositoryState,
    request: FolderInfoRequest,
) -> Result<FolderInfo, String> {
    let path = normalize_directory_path(&request.path)?;
    let (repo, connection) = open_repository(state, &request.repo_id)?;
    let folder_id = folder_id_for(&connection, &repo.library, &path)?;
    drop(connection);
    let name = match operation::entry_name(&path) {
        "" => &repo.summary.name,
        name => name,
    };
    let sentence = match (&request.note, &request.icon, &request.color) {
        (Some(_), None, None) => format!("改了文件夹「{name}」的说明"),
        (None, _, _) => format!("换了文件夹「{name}」的图标"),
        _ => format!("改了文件夹「{name}」的说明和图标"),
    };
    let origin = state.desktop_origin();
    let kind = OperationKind::FolderInfo;
    let mut operation = Operation::begin(state, &request.repo_id, origin, kind, move |_| {
        sentence.clone()
    })?;
    operation.change_records(|tx, touched| {
        let library = touched.site().library();
        touched.touch(tx, &FOLDER_INFO, &folder_id)?;
        let mut row = read_row(library, tx, &folder_id)?.unwrap_or_default();
        for (key, source_column, given) in [
            ("note", "source_note", &request.note),
            ("icon", "source_icon", &request.icon),
            ("color", "source_color", &request.color),
        ] {
            let Some(given) = given else {
                continue;
            };
            let given = given.trim();
            let source = tx
                .query_row(
                    &format!(
                        "SELECT {source_column} FROM folder_info WHERE repo_id = ?1 AND folder_id = ?2"
                    ),
                    params![library, folder_id],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()
                .map_err(db_error)?
                .flatten();
            // 来源没给、用户也没写过的，写成空的还是没有写过。
            let untouched = given.is_empty() && source.is_none() && !row.contains_key(key);
            if untouched || source.as_deref() == Some(given) {
                row.remove(key);
            } else {
                row.insert(key.to_string(), json!(given));
            }
        }
        write_row(library, tx, &folder_id, Some(&row))
    })?;
    operation.finish(None)?;
    let mut infos = list_folder_info(state, &request.repo_id)?;
    Ok(infos.remove(&path).unwrap_or_default())
}

/// 导入时给文件夹补上说明、图标、颜色，用户已经写了的不换。
pub(super) fn fill(
    tx: &Transaction<'_>,
    touched: &mut Touched<'_>,
    path: &str,
    fields: [(&str, &Option<String>); 3],
) -> Result<(), String> {
    if fields.iter().all(|(_, value)| value.is_none()) {
        return Ok(());
    }
    let library = touched.site().library();
    let folder_id = folder_id_for(tx, library, path)?;
    touched.touch(tx, &FOLDER_INFO, &folder_id)?;
    let mut row = read_row(library, tx, &folder_id)?.unwrap_or_default();
    for (key, value) in fields {
        if let Some(value) = value {
            row.entry(key.to_string()).or_insert_with(|| json!(value));
        }
    }
    write_row(library, tx, &folder_id, Some(&row))
}

/// 来源给的那几列，和内容有关的。
pub(super) const SOURCE_COLUMNS: (&str, &str) = (
    "folder_info",
    "folder_id, source_folder_id, source_note, source_icon, source_color",
);

/// 来源认得的文件夹，现在换了路径的：编号跟过去，里面用户写的都还在。要在写文件夹清单以前调用，不然新路径
/// 会先得到一个新编号。交回有没有动过。
pub(super) fn follow_source(
    tx: &Transaction<'_>,
    library: &LibraryKey,
    folders: &BTreeMap<String, SourceFolderInfo>,
) -> Result<bool, rusqlite::Error> {
    let mut places = HashMap::<&str, Option<&str>>::new();
    for (path, info) in folders {
        if let Some(id) = info.id.as_deref() {
            // 来源里两个文件夹用了同一个编号，认不出哪个是哪个。
            let once = places.contains_key(id).then_some(None);
            places.insert(id, once.unwrap_or(Some(path)));
        }
    }
    let moved = tx
        .prepare_cached(
            "SELECT i.source_folder_id, i.folder_id, f.path, f.missing_since IS NULL
             FROM folder_info i
             JOIN folder_ids f ON f.repo_id = i.repo_id AND f.folder_id = i.folder_id
             WHERE i.repo_id = ?1 AND i.source_folder_id IS NOT NULL",
        )?
        .query_map([library], |row| {
            let place = places.get(row.get::<_, String>(0)?.as_str()).copied();
            let (path, there) = (row.get::<_, String>(2)?, row.get::<_, bool>(3)?);
            let place = place.flatten().filter(|to| !there || *to != path);
            Ok(place.map(|to| Ok((row.get(1)?, to.to_string()))))
        })?
        .filter_map(Result::transpose)
        .map(|found| found.and_then(|found| found))
        .collect::<Result<Vec<_>, rusqlite::Error>>()?;
    folders::move_ids(tx, library, &moved)?;
    Ok(!moved.is_empty())
}

/// 换上来源这一次给的说明、图标、颜色，用户写的不动。
pub(super) fn replace_source(
    tx: &Transaction<'_>,
    library: &LibraryKey,
    folders: &BTreeMap<String, SourceFolderInfo>,
) -> Result<(), rusqlite::Error> {
    tx.execute(
        "UPDATE folder_info SET source_folder_id = NULL, source_note = NULL, source_icon = NULL,
           source_color = NULL
         WHERE repo_id = ?1",
        [library],
    )?;
    let now = now_rfc3339();
    for (path, info) in folders {
        if *info == SourceFolderInfo::default() {
            continue;
        }
        let folder_id = folders::ensure_folder_id(tx, library, path)?.unwrap_or_default();
        tx.prepare_cached(
            "INSERT INTO folder_info
               (repo_id, folder_id, source_note, source_icon, source_color, updated_at,
                source_folder_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(repo_id, folder_id) DO UPDATE SET
               source_folder_id = excluded.source_folder_id,
               source_note = excluded.source_note, source_icon = excluded.source_icon,
               source_color = excluded.source_color",
        )?
        .execute(params![
            library, folder_id, info.note, info.icon, info.color, now, info.id
        ])?;
    }
    drop_empty(tx, library).map(|_| ())
}

/// 什么都没有的行去掉。
fn drop_empty(tx: &Transaction<'_>, library: &LibraryKey) -> Result<usize, rusqlite::Error> {
    tx.execute(
        "DELETE FROM folder_info WHERE repo_id = ?1 AND manual_order = 0
           AND COALESCE(note, icon, color, source_folder_id, source_note, source_icon,
             source_color) IS NULL",
        [library],
    )
}

/// 开、关「按手动排的次序看」。
pub(super) fn set_manual(
    tx: &Transaction<'_>,
    touched: &mut Touched<'_>,
    folder_id: &str,
    on: bool,
) -> Result<(), String> {
    let library = touched.site().library();
    touched.touch(tx, &FOLDER_INFO, folder_id)?;
    let mut row = read_row(library, tx, folder_id)?.unwrap_or_default();
    match on {
        true => row.insert("manualOrder".to_string(), json!(true)),
        false => row.remove("manualOrder"),
    };
    write_row(library, tx, folder_id, Some(&row))
}
