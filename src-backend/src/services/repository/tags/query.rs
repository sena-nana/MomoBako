//! 有哪些标签，一个标签用在哪些地方。

use super::names::unfinished;
use super::rewrite::{action_names, condition_names};
use super::*;

/// 一个标签最多给几件看样子。
const SAMPLES: usize = 4;

/// 数素材用的：这几个标签中有一个的。`?2` 是标签（小写）的 JSON 数组。
const USING: &str = "a.repo_id = ?1 AND a.asset_id IN (
     SELECT asset_id FROM tags WHERE normalized_tag IN (SELECT value FROM json_each(?2)))";

/// 标签一览。没有素材用的，还在组里就列出来。
pub(in super::super) fn list_tags(
    state: &RepositoryState,
    repo_id: &str,
) -> Result<TagList, String> {
    let (repo, connection) = open_repository(state, repo_id)?;
    let library = &repo.library;
    let groups = load_repository_tag_groups(&connection, library).map_err(db_error)?;
    let group_colors = colors(
        &connection,
        library,
        "SELECT group_id, color FROM tag_group_colors WHERE repo_id = ?1",
    )?;
    let own_colors = colors(
        &connection,
        library,
        "SELECT normalized, color FROM tag_info WHERE repo_id = ?1 AND color IS NOT NULL",
    )?;
    let mut tags = BTreeMap::<String, TagEntry>::new();
    for group in &groups {
        for tag in &group.tags {
            tags.entry(tag_key(tag)).or_insert_with(|| TagEntry {
                name: tag.clone(),
                count: 0,
                group_id: Some(group.tag_group_id.clone()),
                color: group_colors.get(&group.tag_group_id).cloned(),
            });
        }
    }
    for (key, name, count) in counts(&connection, library).map_err(db_error)? {
        let entry = tags.entry(key).or_insert_with(|| TagEntry {
            name,
            count: 0,
            group_id: None,
            color: None,
        });
        entry.count = count;
    }
    // 标签自己的颜色盖过组的。
    for (key, color) in own_colors {
        if let Some(entry) = tags.get_mut(&key) {
            entry.color = Some(color);
        }
    }
    let groups = groups.into_iter().map(|group| TagGroupEntry {
        color: group_colors.get(&group.tag_group_id).cloned(),
        group_id: group.tag_group_id,
        name: group.name,
        tags: group.tags,
    });
    Ok(TagList {
        groups: groups.collect(),
        tags: tags.into_values().collect(),
        unfinished: unfinished(&connection, library)?
            .into_iter()
            .map(|change| UnfinishedTagChange {
                change_id: change.change_id,
                operation_id: change.operation_id,
                from: change.from,
                into: change.into,
                failures: change.failures,
            })
            .collect(),
    })
}

fn colors(
    connection: &Connection,
    repo_id: &LibraryKey,
    sql: &str,
) -> Result<HashMap<String, String>, String> {
    connection
        .prepare_cached(sql)
        .and_then(|mut statement| {
            let rows = statement.query_map([repo_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
            rows.collect()
        })
        .map_err(db_error)
}

/// 有素材在用的标签：小写、写法、几件。
fn counts(
    connection: &Connection,
    repo_id: &LibraryKey,
) -> Result<Vec<(String, String, usize)>, rusqlite::Error> {
    connection
        .prepare(
            "SELECT t.normalized_tag, MIN(t.tag), COUNT(*)
             FROM tags t JOIN assets a ON a.asset_id = t.asset_id
             WHERE a.repo_id = ?1 AND a.status != 'deleted'
             GROUP BY t.normalized_tag",
        )?
        .query_map([repo_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get::<_, i64>(2)? as usize))
        })?
        .collect()
}

/// 一个标签用在哪。
pub(in super::super) fn describe_tag(
    state: &RepositoryState,
    repo_id: &str,
    name: &str,
) -> Result<TagDescription, String> {
    let (repo, connection) = open_repository(state, repo_id)?;
    let name = valid_tag(name)?;
    let old_names = connection
        .prepare_cached(
            "SELECT name, merged_into FROM tag_info
             WHERE repo_id = ?1 AND merged_into IS NOT NULL ORDER BY name",
        )
        .and_then(|mut statement| {
            let rows =
                statement.query_map([&repo.library], |row| Ok((row.get(0)?, row.get(1)?)))?;
            rows.collect::<Result<Vec<(String, String)>, _>>()
        })
        .map_err(db_error)?
        .into_iter()
        .filter(|(_, into)| tag_key(into) == tag_key(&name))
        .map(|(old, _)| old)
        .collect();
    Ok(TagDescription {
        old_names,
        used: used(state, &repo, &connection, &HashSet::from([tag_key(&name)]))?,
        name,
    })
}

