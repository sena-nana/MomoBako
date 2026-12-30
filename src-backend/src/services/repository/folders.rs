//! 文件夹记录和文件夹编号，两张表只在这里改。
//!
//! `directories` 是扫描结果，全量同步照扫到的改。说明、规则、条件、顺序这些用户加上去的东西不能
//! 跟着丢，所以认 `folder_ids` 里的编号，不认路径。在程序里改名、移动，或者同步器认出整个文件夹
//! 换了地方时，编号跟着走；文件夹不见了，编号留着并记下时间，同一条路径回来时还是它。

use super::*;

/// 扫到的文件夹和库里记着的差在哪里。
pub(super) struct FolderChanges<'a> {
    /// 新的、修改时间变了的，和库里原来的样子。
    written: Vec<(&'a DirectoryRecord, Option<&'a DirectoryRecord>)>,
    /// 没扫到的。
    gone: Vec<&'a DirectoryRecord>,
    /// 扫到的，不分大小写。
    spelled: HashSet<String>,
}

/// 写完以后：有没有动过，几个因为别人同时在改先留着。
#[derive(Default)]
pub(super) struct FolderOutcome {
    pub(super) changed: bool,
    pub(super) contested: usize,
}

impl<'a> FolderChanges<'a> {
    /// `known` 是扫描以前库里的。不在磁盘上的（`has_time` 为假）没有自己的修改时间，扫一次给一次现在的时间，
    /// 只差时间不算变。
    pub(super) fn between(
        known: &'a [DirectoryRecord],
        found: &'a [DirectoryRecord],
        has_time: impl Fn(&str) -> bool,
    ) -> Self {
        let mut left = known
            .iter()
            .map(|folder| (folder.path.as_str(), folder))
            .collect::<BTreeMap<_, _>>();
        let mut written = Vec::new();
        for folder in found {
            let before = left.remove(folder.path.as_str());
            let same = before.is_some_and(|before| {
                (&before.parent_path, &before.name) == (&folder.parent_path, &folder.name)
                    && (before.updated_at == folder.updated_at || !has_time(&folder.path))
            });
            if !same {
                written.push((folder, before));
            }
        }
        let spelled = found.iter().map(|folder| folder.path.to_lowercase());
        Self {
            written,
            gone: left.into_values().collect(),
            spelled: spelled.collect(),
        }
    }

    /// `held` 说的文件夹这次不动，新旧都是。
    pub(super) fn leave(&mut self, held: impl Fn(&str) -> bool) {
        self.written.retain(|(folder, _)| !held(&folder.path));
        self.gone.retain(|folder| !held(&folder.path));
    }

    /// 写进库里，只写变了的。`is_dir` 说磁盘上现在有没有它，第二个参数是这次扫到了没有；路径不对应磁盘的
    /// 资源库答不上来。
    ///
    /// 库里那一行已经不是扫描以前的样子，或者和磁盘现在的对不上，都是扫描以后有人动过，先留着。
    pub(super) fn apply(
        &self,
        tx: &Transaction<'_>,
        repo_id: &LibraryKey,
        is_dir: impl Fn(&str, bool) -> Option<bool>,
    ) -> Result<FolderOutcome, rusqlite::Error> {
        let mut outcome = FolderOutcome::default();
        let gone = self.gone.iter().map(|folder| (*folder, Some(*folder)));
        let written = self.written.iter().copied();
        let marked = written.map(|(folder, before)| (folder, before, true));
        for (folder, before, there) in marked.chain(gone.map(|(f, b)| (f, b, false))) {
            // 只改了大小写、旧写法也打得开的，磁盘上有也当没有。
            let respelled = || self.spelled.contains(&folder.path.to_lowercase());
            let now = is_dir(&folder.path, there).filter(|now| !*now || there || !respelled());
            let row = load_directory_record(tx, repo_id, &folder.path)?;
            if row.as_ref() != before || now.is_some_and(|now| now != there) {
                outcome.contested += 1;
                continue;
            }
            if there {
                write_directory(tx, repo_id, folder)?;
            } else {
                tx.prepare_cached("DELETE FROM directories WHERE repo_id = ?1 AND path = ?2")?
                    .execute([repo_id.as_str(), &folder.path])?;
            }
            outcome.changed = true;
        }
        reconcile_folder_ids(tx, repo_id)?;
        Ok(outcome)
    }
}

/// 记下一个文件夹，没有编号的给一个。和记着的一样就不写。
pub(super) fn upsert_directory_record(
    connection: &Connection,
    repo_id: &LibraryKey,
    directory: &DirectoryRecord,
) -> Result<(), rusqlite::Error> {
    if load_directory_record(connection, repo_id, &directory.path)?.as_ref() != Some(directory) {
        write_directory(connection, repo_id, directory)?;
    }
    ensure_folder_id(connection, repo_id, &directory.path)?;
    Ok(())
}

