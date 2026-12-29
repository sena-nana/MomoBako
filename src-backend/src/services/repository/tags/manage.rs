//! 标签的颜色和分组。改名、合并、删除见 `change`。

use super::names::{known_as, refuse_busy};
use super::records::{member_id, member_row, put, tag_row};
use super::*;
use crate::services::repository::operation::{Row, Touched};
use serde_json::json;

/// 开一件标签管理的事，在一个事务里改，写回来源以后才算成。
fn edit(
    state: &RepositoryState,
    repo_id: &str,
    sentence: String,
    change: impl Fn(&Transaction<'_>, &mut Touched<'_>, &LibraryKey) -> Result<(), String>,
) -> Result<Option<String>, String> {
    let origin = state.desktop_origin();
    let describe = move |_| sentence.clone();
    let mut operation = Operation::begin(state, repo_id, origin, OperationKind::Tag, describe)?;
    operation.change_records_in_source(
        |_| Ok(()),
        |tx, touched| {
            let library = touched.site().library();
            change(tx, touched, library)
        },
    )?;
    operation.finish(None)
}

/// 空的是去掉，没给的是不改。
fn wanted_color(color: &Option<String>) -> Option<Option<String>> {
    let color = color.as_deref().map(str::trim)?;
    Some((!color.is_empty()).then(|| color.to_string()))
}

/// 改一个标签的颜色，或者换到别的组里。
pub(in super::super) fn save_tag(
    state: &RepositoryState,
    request: TagSaveRequest,
) -> Result<TagEditResponse, String> {
    let name = {
        // 已经有的照它原来的写法，组里不会另有一种大小写。
        let name = valid_tag(&request.name)?;
        let (repo, connection) = open_repository(state, &request.repo_id)?;
        known_as(&connection, &repo.library, &tag_key(&name))?.unwrap_or(name)
    };
    let color = wanted_color(&request.color);
    let sentence = match (&request.group_id, &color) {
        (Some(group), _) if !group.is_empty() => format!("给标签「{name}」换了组"),
        (Some(_), _) => format!("把标签「{name}」拿出了组"),
        _ => format!("改了标签「{name}」的颜色"),
    };
    let operation_id = edit(state, &request.repo_id, sentence, |tx, touched, library| {
        refuse_busy(tx, library, &[&name], None)?;
        let key = tag_key(&name);
        if let Some(color) = &color {
            let mut row = tag_row(tx, library, &key)?.unwrap_or_default();
            row.name = name.clone();
            row.color = color.clone();
            put(tx, touched, &TAG_INFO, &key, row.into_row())?;
        }
        match &request.group_id {
            Some(group_id) => move_to_group(tx, touched, library, &name, group_id),
            None => Ok(()),
        }
    })?;
    Ok(TagEditResponse {
        operation_id,
        group_id: None,
    })
}

/// 从别的组里拿出来，放到这个组的最后。已经在里面的不动位置；组是空的就只拿出来。
fn move_to_group(
    tx: &Transaction<'_>,
    touched: &mut Touched<'_>,
    library: &LibraryKey,
    name: &str,
    group_id: &str,
) -> Result<(), String> {
    let key = tag_key(name);
    let groups = load_repository_tag_groups(tx, library).map_err(db_error)?;
    let has = |group: &RepositoryTagGroup| group.tags.iter().any(|tag| tag_key(tag) == key);
    if !group_id.is_empty() {
        let target = groups.iter().find(|group| group.tag_group_id == group_id);
        let target = target.ok_or_else(|| "这个标签组已经不在了".to_string())?;
        if !has(target) {
            let row = member_row(name, next_order(tx, library, group_id)?);
            let id = member_id(group_id, &key);
            put(tx, touched, &TAG_GROUP_MEMBER, &id, Some(row))?;
        }
    }
    for group in groups.iter().filter(|group| group.tag_group_id != group_id) {
        if has(group) {
            let id = member_id(&group.tag_group_id, &key);
            put(tx, touched, &TAG_GROUP_MEMBER, &id, None)?;
        }
    }
    Ok(())
}

fn next_order(tx: &Transaction<'_>, library: &LibraryKey, group_id: &str) -> Result<i64, String> {
    tx.query_row(
        "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM tag_group_members
         WHERE repo_id = ?1 AND tag_group_id = ?2",
        params![library, group_id],
        |row| row.get(0),
    )
    .map_err(db_error)
}

