//! 从回收站彻底删掉以后，素材在合集里的位置和手动次序也去掉，文件夹的编号不再认回来。
//!
//! 素材的记录还在（历史要看），所以不能靠记录没了来认：删以前和删以后各看一遍回收站，少了的那几处从哪来的，
//! 停在那里的已删除记录就是。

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

    /// 删完以后调用。同一处删过几次、别的一次还在回收站里的，分不清是哪一次的，留着。
    pub(in super::super) fn forget(
        self,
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
