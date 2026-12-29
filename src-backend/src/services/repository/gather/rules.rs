//! 「收进这个文件夹就加这些标签」：跟着资源库走，认文件夹编号，改名、移动以后照样管用。下级文件夹也算。

use super::*;

/// 资源库最外层没有编号，用空的。
const ROOT: &str = "";

/// 这个资源库里的全部规则，文件夹 → 标签。
pub(super) struct Rules(Vec<(String, Vec<String>)>);

impl Rules {
    pub(super) fn load(connection: &Connection, repo_id: &LibraryKey) -> Result<Self, String> {
        let rows = connection
            .prepare(
                r#"
                SELECT COALESCE(f.path, ''), r.tags_json
                FROM folder_tag_rules r
                LEFT JOIN folder_ids f ON f.folder_id = r.folder_id
                WHERE r.repo_id = ?1 AND (r.folder_id = '' OR f.missing_since IS NULL)
                ORDER BY 1
                "#,
            )
            .and_then(|mut statement| {
                statement
                    .query_map([repo_id], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })?
                    .collect::<Result<Vec<_>, _>>()
            })
            .map_err(db_error)?;
        let rules = rows
            .into_iter()
            .map(|(path, tags)| Ok((path, serde_json::from_str(&tags).map_err(json_error)?)))
            .collect::<Result<_, String>>()?;
        Ok(Self(rules))
    }

    /// 收进 `parent` 的要加哪些标签，外层的在前。
    pub(super) fn tags_for<'s>(&'s self, parent: &'s str) -> impl Iterator<Item = &'s String> {
        self.0
            .iter()
            .filter(move |(folder, _)| {
                folder.is_empty()
                    || parent
                        .strip_prefix(folder.as_str())
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
            .flat_map(|(_, tags)| tags)
    }
}

/// 全部规则：文件夹的路径和标签，外层的在前。
pub(in super::super) fn folder_tag_rules(
    connection: &Connection,
    repo_id: &LibraryKey,
) -> Result<Vec<(String, Vec<String>)>, String> {
    Rules::load(connection, repo_id).map(|rules| rules.0)
}

/// 一个文件夹自己的规则，没有时是空的。
pub(in super::super) fn folder_tags(
    state: &RepositoryState,
    repo_id: &str,
    path: &str,
) -> Result<Vec<String>, String> {
    let (repo, connection) = open_repository(state, repo_id)?;
    let path = normalize_directory_path(path)?;
    let rules = Rules::load(&connection, &repo.library)?;
    let own = rules.0.into_iter().find(|(folder, _)| *folder == path);
    Ok(own.map(|(_, tags)| tags).unwrap_or_default())
}

/// 改一个文件夹的规则，空的就是不要了。库里已有的素材不动。
pub(in super::super) fn set_folder_tags(
    state: &RepositoryState,
    request: FolderTagsRequest,
) -> Result<Vec<String>, String> {
    let (repo, connection) = open_repository(state, &request.repo_id)?;
    let path = normalize_directory_path(&request.path)?;
    if !resolve_repository_relative_path(Path::new(&repo.summary.path), &path)?.is_dir() {
        return Err(format!("directory not found: {path}"));
    }
    let folder_id = ensure_folder_id(&connection, &repo.library, &path).map_err(db_error)?;
    let folder_id = folder_id.unwrap_or_else(|| ROOT.to_string());
    let tags = metadata_tags_from_tag_groups(Some(&serde_json::json!(request.tags)));
    write_folder_tags(&connection, &repo.library, &folder_id, &tags)?;
    Ok(tags)
}

/// 写一个文件夹的规则，编号空的是最外层，没有标签就是去掉。
pub(in super::super) fn write_folder_tags(
    connection: &Connection,
    repo_id: &LibraryKey,
    folder_id: &str,
    tags: &[String],
) -> Result<(), String> {
    if tags.is_empty() {
        connection.execute(
            "DELETE FROM folder_tag_rules WHERE repo_id = ?1 AND folder_id = ?2",
            params![repo_id, folder_id],
        )
    } else {
        connection.execute(
            r#"
            INSERT INTO folder_tag_rules (repo_id, folder_id, tags_json, updated_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(repo_id, folder_id)
            DO UPDATE SET tags_json = excluded.tags_json, updated_at = excluded.updated_at
            "#,
            params![
                repo_id,
                folder_id,
                serde_json::to_string(tags).map_err(json_error)?,
                now_rfc3339()
            ],
        )
    }
    .map(|_| ())
    .map_err(db_error)
}
