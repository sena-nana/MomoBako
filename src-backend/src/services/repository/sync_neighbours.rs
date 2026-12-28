//! 同一个文件夹里多了或少了文件，其余的要重新问看旁边的插件：音轨旁边后来放进歌词，要补上「有歌词」。
//! 只问清单里声明了 `metadataDefaults.sameFolder` 的，一个也没有时直接划掉。
//!
//! 文件自己没变，`defaults_from` 看不出来，所以在增减素材的同一个事务里记下文件夹（`folders_to_reask`），
//! 整库同步把里面的都拿去问，问完才划掉；中断了记号还在，下次接着问。监听的增量同步和程序里的操作只记，
//! 不当场问：它们占着写锁，文件夹里可能有上万个文件。
//!
//! 每次记都换一个新记号，划掉时只划读到的那个：问插件的这段时间里又有增减的，留给下一次。

use super::*;

/// 建表，旧库补上时也用。
pub(super) const FOLDERS_TO_REASK_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS folders_to_reask (
  repo_id TEXT NOT NULL,
  path TEXT NOT NULL,
  mark TEXT NOT NULL,
  PRIMARY KEY(repo_id, path)
);
"#;

/// `path` 这个文件来了或者走了，记下它的文件夹。
pub(super) fn note_neighbours(
    connection: &Connection,
    repo_id: &LibraryKey,
    path: &str,
) -> Result<(), rusqlite::Error> {
    note_folder(connection, repo_id, folder_of(path))
}

pub(super) fn note_folder(
    connection: &Connection,
    repo_id: &LibraryKey,
    folder: &str,
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            "INSERT INTO folders_to_reask (repo_id, path, mark)
             VALUES (?1, ?2, hex(randomblob(8)))
             ON CONFLICT(repo_id, path) DO UPDATE SET mark = excluded.mark",
        )?
        .execute([repo_id.as_str(), folder])?;
    Ok(())
}

/// 记下的文件夹和它们的记号。
pub(super) fn load_noted_folders(
    connection: &Connection,
    repo_id: &LibraryKey,
) -> Result<HashMap<String, String>, rusqlite::Error> {
    connection
        .prepare_cached("SELECT path, mark FROM folders_to_reask WHERE repo_id = ?1")?
        .query_map([repo_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect()
}

/// 都问过了，划掉。
pub(super) fn settle_folders(
    connection: &Connection,
    repo_id: &LibraryKey,
    asked: &HashMap<String, String>,
) -> Result<(), rusqlite::Error> {
    let mut settle = connection.prepare_cached(
        "DELETE FROM folders_to_reask WHERE repo_id = ?1 AND path = ?2 AND mark = ?3",
    )?;
    for (path, mark) in asked {
        settle.execute([repo_id.as_str(), path, mark])?;
    }
    Ok(())
}

/// 这次有增减、又还有别的文件留着的文件夹。`gone` 说库里一条在用的路径是不是没了。
///
/// 全是新来的文件夹不用记：它们都是扫到以后才问的插件，旁边有什么已经看得见。
pub(super) fn disturbed_folders<'a>(
    files: &'a [DiscoveredFile],
    existing: &'a BTreeMap<String, ExistingAssetRecord>,
    gone: impl Fn(&str) -> bool,
) -> HashSet<&'a str> {
    let mut disturbed = files
        .iter()
        .filter(|file| {
            let record = existing.get(&file.relative_path);
            !file.is_virtual && record.is_none_or(|record| record.status == "deleted")
        })
        .map(|file| folder_of(&file.relative_path))
        .collect::<HashSet<_>>();
    let mut staying = Vec::new();
    for (path, record) in existing {
        if record.is_virtual || record.status == "deleted" {
            continue;
        }
        if gone(path) {
            disturbed.insert(folder_of(path));
        } else {
            staying.push(folder_of(path));
        }
    }
    if disturbed.is_empty() {
        return disturbed;
    }
    let staying = staying.into_iter().collect::<HashSet<_>>();
    disturbed.retain(|folder| staying.contains(folder));
    disturbed
}

/// 文件所在的文件夹，最上层是空的。
pub(super) fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}