fn write_directory(
    connection: &Connection,
    repo_id: &LibraryKey,
    directory: &DirectoryRecord,
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            r#"
            INSERT INTO directories (repo_id, path, parent_path, name, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(repo_id, path)
            DO UPDATE SET
              parent_path = excluded.parent_path,
              name = excluded.name,
              updated_at = excluded.updated_at
            "#,
        )?
        .execute(params![
            repo_id,
            &directory.path,
            &directory.parent_path,
            &directory.name,
            &directory.updated_at,
        ])?;
    Ok(())
}

/// 文件夹没了，连同里面的。编号留着，等它回来。
pub(super) fn forget_directory_tree(
    connection: &Connection,
    repo_id: &LibraryKey,
    path: &str,
) -> Result<(), rusqlite::Error> {
    let (from, to) = below(path);
    connection.execute(
        "DELETE FROM directories WHERE repo_id = ?1 AND (path = ?2 OR (path >= ?3 AND path < ?4))",
        [repo_id.as_str(), path, &from, &to],
    )?;
    connection.execute(
        r#"
        UPDATE folder_ids SET missing_since = ?5
        WHERE repo_id = ?1 AND missing_since IS NULL
          AND (path = ?2 OR (path >= ?3 AND path < ?4))
        "#,
        [repo_id.as_str(), path, &from, &to, &now_rfc3339()],
    )?;
    Ok(())
}

