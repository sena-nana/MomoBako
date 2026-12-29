//! 从回收站彻底删掉以后，素材在合集里的位置和手动次序也去掉，文件夹的编号不再认回来。
//!
//! 素材的记录还在（历史要看），所以不能靠记录没了来认：删以前和删以后各看一遍回收站，少了的那几处从哪来的，
//! 停在那里的已删除记录就是。
//!
//! 磁盘和库不能一起改，所以删以前先把要忘掉什么记进 `trash_purges`（[`TrashContents::register`]），忘掉时一起去掉。
//! 断在中间的，下次收拾断掉的事、同步以前由 [`settle_purges`] 接着忘：只忘真的不在回收站里的。

use super::*;

/// 删以前回收站里各样东西该放回哪。
pub(in super::super) struct TrashContents {
    homes: Vec<String>,
    /// 在回收站里的文件夹，编号和原来的路径。程序外面不见的不在里面。
    folders: Vec<(String, String)>,
}

impl TrashContents {
    /// 要在动回收站以前看。`trash_path` 是这次只删的那一项，没有是整个清空。
    pub(in super::super) fn read(
        connection: &Connection,
        library: &LibraryKey,
        repo_root: &Path,
        trash_path: Option<&str>,
    ) -> Result<Self, String> {
        let manifest = load_trash_manifest_now(connection, library, repo_root)?;
        let homes = match trash_path {
            Some(path) => find_trash_manifest_entry(&manifest, path)
                .map(|entry| original_path_for_trash_path(entry, path))
                .into_iter()
                .collect::<Vec<_>>(),
            None => {
                let entries = manifest.entries.iter();
                entries.map(|entry| entry.original_path.clone()).collect()
            }
        };
        let mut folders = folders::missing_folders(connection, library).map_err(db_error)?;
        let held = HeldFolders::of(repo_root, &manifest);
        let homes_known = homes.iter().map(String::as_str).collect::<HashSet<_>>();
        folders.retain(|(_, path)| {
            upwards(path).any(|above| homes_known.contains(above)) && held.holds(path)
        });
        Ok(Self { homes, folders })
    }

    /// 动磁盘以前调用：要忘掉什么先记下，等磁盘确认写好了才返回。
    pub(in super::super) fn register(
        self,
        connection: &Connection,
        library: &LibraryKey,
    ) -> Result<Purge, String> {
        let written = serde_json::to_string(&self.homes)
            .and_then(|homes| Ok((homes, serde_json::to_string(&self.folders)?)));
        let (homes, folders) = written.map_err(|error| error.to_string())?;
        operation::set_durable(connection, true)?;
        let saved = connection.execute(
            "INSERT INTO trash_purges (repo_id, homes_json, folders_json) VALUES (?1, ?2, ?3)",
            params![library, homes, folders],
        );
        operation::set_durable(connection, false)?;
        saved.map_err(db_error)?;
        Ok(Purge {
            id: connection.last_insert_rowid(),
            contents: self,
        })
    }

    /// 忘掉已经不在回收站里的。同一处删过几次、别的一次还在回收站里的，分不清是哪一次的，留着。
    fn forget(
        &self,
        connection: &Connection,
        library: &LibraryKey,
        repo_root: &Path,
    ) -> Result<(), String> {
        let manifest = load_trash_manifest_now(connection, library, repo_root)?;
        let trash_root = repository_trash_dir(repo_root);
        let still_there = |path: &str| {
            manifest.entries.iter().any(|entry| {
                relative_suffix(path, &entry.original_path).is_some_and(|inside| {
                    trash_root
                        .join(join_relative_path(&entry.trash_path, &inside))
                        .exists()
                })
            })
        };
        let held = HeldFolders::of(repo_root, &manifest);
        let purged = self.folders.iter().filter(|(_, path)| !held.holds(path));
        let purged = purged.map(|(id, _)| id.clone()).collect::<Vec<_>>();
        folders::purge_folders(connection, library, &purged).map_err(db_error)?;
        // 程序外面不见的（盘没插上）记着时间，还可能回来，不算。
        let trashed = connection
            .prepare_cached(
                "SELECT asset_id, path FROM assets
                 WHERE repo_id = ?1 AND status = 'deleted' AND missing_since IS NULL
                   AND asset_id IN (SELECT asset_id FROM placements WHERE repo_id = ?1)",
            )
            .and_then(|mut statement| {
                statement
                    .query_map([library], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })?
                    .collect::<Result<Vec<_>, _>>()
            })
            .map_err(db_error)?;
        for (asset_id, path) in trashed {
            let was_here = self
                .homes
                .iter()
                .any(|home| trash_path_matches_or_descends(&path, home));
            if was_here && !still_there(&path) {
                connection
                    .prepare_cached("DELETE FROM placements WHERE repo_id = ?1 AND asset_id = ?2")
                    .and_then(|mut statement| statement.execute(params![library, asset_id]))
                    .map_err(db_error)?;
            }
        }
        Ok(())
    }
}

