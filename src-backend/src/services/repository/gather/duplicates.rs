//! 库里有没有一样的：先比大小，再比哈希。
//!
//! 索引里的哈希只在文件还是当时那个（大小、修改时间都对）时才信，不然当场重算。没有内容的文件不算重复：空文件
//! 都长一个样。文件夹整个算一件，要里面的文件一个不多、一个不少、位置和内容都一样才算有了。

use super::*;

/// 库里已有的那件。
#[derive(Debug, Clone)]
pub(super) struct Existing {
    pub(super) path: String,
    /// 文件夹没有。
    pub(super) asset_id: Option<String>,
}

/// 要换掉的那件：是哪个素材，当时是什么内容。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(in super::super) struct Superseded {
    pub(super) asset_id: String,
    pub(super) hash: String,
}

impl Superseded {
    /// 它现在在哪。内容变过、不在了的不能换，是空的。
    pub(super) fn current_path(
        &self,
        connection: &Connection,
        root: &Path,
    ) -> Result<Option<String>, String> {
        let known = connection
            .query_row(
                "SELECT path, size_bytes, modified_at FROM assets
                 WHERE asset_id = ?1 AND hash = ?2 AND status != 'deleted' AND is_virtual = 0",
                [&self.asset_id, &self.hash],
                |row| Ok((row.get::<_, String>(0)?, (row.get(1)?, row.get(2)?))),
            )
            .optional()
            .map_err(db_error)?;
        Ok(known
            .filter(|(path, stamp)| {
                operation::file_stamp(&root.join(path)).is_ok_and(|now| now == *stamp)
            })
            .map(|(path, _)| path))
    }
}

pub(super) struct Library<'l> {
    pub(super) connection: &'l Connection,
    pub(super) repo_id: &'l LibraryKey,
    pub(super) root: &'l Path,
}

impl Library<'_> {
    pub(super) fn find(&self, parcel: &Parcel) -> Result<Option<Existing>, String> {
        if parcel.is_folder {
            return self.find_folder(parcel);
        }
        let Some(file) = parcel.files.first().filter(|file| file.size > 0) else {
            return Ok(None);
        };
        let found = self.same_files(file.size, &file.hash)?.into_iter().next();
        Ok(found.map(|(asset_id, path)| Existing {
            path,
            asset_id: Some(asset_id),
        }))
    }

    /// 大小和内容都一样的素材：编号和路径。
    fn same_files(&self, size: u64, hash: &str) -> Result<Vec<(String, String)>, String> {
        let mut statement = self
            .connection
            .prepare_cached(
                r#"
                SELECT asset_id, path, modified_at, hash FROM assets
                WHERE repo_id = ?1 AND size_bytes = ?2 AND status != 'deleted' AND is_virtual = 0
                  AND (hash = ?3 OR hash IS NULL OR hash NOT LIKE 'sha256:%')
                ORDER BY path
                "#,
            )
            .map_err(db_error)?;
        let size = i64::try_from(size).map_err(|_| "文件太大".to_string())?;
        let candidates = statement
            .query_map(params![self.repo_id, size, hash], |row| {
                let entry = (row.get::<_, String>(0)?, row.get::<_, String>(1)?);
                Ok((
                    entry,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })
            .and_then(|rows| rows.collect::<Result<Vec<_>, _>>())
            .map_err(db_error)?;
        let same = candidates
            .into_iter()
            .filter(|((_, path), modified, known)| {
                let file = self.root.join(path);
                let unchanged = known.as_deref() == Some(hash)
                    && operation::file_stamp(&file)
                        .is_ok_and(|stamp| stamp == (size, modified.clone()));
                unchanged || operation::same_content(&file, size, Some(hash))
            });
        Ok(same.map(|(entry, ..)| entry).collect())
    }

    /// 拿里面第一个有内容的文件去找，找到以后再核对整个文件夹。
    fn find_folder(&self, parcel: &Parcel) -> Result<Option<Existing>, String> {
        let Some(probe) = parcel.files.iter().find(|file| file.size > 0) else {
            return Ok(None);
        };
        for (_, path) in self.same_files(probe.size, &probe.hash)? {
            let folder = path
                .strip_suffix(&probe.path)
                .and_then(|folder| folder.strip_suffix('/'));
            if let Some(folder) = folder {
                if self.is_same_folder(folder, parcel)? {
                    return Ok(Some(Existing {
                        path: folder.to_string(),
                        asset_id: None,
                    }));
                }
            }
        }
        Ok(None)
    }

    fn is_same_folder(&self, folder: &str, parcel: &Parcel) -> Result<bool, String> {
        let (from, to) = below(folder);
        let known = self
            .connection
            .prepare_cached(
                r#"
                SELECT path, hash FROM assets
                WHERE repo_id = ?1 AND path >= ?2 AND path < ?3 AND status != 'deleted'
                "#,
            )
            .and_then(|mut statement| {
                statement
                    .query_map(params![self.repo_id, from, to], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
                    })?
                    .collect::<Result<HashMap<_, _>, _>>()
            })
            .map_err(db_error)?;
        // 不收进索引的那些（`.git` 里的）两边都不算。
        let mut listed = parcel
            .files
            .iter()
            .filter(|file| !is_unlisted_path(&file.path));
        Ok(known.len() == listed.clone().count()
            && listed.all(|file| {
                let path = join_relative_path(folder, &file.path);
                known.get(&path) == Some(&Some(file.hash.clone()))
                    && self.root.join(&path).is_file()
            }))
    }
}
