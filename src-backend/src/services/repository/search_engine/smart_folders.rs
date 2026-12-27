//! 智能文件夹的读取、保存和继承。

use super::*;

pub(in super::super) fn normalize_optional_text(value: Option<String>) -> Option<String> {
    value
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
}

pub(in super::super) fn normalized_optional_id(value: Option<&str>) -> Option<String> {
    value
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
}

pub(in super::super) fn validate_smart_folder_name(name: &str) -> Result<String, String> {
    let value = name.trim();
    if value.is_empty() {
        return Err("smart folder name cannot be empty".to_string());
    }
    if value.contains('/') || value.contains('\\') {
        return Err("smart folder name cannot contain path separators".to_string());
    }
    Ok(value.to_string())
}

pub(in super::super) fn validate_smart_folder_id(id: &str) -> Result<String, String> {
    let value = id.trim();
    if value.is_empty() {
        return Err("smart folder id cannot be empty".to_string());
    }
    Ok(slugify_ascii_component(value))
}

pub(in super::super) fn smart_folder_id_for(
    repo_id: &LibraryKey,
    parent_id: Option<&str>,
    name: &str,
) -> String {
    slugify_ascii_component(&format!(
        "smart-{}-{}-{name}-{}",
        repo_id.as_str(),
        parent_id.unwrap_or("root"),
        now_rfc3339()
    ))
}

pub(in super::super) fn load_smart_folder(
    connection: &Connection,
    repo_id: &LibraryKey,
    smart_folder_id: &str,
) -> Result<Option<SmartFolder>, rusqlite::Error> {
    connection
        .query_row(
            r#"
            SELECT smart_folder_id, repo_id, parent_id, name, query_json, inherits, detached_by_upgrade,
                   sort_order, created_at, updated_at
            FROM smart_folders
            WHERE repo_id = ?1 AND smart_folder_id = ?2
            "#,
            params![repo_id, smart_folder_id],
            |row| map_smart_folder_row(repo_id, row),
        )
        .optional()
}

pub(in super::super) fn load_smart_folders(
    connection: &Connection,
    repo_id: &LibraryKey,
) -> Result<Vec<SmartFolder>, rusqlite::Error> {
    let mut stmt = connection.prepare(
        r#"
        SELECT smart_folder_id, repo_id, parent_id, name, query_json, inherits, detached_by_upgrade,
               sort_order, created_at, updated_at
        FROM smart_folders
        WHERE repo_id = ?1
        ORDER BY parent_id IS NOT NULL, parent_id, sort_order, name COLLATE NOCASE
        "#,
    )?;
    let rows = stmt.query_map([repo_id], |row| map_smart_folder_row(repo_id, row))?;
    rows.collect::<Result<Vec<_>, _>>()
}