/// 记下了的一次彻底删除。
pub(in super::super) struct Purge {
    id: i64,
    contents: TrashContents,
}

impl Purge {
    /// 磁盘上删完以后调用：忘掉删了的，和那条记录一起。
    pub(in super::super) fn finish(
        self,
        connection: &Connection,
        library: &LibraryKey,
        repo_root: &Path,
    ) -> Result<(), String> {
        #[cfg(test)]
        test_support::operation_crash_point("purged");
        let tx = connection.unchecked_transaction().map_err(db_error)?;
        self.settle(&tx, library, repo_root)?;
        tx.commit().map_err(db_error)
    }

    fn settle(
        &self,
        connection: &Connection,
        library: &LibraryKey,
        repo_root: &Path,
    ) -> Result<(), String> {
        self.contents.forget(connection, library, repo_root)?;
        connection
            .execute("DELETE FROM trash_purges WHERE purge_id = ?1", [self.id])
            .map(|_| ())
            .map_err(db_error)
    }
}

/// 上次从回收站彻底删到一半断掉的，接着忘掉。绝大多数时候一条也没有，只查一次表。
///
/// 要在认文件夹、放回东西以前调用：同名的新文件夹一旦认回了旧编号，就分不开了。
pub(in super::super) fn settle_purges(
    connection: &Connection,
    repo: &RepositoryRecord,
) -> Result<(), String> {
    let library = &repo.library;
    let left = connection
        .prepare_cached(
            "SELECT purge_id, homes_json, folders_json FROM trash_purges
             WHERE repo_id = ?1 ORDER BY purge_id",
        )
        .and_then(|mut statement| {
            statement
                .query_map([library], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<Result<Vec<(i64, String, String)>, _>>()
        })
        .map_err(db_error)?;
    let repo_root = Path::new(&repo.summary.path);
    // 资源库所在的盘没插上时看不出回收站里还有什么。
    if left.is_empty() || !repo_root.is_dir() {
        return Ok(());
    }
    for (id, homes, folders) in left {
        let read = |text: &str| format!("清回收站的记录读不出来：{text}");
        let homes = serde_json::from_str(&homes).map_err(|error| read(&error.to_string()))?;
        let mut folders: Vec<(String, String)> =
            serde_json::from_str(&folders).map_err(|error| read(&error.to_string()))?;
        // 断掉以后已经认回来的，现在是用着的文件夹，不能忘。
        let missing = folders::missing_folders(connection, library).map_err(db_error)?;
        let missing = missing.into_iter().map(|(id, _)| id);
        let missing = missing.collect::<HashSet<_>>();
        folders.retain(|(id, _)| missing.contains(id));
        let contents = TrashContents { homes, folders };
        Purge { id, contents }.settle(connection, library, repo_root)?;
        crate::app_log!(
            "warn",
            "repository.trash",
            "purgeSettled",
            "上次清回收站断在半路，删掉的那些已经接着忘掉。",
            serde_json::json!({ "repoId": repo.summary.repo_id })
        );
    }
    Ok(())
}

/// 回收站里现在有哪些文件夹，按原来的路径找。
struct HeldFolders<'m> {
    trash_root: PathBuf,
    entries: HashMap<&'m str, Vec<&'m str>>,
}

impl<'m> HeldFolders<'m> {
    fn of(repo_root: &Path, manifest: &'m TrashManifest) -> Self {
        let mut entries = HashMap::<_, Vec<_>>::new();
        for entry in &manifest.entries {
            let places = entries.entry(entry.original_path.as_str()).or_default();
            places.push(entry.trash_path.as_str());
        }
        Self {
            trash_root: repository_trash_dir(repo_root),
            entries,
        }
    }

    /// 原来在 `path` 的文件夹是不是在回收站里，自己删的、跟着上级删的都算。
    fn holds(&self, path: &str) -> bool {
        upwards(path).any(|above| {
            let inside = path[above.len()..].trim_start_matches('/');
            let places = self.entries.get(above).into_iter().flatten();
            let mut places =
                places.map(|place| self.trash_root.join(join_relative_path(place, inside)));
            places.any(|place| place.is_dir())
        })
    }
}

/// 它自己和各级上级。
fn upwards(path: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(path), |path| Some(path.rsplit_once('/')?.0))
}