/// 改名、合并或删除会改掉什么。
pub(in super::super) fn preview_tag_change(
    state: &RepositoryState,
    request: TagChangePreviewRequest,
) -> Result<TagChangePreview, String> {
    let (repo, connection) = open_repository(state, &request.repo_id)?;
    let (from, into) = wanted(&request.from, request.into.as_deref())?;
    let from = from.iter().map(|tag| tag_key(tag)).collect::<HashSet<_>>();
    let (mut overlap, mut result) = (0, 0);
    if let Some(into) = into.map(|into| tag_key(&into)) {
        let library = &repo.library;
        let count = |tags: &HashSet<String>| count_using(&connection, library, tags, "!=");
        let there = count(&HashSet::from([into.clone()]))?;
        let mut both = from.clone();
        both.insert(into);
        result = count(&both)?;
        overlap = (count(&from)? + there).saturating_sub(result);
    }
    Ok(TagChangePreview {
        used: used(state, &repo, &connection, &from)?,
        overlap,
        result,
    })
}

/// 核对过的旧名字和新名字。新名字自己从旧名字里去掉，只差大小写时留着：那是只改写法。
pub(super) fn wanted(
    from: &[String],
    into: Option<&str>,
) -> Result<(Vec<String>, Option<String>), String> {
    let into = into.map(valid_tag).transpose()?;
    let mut from = metadata_tags_from_tag_groups(Some(&serde_json::json!(from)));
    if from.len() > 1 {
        from.retain(|tag| into.as_deref().map(tag_key) != Some(tag_key(tag)));
    }
    from.retain(|tag| Some(tag) != into.as_ref());
    if from.is_empty() {
        return Err("没有要改的标签".to_string());
    }
    Ok((from, into))
}

/// 去掉首尾空白，空的不行。
pub(in super::super) fn valid_tag(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("标签名是空的".to_string());
    }
    Ok(name.to_string())
}

/// 用着这几个标签的素材有几件。`trashed` 是和「在回收站里」怎么比：`=` 或 `!=`。
fn count_using(
    connection: &Connection,
    repo_id: &LibraryKey,
    tags: &HashSet<String>,
    trashed: &str,
) -> Result<usize, String> {
    connection
        .query_row(
            &format!(
                "SELECT COUNT(*) FROM assets a WHERE {USING} AND a.status {trashed} 'deleted'"
            ),
            params![repo_id, serde_json::json!(tags).to_string()],
            |row| row.get::<_, i64>(0).map(|count| count as usize),
        )
        .map_err(db_error)
}

/// 写着这几个标签的每一处。
fn used(
    state: &RepositoryState,
    repo: &RepositoryRecord,
    connection: &Connection,
    tags: &HashSet<String>,
) -> Result<TagUse, String> {
    let library = &repo.library;
    let samples = connection
        .prepare(&format!(
            "SELECT a.asset_id, a.path, a.thumbnail_path FROM assets a
             WHERE {USING} AND a.status != 'deleted'
             ORDER BY a.thumbnail_path IS NULL, a.modified_at DESC, a.asset_id LIMIT {SAMPLES}"
        ))
        .and_then(|mut statement| {
            let tags = serde_json::json!(tags).to_string();
            statement
                .query_map(params![library, tags], |row| {
                    Ok(TagSample {
                        asset_id: row.get(0)?,
                        path: row.get(1)?,
                        thumbnail_path: row.get(2)?,
                    })
                })?
                .collect()
        })
        .map_err(db_error)?;
    let smart_folders = load_smart_folders(connection, library).map_err(db_error)?;
    let smart_folders = smart_folders
        .into_iter()
        .filter(|folder| condition_names(&folder.query.condition, tags))
        .map(|folder| NamedItem {
            id: folder.smart_folder_id,
            name: folder.name,
        });
    let actions = load_repository_actions(connection, library).map_err(db_error)?;
    let actions = actions
        .into_iter()
        .filter(|action| action_names(action, tags))
        .map(|action| NamedItem {
            id: action.action_id,
            name: action.name,
        });
    let named = |list: &[String]| list.iter().any(|tag| tags.contains(&tag_key(tag)));
    let folders = gather::folder_tag_rules(connection, library)?;
    let folders = folders.into_iter().filter(|(_, tags)| named(tags));
    let rules = gather::watch_rule_tags(state, connection, &repo.summary.repo_id)?;
    let rules = rules.into_iter().filter(|(_, tags)| named(tags));
    Ok(TagUse {
        count: count_using(connection, library, tags, "!=")?,
        trashed_count: count_using(connection, library, tags, "=")?,
        samples,
        smart_folders: smart_folders.collect(),
        folders: folders.map(|(path, _)| path).collect(),
        watch_rules: rules.map(|(rule, _)| rule).collect(),
        actions: actions.collect(),
    })
}