/// 整个文件夹从 `source` 到了 `target`：编号、里面各级文件夹的编号和自定义封面跟过去。
///
/// `source` 以前删掉过、又新建了同名的时，跟着旧的那个进了回收站的不动，见 [`TrashedPlaces::went_with`]。
///
/// 改名的两半分两批报来时，旧的那半已经标成不见了，照样认：用这条路径最近的编号，里面的取同一批标的。
pub(super) fn relocate_folder(
    connection: &Connection,
    repo_id: &LibraryKey,
    source: &str,
    target: &str,
    trashed: &mut TrashedPlaces<'_>,
) -> Result<(), rusqlite::Error> {
    if source == target {
        return Ok(());
    }
    let (from, to) = below(source);
    let moving = connection
        .prepare_cached(
            r#"
            SELECT folder_id, path FROM folder_ids
            WHERE repo_id = ?1 AND missing_since IS (
                SELECT missing_since FROM folder_ids
                WHERE repo_id = ?1 AND path = ?2
                ORDER BY missing_since IS NOT NULL, missing_since DESC LIMIT 1
              )
              AND (path = ?2 OR (path >= ?3 AND path < ?4))
            "#,
        )?
        .query_map([repo_id.as_str(), source, &from, &to], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    // 里面以前删掉的文件夹也跟着改路径，和删掉的素材记录一样，放回来时还认得。改编号之前先挑好，
    // 免得拿搬了一半的位置去认。
    let missing = connection
        .prepare_cached(
            r#"
            SELECT folder_id, path FROM folder_ids
            WHERE repo_id = ?1 AND missing_since IS NOT NULL AND path >= ?2 AND path < ?3
            "#,
        )?
        .query_map([repo_id.as_str(), &from, &to], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let along = moving.iter().map(|(folder_id, _)| folder_id.as_str());
    let along = along.collect::<HashSet<_>>();
    let mut missing_along = Vec::new();
    for (folder_id, path) in missing {
        if !along.contains(folder_id.as_str()) && !trashed.went_with(connection, &path, source)? {
            missing_along.push((folder_id, path));
        }
    }
    let now = now_rfc3339();
    let mut changed = Vec::new();
    for (folder_id, path) in moving {
        let path = format!("{target}{}", &path[source.len()..]);
        // 那里已经有编号的话是新建时给的，搬过来的这个才是用户认得的。
        let replaced = connection
            .prepare_cached(
                r#"
                UPDATE folder_ids SET missing_since = ?3
                WHERE repo_id = ?1 AND path = ?2 AND missing_since IS NULL
                RETURNING folder_id
                "#,
            )?
            .query_map([repo_id.as_str(), &path, &now], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        changed.extend(replaced.into_iter().map(|folder_id| {
            let path = path.clone();
            (
                folder_id,
                RecordedFolder {
                    path,
                    missing: true,
                },
            )
        }));
        connection.execute(
            "UPDATE folder_ids SET path = ?2, last_seen_at = ?3, missing_since = NULL WHERE folder_id = ?1",
            [&folder_id, &path, &now],
        )?;
        let missing = false;
        changed.push((folder_id, RecordedFolder { path, missing }));
    }
    for (folder_id, path) in missing_along {
        let path = format!("{target}{}", &path[source.len()..]);
        connection.execute(
            "UPDATE folder_ids SET path = ?2 WHERE folder_id = ?1",
            [&folder_id, &path],
        )?;
        let missing = true;
        changed.push((folder_id, RecordedFolder { path, missing }));
    }
    trashed.follow(changed);
    connection.execute(
        r#"
        UPDATE OR REPLACE entry_thumbnails
        SET path = ?5 || substr(path, length(?2) + 1)
        WHERE repo_id = ?1 AND (path = ?2 OR (path >= ?3 AND path < ?4))
        "#,
        [repo_id.as_str(), source, &from, &to, target],
    )?;
    Ok(())
}

/// 这条路径现在的编号，没有时给一个。以前在这里不见了的文件夹回来了，还用原来的编号；
/// 从回收站彻底清掉了的不算，那是新的一个。
pub(super) fn ensure_folder_id(
    connection: &Connection,
    repo_id: &LibraryKey,
    path: &str,
) -> Result<Option<String>, rusqlite::Error> {
    if path.is_empty() {
        return Ok(None);
    }
    if let Some(folder_id) = folder_id_at(connection, repo_id, path)? {
        return Ok(Some(folder_id));
    }
    let now = now_rfc3339();
    let returned = connection
        .prepare_cached(
            r#"
            UPDATE folder_ids SET missing_since = NULL, last_seen_at = ?3
            WHERE folder_id = (
              SELECT folder_id FROM folder_ids
              WHERE repo_id = ?1 AND path = ?2 AND missing_since IS NOT NULL
                AND folder_id NOT IN (SELECT folder_id FROM purged_folders)
              ORDER BY missing_since DESC LIMIT 1
            )
            RETURNING folder_id
            "#,
        )?
        .query_row([repo_id.as_str(), path, &now], |row| {
            row.get::<_, String>(0)
        })
        .optional()?;
    if returned.is_some() {
        return Ok(returned);
    }
    let digest = sha256_hex(&[repo_id.as_bytes(), path.as_bytes(), now.as_bytes()]);
    let folder_id = format!("fld-{}", safe_prefix(&digest, 24));
    connection
        .prepare_cached(
            "INSERT INTO folder_ids (folder_id, repo_id, path, last_seen_at) VALUES (?1, ?2, ?3, ?4)",
        )?
        .execute(params![folder_id, repo_id, path, now])?;
    Ok(Some(folder_id))
}

/// 不见了、还认得回来的文件夹：编号和路径。
pub(super) fn missing_folders(
    connection: &Connection,
    repo_id: &LibraryKey,
) -> Result<Vec<(String, String)>, rusqlite::Error> {
    connection
        .prepare_cached(
            "SELECT folder_id, path FROM folder_ids
             WHERE repo_id = ?1 AND missing_since IS NOT NULL
               AND folder_id NOT IN (SELECT folder_id FROM purged_folders)",
        )?
        .query_map([repo_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect()
}

/// 彻底清掉了的文件夹，编号以后不再认回来，说明和里面的次序也去掉。
pub(super) fn purge_folders(
    connection: &Connection,
    repo_id: &LibraryKey,
    folder_ids: &[String],
) -> Result<(), rusqlite::Error> {
    for folder_id in folder_ids {
        connection.execute(
            "INSERT OR IGNORE INTO purged_folders (folder_id) VALUES (?1)",
            [folder_id],
        )?;
        let key = [repo_id.as_str(), folder_id];
        connection.execute(
            "DELETE FROM folder_info WHERE repo_id = ?1 AND folder_id = ?2",
            key,
        )?;
        connection.execute(
            "DELETE FROM placements
             WHERE repo_id = ?1 AND container_kind = 'folder' AND container_id = ?2",
            key,
        )?;
    }
    Ok(())
}

/// 给几个文件夹换路径：`moved` 是编号和现在的路径，互相换了名字的也对。
///
/// 里面各级各有各的编号，都在 `moved` 里，所以只管自己。先全部腾开再放，免得两个挤在一条路径上。
pub(super) fn move_ids(
    connection: &Connection,
    repo_id: &LibraryKey,
    moved: &[(String, String)],
) -> Result<(), rusqlite::Error> {
    let now = now_rfc3339();
    let mut covers = Vec::new();
    for (folder_id, _) in moved {
        let from = connection
            .prepare_cached(
                "UPDATE folder_ids SET missing_since = ?2 WHERE folder_id = ?1 RETURNING path",
            )?
            .query_row([folder_id, &now], |row| row.get::<_, String>(0))
            .optional()?;
        // 自定义封面按路径记，跟着走。
        let cover = connection
            .prepare_cached(
                "DELETE FROM entry_thumbnails WHERE repo_id = ?1 AND path = ?2 AND kind = 'directory'
                 RETURNING thumbnail_path, custom",
            )?
            .query_row(params![repo_id, from], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
            })
            .optional()?;
        covers.push(cover);
    }
    for ((folder_id, path), cover) in moved.iter().zip(covers) {
        // 那里已经有编号的话是新建时给的，来源认得的这个才是用户认得的。
        connection
            .prepare_cached(
                "UPDATE folder_ids SET missing_since = ?3
                 WHERE repo_id = ?1 AND path = ?2 AND missing_since IS NULL",
            )?
            .execute([repo_id.as_str(), path, &now])?;
        connection
            .prepare_cached(
                "UPDATE folder_ids SET path = ?2, last_seen_at = ?3, missing_since = NULL
                 WHERE folder_id = ?1",
            )?
            .execute([folder_id, path, &now])?;
        if let Some((cover, custom)) = cover {
            upsert_entry_thumbnail_record(connection, repo_id, path, "directory", &cover, custom)?;
        }
    }
    Ok(())
}

/// 这条路径现在的编号。
pub(super) fn folder_id_at(
    connection: &Connection,
    repo_id: &LibraryKey,
    path: &str,
) -> Result<Option<String>, rusqlite::Error> {
    connection
        .prepare_cached(
            "SELECT folder_id FROM folder_ids WHERE repo_id = ?1 AND path = ?2 AND missing_since IS NULL",
        )?
        .query_row([repo_id.as_str(), path], |row| row.get(0))
        .optional()
}

/// 编号记着的文件夹路径。它现在不在也算：里面删掉的东西和它自己都往这里放回，才不会分开。
pub(super) struct RecordedFolder {
    pub(super) path: String,
    pub(super) missing: bool,
}

/// 全部编号和记着的路径，一次读出来，成批算位置时用。
pub(super) fn recorded_folders(
    connection: &Connection,
    repo_id: &LibraryKey,
) -> Result<HashMap<String, RecordedFolder>, rusqlite::Error> {
    connection
        .prepare_cached(
            "SELECT folder_id, path, missing_since IS NOT NULL FROM folder_ids WHERE repo_id = ?1",
        )?
        .query_map([repo_id], |row| {
            let (path, missing) = (row.get(1)?, row.get(2)?);
            Ok((row.get(0)?, RecordedFolder { path, missing }))
        })?
        .collect()
}

/// 从 `original` 删掉的东西现在该放回哪里：`folder` 是当时所在的文件夹现在记着的路径，没有记过编号的是原路径。
pub(super) fn home_in(folder: Option<&str>, original: &str) -> String {
    match folder {
        Some(folder) => join_relative_path(folder, operation::entry_name(original)),
        None => original.to_string(),
    }
}

/// 只算一项时用的 [`home_in`]，按文件夹编号查。
pub(super) fn home_now(
    connection: &Connection,
    repo_id: &LibraryKey,
    folder_id: Option<&str>,
    original: &str,
) -> Result<String, rusqlite::Error> {
    let folder = match folder_id {
        Some(folder_id) => connection
            .prepare_cached("SELECT path FROM folder_ids WHERE repo_id = ?1 AND folder_id = ?2")?
            .query_row([repo_id.as_str(), folder_id], |row| row.get::<_, String>(0))
            .optional()?,
        None => None,
    };
    Ok(home_in(folder.as_deref(), original))
}

/// 让编号和 `directories` 对上：没见过的给编号，不见了的记下时间。
pub(super) fn reconcile_folder_ids(
    connection: &Connection,
    repo_id: &LibraryKey,
) -> Result<(), rusqlite::Error> {
    connection.execute(
        r#"
        UPDATE folder_ids SET missing_since = ?2
        WHERE repo_id = ?1 AND missing_since IS NULL AND NOT EXISTS (
          SELECT 1 FROM directories d WHERE d.repo_id = ?1 AND d.path = folder_ids.path
        )
        "#,
        [repo_id.as_str(), &now_rfc3339()],
    )?;
    let unnumbered = connection
        .prepare(
            r#"
            SELECT path FROM directories d
            WHERE repo_id = ?1 AND path != '' AND NOT EXISTS (
              SELECT 1 FROM folder_ids f
              WHERE f.repo_id = ?1 AND f.path = d.path AND f.missing_since IS NULL
            )
            "#,
        )?
        .query_map([repo_id], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for path in unnumbered {
        ensure_folder_id(connection, repo_id, &path)?;
    }
    Ok(())
}

/// 文件夹里面的路径落在这个区间。写成区间能用上索引，名字里有 `%`、`_` 也不会认错。
pub(super) fn below(path: &str) -> (String, String) {
    (format!("{path}/"), format!("{path}0"))
}
