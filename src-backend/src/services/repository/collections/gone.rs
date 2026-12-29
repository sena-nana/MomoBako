//! 从回收站彻底删掉以后，素材在合集里的位置和手动次序也去掉。
//!
//! 素材的记录还在（历史要看），所以不能靠记录没了来认：删以前和删以后各看一遍回收站，少了的那几处从哪来的，
//! 停在那里的已删除记录就是。

use super::*;

/// 删以前回收站里各样东西该放回哪。
pub(in super::super) struct TrashContents {
    homes: Vec<String>,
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
                .collect(),
            None => {
                let entries = manifest.entries.into_iter();
                entries.map(|entry| entry.original_path).collect()
            }
        };
        Ok(Self { homes })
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