/// 新标签组的编号。这样开头的写进 Eagle 再读回来还是同一个。
pub(in super::super) fn new_group_id() -> String {
    let suffix = operation::unique_suffix("tag-group");
    format!("tag-group-{}", safe_prefix(&suffix, 32))
}

/// 新建一个标签组，或者改它的名字、颜色、排第几。
pub(in super::super) fn save_tag_group(
    state: &RepositoryState,
    request: TagGroupSaveRequest,
) -> Result<TagEditResponse, String> {
    let name = request.name.as_deref().map(str::trim);
    if name.is_some_and(str::is_empty) || (name.is_none() && request.group_id.is_none()) {
        return Err("标签组要有个名字".to_string());
    }
    let color = wanted_color(&request.color);
    let made = request.group_id.is_none();
    let group_id = request.group_id.unwrap_or_else(new_group_id);
    let sentence = {
        let (_, connection) = open_repository(state, &request.repo_id)?;
        let known = connection
            .query_row(
                "SELECT name FROM tag_groups WHERE tag_group_id = ?1",
                [&group_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(db_error)?;
        match (known, name) {
            (None, Some(name)) if made => format!("新建了标签组「{name}」"),
            (Some(known), Some(name)) if known != name => {
                format!("把标签组「{known}」改名叫「{name}」")
            }
            (Some(known), _) => format!("改了标签组「{known}」"),
            (None, _) => return Err("这个标签组已经不在了".to_string()),
        }
    };
    let operation_id = edit(state, &request.repo_id, sentence, |tx, touched, library| {
        let groups = load_repository_tag_groups(tx, library).map_err(db_error)?;
        let same = |group: &&RepositoryTagGroup| group.tag_group_id != group_id;
        if let Some(name) = name {
            if groups.iter().filter(same).any(|group| group.name == name) {
                return Err(format!("已经有一个标签组叫「{name}」"));
            }
        }
        let mut order = groups
            .iter()
            .map(|group| group.tag_group_id.as_str())
            .collect::<Vec<_>>();
        if made {
            order.push(&group_id);
        }
        if let Some(position) = request.position {
            order.retain(|id| *id != group_id);
            order.insert(position.min(order.len()), &group_id);
        }
        for (index, id) in order.into_iter().enumerate() {
            let own = id == group_id;
            if !(own || made || request.position.is_some()) {
                continue;
            }
            let read = TAG_GROUP.read;
            let mut row = read(touched.site(), tx, id)?.unwrap_or_default();
            if made || request.position.is_some() {
                row.insert("sortOrder".to_string(), json!(index));
            }
            if own {
                set(&mut row, "name", name.map(str::to_string).map(Some));
                set(&mut row, "color", color.clone());
            }
            put(tx, touched, &TAG_GROUP, id, Some(row))?;
        }
        Ok(())
    })?;
    Ok(TagEditResponse {
        operation_id,
        group_id: Some(group_id),
    })
}

fn set(row: &mut Row, key: &str, value: Option<Option<String>>) {
    match value {
        Some(Some(value)) => {
            row.insert(key.to_string(), json!(value));
        }
        Some(None) => {
            row.remove(key);
        }
        None => {}
    }
}

/// 去掉一个标签组，里面的标签还在，只是不在组里了。
pub(in super::super) fn delete_tag_group(
    state: &RepositoryState,
    repo_id: &str,
    group_id: &str,
) -> Result<TagEditResponse, String> {
    let (repo, connection) = open_repository(state, repo_id)?;
    let groups = load_repository_tag_groups(&connection, &repo.library).map_err(db_error)?;
    let group = groups
        .into_iter()
        .find(|group| group.tag_group_id == group_id);
    let name = group.ok_or("这个标签组已经不在了")?.name;
    let sentence = format!("去掉了标签组「{name}」");
    let operation_id = edit(state, repo_id, sentence, |tx, touched, library| {
        let groups = load_repository_tag_groups(tx, library).map_err(db_error)?;
        let group = groups.iter().find(|group| group.tag_group_id == group_id);
        // 标签先登记，组最后登记：撤销倒着来，组先回来，标签才放得进去。
        for tag in group.iter().flat_map(|group| &group.tags) {
            let id = member_id(group_id, &tag_key(tag));
            put(tx, touched, &TAG_GROUP_MEMBER, &id, None)?;
        }
        put(tx, touched, &TAG_GROUP, group_id, None)
    })?;
    Ok(TagEditResponse {
        operation_id,
        group_id: None,
    })
}
