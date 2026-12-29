//! 并过、改过名的标签：旧名字指向哪个新名字，程序写进来的旧名字怎么换。
//!
//! 指向永远只有一步：再改名时，指着旧名字的一起改指新的。用户自己打的旧名字不换，由界面拿 [`resolve_tag`] 问他。

use super::records::{put, tag_row};
use super::*;

/// 这个资源库里全部的指向。程序写标签以前都过一遍它。
pub(in super::super) fn pointers(
    connection: &Connection,
    repo_id: &LibraryKey,
) -> Result<Renames, rusqlite::Error> {
    pointing(connection, repo_id).map(Renames::pointers)
}

/// 每个指向：旧名字（小写）和它指的新名字。
pub(super) fn pointing(
    connection: &Connection,
    repo_id: &LibraryKey,
) -> Result<Vec<(String, String)>, rusqlite::Error> {
    connection
        .prepare_cached(
            "SELECT normalized, merged_into FROM tag_info
             WHERE repo_id = ?1 AND merged_into IS NOT NULL ORDER BY 1",
        )
        .and_then(|mut statement| {
            let rows = statement.query_map([repo_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
            rows.collect()
        })
}

/// 已经有的标签里和这个小写名字相同的，照标签一览里的写法；没有时是空的。
pub(super) fn known_as(
    connection: &Connection,
    repo_id: &LibraryKey,
    key: &str,
) -> Result<Option<String>, String> {
    connection
        .prepare_cached(
            "SELECT COALESCE(
               (SELECT m.tag FROM tag_group_members m
                JOIN tag_groups g ON g.repo_id = m.repo_id AND g.tag_group_id = m.tag_group_id
                WHERE m.repo_id = ?1 AND m.normalized_tag = ?2
                ORDER BY g.sort_order, g.name COLLATE NOCASE LIMIT 1),
               (SELECT MIN(t.tag) FROM tags t JOIN assets a ON a.asset_id = t.asset_id
                WHERE a.repo_id = ?1 AND t.normalized_tag = ?2 AND a.status != 'deleted'))",
        )
        .and_then(|mut statement| statement.query_row(params![repo_id, key], |row| row.get(0)))
        .map_err(db_error)
}

/// `since` 以后才有的指向。
pub(super) fn pointing_since(
    connection: &Connection,
    repo_id: &LibraryKey,
    since: &str,
) -> Result<Vec<(String, String)>, String> {
    // 存着的时间末尾的零是去掉的，不能照文字比。
    let read = |time: &str| OffsetDateTime::parse(time, &Rfc3339).ok();
    let since = read(since);
    let rows = connection
        .prepare_cached(
            "SELECT normalized, merged_into, updated_at FROM tag_info
             WHERE repo_id = ?1 AND merged_into IS NOT NULL ORDER BY 1",
        )
        .and_then(|mut statement| {
            let rows = statement.query_map([repo_id], |row| {
                Ok(((row.get(0)?, row.get(1)?), row.get::<_, String>(2)?))
            })?;
            rows.collect::<Result<Vec<_>, _>>()
        })
        .map_err(db_error)?;
    let newer = rows.into_iter().filter(|(_, at)| read(at) > since);
    Ok(newer.map(|(pointer, _)| pointer).collect())
}

/// 用户打的名字是不是并过的旧名字。
pub(in super::super) fn resolve_tag(
    state: &RepositoryState,
    repo_id: &str,
    name: &str,
) -> Result<ResolvedTag, String> {
    let (repo, connection) = open_repository(state, repo_id)?;
    let name = valid_tag(name)?;
    let merged_into = pointers(&connection, &repo.library)
        .map_err(db_error)?
        .points_at(&name);
    Ok(ResolvedTag { name, merged_into })
}

/// 用户就要用这个旧名字：不再指向别处，它又是一个普通的标签。
pub(in super::super) fn keep_tag(
    state: &RepositoryState,
    repo_id: &str,
    name: &str,
) -> Result<TagEditResponse, String> {
    let name = valid_tag(name)?;
    let shown = name.clone();
    let mut operation = Operation::begin(
        state,
        repo_id,
        state.desktop_origin(),
        OperationKind::Tag,
        move |_| format!("把「{shown}」当成单独的标签"),
    )?;
    let library = operation.repo().library.clone();
    operation.change_records(|tx, touched| {
        refuse_busy(tx, &library, &[&name], None)?;
        let key = tag_key(&name);
        let mut row = tag_row(tx, &library, &key)?.unwrap_or_default();
        row.merged_into = None;
        put(tx, touched, &TAG_INFO, &key, row.into_row())
    })?;
    let operation_id = operation.finish(None)?;
    Ok(TagEditResponse {
        operation_id,
        group_id: None,
    })
}

/// 没做完的改动。
pub(super) struct Unfinished {
    pub change_id: String,
    pub operation_id: String,
    pub from: Vec<String>,
    pub into: Option<String>,
    pub failures: Vec<TagChangeFailure>,
}

pub(super) fn unfinished(
    connection: &Connection,
    repo_id: &LibraryKey,
) -> Result<Vec<Unfinished>, String> {
    let rows = connection
        .prepare_cached(
            "SELECT change_id, operation_id, from_json, into_name, failures_json
             FROM tag_changes WHERE repo_id = ?1 ORDER BY rowid",
        )
        .and_then(|mut statement| {
            let rows = statement.query_map([repo_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })?;
            rows.collect::<Result<Vec<_>, _>>()
        })
        .map_err(db_error)?;
    rows.into_iter()
        .map(|(change_id, operation_id, from, into, failures)| {
            Ok(Unfinished {
                change_id,
                operation_id,
                from: serde_json::from_str(&from).map_err(json_error)?,
                into,
                failures: serde_json::from_str(&failures).map_err(json_error)?,
            })
        })
        .collect()
}

/// 这几个名字里有还没改完的，就先不让别的改动碰。`own` 是正在接着做的那件自己。
pub(super) fn refuse_busy(
    connection: &Connection,
    repo_id: &LibraryKey,
    names: &[&String],
    own: Option<&str>,
) -> Result<(), String> {
    let names = names
        .iter()
        .map(|name| tag_key(name))
        .collect::<HashSet<_>>();
    for change in unfinished(connection, repo_id)? {
        if own == Some(change.change_id.as_str()) {
            continue;
        }
        let mut touched = change.from.iter().chain(&change.into);
        if let Some(name) = touched.find(|name| names.contains(&tag_key(name))) {
            return Err(format!("「{name}」上次还没改完，先接着做完，或者撤销它"));
        }
    }
    Ok(())
}

/// 撤掉一件事时，它没做完的部分也不要了。返回是不是没做完。
pub(in super::super) fn forget_change_of(
    connection: &Connection,
    operation_id: &str,
) -> Result<bool, String> {
    connection
        .execute(
            "DELETE FROM tag_changes WHERE operation_id = ?1",
            [operation_id],
        )
        .map(|removed| removed > 0)
        .map_err(db_error)
}