pub(in super::super) fn map_smart_folder_row(
    repo_id: &LibraryKey,
    row: &rusqlite::Row<'_>,
) -> Result<SmartFolder, rusqlite::Error> {
    let query: String = row.get(4)?;
    let query = serde_json::from_str::<EntryQuery>(&query).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(4, Type::Text, Box::new(error))
    })?;
    Ok(SmartFolder {
        smart_folder_id: row.get(0)?,
        repo_id: repo_id.repo_id().to_string(),
        parent_id: row.get(2)?,
        name: row.get(3)?,
        query,
        inherits: row.get(5)?,
        detached_by_upgrade: row.get(6)?,
        sort_order: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

pub(in super::super) fn build_smart_folder_tree(
    folders: Vec<SmartFolder>,
) -> Vec<SmartFolderTreeNode> {
    fn build(parent_id: Option<&str>, folders: &[SmartFolder]) -> Vec<SmartFolderTreeNode> {
        folders
            .iter()
            .filter(|folder| folder.parent_id.as_deref() == parent_id)
            .map(|folder| SmartFolderTreeNode {
                folder: folder.clone(),
                children: build(Some(&folder.smart_folder_id), folders),
            })
            .collect()
    }
    build(None, &folders)
}

pub(in super::super) fn validate_smart_folder_parent(
    connection: &Connection,
    repo_id: &LibraryKey,
    parent_id: Option<&str>,
    editing_id: Option<&str>,
) -> Result<(), rusqlite::Error> {
    let Some(parent_id) = normalized_optional_id(parent_id) else {
        return Ok(());
    };
    if editing_id == Some(parent_id.as_str()) {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let mut cursor = Some(parent_id);
    while let Some(current_id) = cursor {
        let parent = load_smart_folder(connection, repo_id, &current_id)?
            .ok_or_else(|| rusqlite::Error::QueryReturnedNoRows)?;
        if editing_id == Some(parent.smart_folder_id.as_str()) {
            return Err(rusqlite::Error::InvalidQuery);
        }
        cursor = parent.parent_id;
    }
    Ok(())
}

pub(in super::super) fn next_smart_folder_sort_order(
    connection: &Connection,
    repo_id: &LibraryKey,
    parent_id: Option<&str>,
) -> Result<i64, rusqlite::Error> {
    connection.query_row(
        r#"
        SELECT COALESCE(MAX(sort_order), -1) + 1
        FROM smart_folders
        WHERE repo_id = ?1 AND parent_id IS ?2
        "#,
        params![repo_id, normalized_optional_id(parent_id)],
        |row| row.get(0),
    )
}

/// 保存一个智能文件夹，已经有的按编号更新。`smart_folders` 只在这里写。
pub(in super::super) fn save_smart_folder(
    connection: &Connection,
    repo_id: &LibraryKey,
    folder: &SmartFolder,
) -> Result<(), rusqlite::Error> {
    let query = serde_json::to_string(&folder.query)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
    connection.execute(
        r#"
        INSERT INTO smart_folders (
          smart_folder_id, repo_id, parent_id, name, filter_json, query_json,
          inherits, detached_by_upgrade, sort_order, created_at, updated_at
        )
        VALUES (?1, ?2, ?3, ?4, '{}', ?5, ?6, ?7, ?8, ?9, ?10)
        ON CONFLICT(smart_folder_id) DO UPDATE SET
          parent_id = excluded.parent_id,
          name = excluded.name,
          query_json = excluded.query_json,
          inherits = excluded.inherits,
          detached_by_upgrade = excluded.detached_by_upgrade,
          sort_order = excluded.sort_order,
          updated_at = excluded.updated_at
        "#,
        params![
            folder.smart_folder_id,
            repo_id,
            folder.parent_id,
            folder.name,
            query,
            folder.inherits,
            folder.detached_by_upgrade,
            folder.sort_order,
            folder.created_at,
            folder.updated_at,
        ],
    )?;
    Ok(())
}

/// 存来源给的一整批，顺序随意。
///
/// 算法：上一级已经存了的先存，一轮轮往里走，存不动时剩下的就是上一级不在这批里或者绕成了圈：
/// 取一个放到最外层再接着走。它本来还要满足上一级的条件，丢掉会多列出东西，
/// 所以留一条认不出来的条件，用户看得到也能删掉。
pub(in super::super) fn save_smart_folders(
    connection: &Connection,
    repo_id: &LibraryKey,
    mut left: Vec<SmartFolder>,
) -> Result<(), rusqlite::Error> {
    let mut saved = HashSet::<String>::new();
    while !left.is_empty() {
        let (ready, waiting) = left.into_iter().partition::<Vec<_>, _>(|folder| {
            let parent = folder.parent_id.as_ref();
            parent.is_none_or(|parent| saved.contains(parent))
        });
        left = waiting;
        if ready.is_empty() {
            let known = left
                .iter()
                .map(|folder| folder.smart_folder_id.clone())
                .collect::<HashSet<_>>();
            let lost = |folder: &SmartFolder| {
                let parent = folder.parent_id.as_ref();
                parent.is_some_and(|parent| !known.contains(parent))
            };
            let at = left.iter().position(lost).unwrap_or(0);
            let folder = &mut left[at];
            let parent = folder.parent_id.take();
            eprintln!(
                "智能文件夹 {} 的上一级 {parent:?} 找不到或绕成了圈，放到最外层",
                folder.smart_folder_id
            );
            if folder.inherits {
                let unread = Condition::Unread(serde_json::json!({ "parentId": parent }));
                let own = std::mem::take(&mut folder.query.condition);
                folder.query.condition = Condition::all([unread]).and(own);
            }
        }
        for folder in ready {
            save_smart_folder(connection, repo_id, &folder)?;
            saved.insert(folder.smart_folder_id);
        }
    }
    Ok(())
}

/// 连同父级一起的完整查询。条件一层层都要满足；排序和条数用最近写了的那一层。
pub(in super::super) fn effective_query(
    folders: &[SmartFolder],
    folder: &SmartFolder,
) -> EntryQuery {
    let mut query = folder.query.clone();
    let mut seen = vec![folder.smart_folder_id.as_str()];
    let mut current = folder;
    while current.inherits {
        let parent = current.parent_id.as_deref().and_then(|id| {
            folders
                .iter()
                .find(|item| item.smart_folder_id == id && !seen.contains(&id))
        });
        let Some(parent) = parent else {
            break;
        };
        seen.push(&parent.smart_folder_id);
        query.condition = parent.query.condition.clone().and(query.condition);
        if query.sort.is_empty() {
            query.sort = parent.query.sort.clone();
        }
        query.limit = query.limit.or(parent.query.limit);
        current = parent;
    }
    query
}
