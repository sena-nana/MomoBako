//! 素材以外写着标签的地方，在操作记录里各是什么样子，怎么读、怎么写回去。
//!
//! 挂载的资源库里，标签组、条件和动作归来源管：改完当场写回，写不回去的就不算改成。

use super::*;
use crate::services::repository::operation::{Named, RecordKind, Row, Site, Touched};
use serde_json::{json, Value};

fn row_of<const N: usize>(columns: [(&str, Value); N]) -> Row {
    let columns = columns.into_iter().filter(|(_, value)| !value.is_null());
    columns
        .map(|(key, value)| (key.to_string(), value))
        .collect()
}

fn text(row: &Row, key: &str) -> Option<String> {
    row.get(key).and_then(Value::as_str).map(str::to_string)
}

fn list(row: Option<&Row>) -> Vec<String> {
    metadata_tags_from_tag_groups(row.and_then(|row| row.get("tags")))
}

fn missing(what: &str) -> String {
    format!("{what}已经不在了")
}

/// 报上来再把一行改成 `after`，只写库；挂载的资源库由调用的人最后写回一次。
pub(super) fn put(
    tx: &Transaction<'_>,
    touched: &mut Touched<'_>,
    kind: &'static RecordKind,
    id: &str,
    after: Option<Row>,
) -> Result<(), String> {
    touched.touch(tx, kind, id)?;
    let library = touched.site().library();
    let row = after.as_ref();
    match kind.name {
        name if name == TAG_INFO.name => write_tag(library, tx, id, row),
        name if name == TAG_GROUP.name => write_group(library, tx, id, row),
        name if name == TAG_GROUP_MEMBER.name => write_member(library, tx, id, row),
        name if name == SMART_FOLDER.name => write_smart_folder(library, tx, id, row),
        name if name == FOLDER_TAGS.name => write_folder_tags(library, tx, id, row),
        name if name == ACTION.name => write_action(library, tx, id, row),
        name => Err(format!("不归标签管的记录：{name}")),
    }
}

/// 把标签组、智能文件夹和动作写回来源。本地资源库没有来源。
pub(super) fn write_back(site: &Site<'_>, tx: &Transaction<'_>) -> Result<(), String> {
    if repository_supports_local_root_access(&site.repo) {
        return Ok(());
    }
    let snapshot = load_source_repository_state_snapshot(tx, site.library()).map_err(db_error)?;
    write_backend_repository_state(site.service_root, &site.repo, &site.root, &snapshot).map(|_| ())
}

/// 标签自己的颜色和指向，`id` 是小写的名字。
pub(in super::super) static TAG_INFO: RecordKind = RecordKind {
    name: "tagInfo",
    sparse: false,
    read: |site, connection, id| {
        Ok(tag_row(connection, site.library(), id)?.and_then(TagRow::into_row))
    },
    write: |site, tx, id, _, row| write_tag(site.library(), tx, id, row),
    named: |_, _, id, row| {
        let name = row.and_then(|row| text(row, "name"));
        Ok(named_tag(&name.unwrap_or_else(|| id.to_string())))
    },
};

fn named_tag(name: &str) -> Named {
    Named::Other(format!("标签「{name}」"))
}

/// `tag_info` 的一行。没有颜色也没有指向的不用留着。
#[derive(Default, Clone)]
pub(super) struct TagRow {
    pub name: String,
    pub color: Option<String>,
    pub merged_into: Option<String>,
}

impl TagRow {
    pub(super) fn into_row(self) -> Option<Row> {
        (self.color.is_some() || self.merged_into.is_some()).then(|| {
            row_of([
                ("name", json!(self.name)),
                ("color", json!(self.color)),
                ("mergedInto", json!(self.merged_into)),
            ])
        })
    }
}

pub(super) fn tag_row(
    connection: &Connection,
    repo_id: &LibraryKey,
    key: &str,
) -> Result<Option<TagRow>, String> {
    connection
        .prepare_cached(
            "SELECT name, color, merged_into FROM tag_info WHERE repo_id = ?1 AND normalized = ?2",
        )
        .and_then(|mut statement| {
            statement
                .query_row(params![repo_id, key], |row| {
                    Ok(TagRow {
                        name: row.get(0)?,
                        color: row.get(1)?,
                        merged_into: row.get(2)?,
                    })
                })
                .optional()
        })
        .map_err(db_error)
}

fn write_tag(
    repo_id: &LibraryKey,
    tx: &Transaction<'_>,
    key: &str,
    row: Option<&Row>,
) -> Result<(), String> {
    let Some(row) = row else {
        tx.execute(
            "DELETE FROM tag_info WHERE repo_id = ?1 AND normalized = ?2",
            params![repo_id, key],
        )
        .map_err(db_error)?;
        return Ok(());
    };
    tx.execute(
        "INSERT INTO tag_info (repo_id, normalized, name, color, merged_into, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(repo_id, normalized) DO UPDATE SET
           name = excluded.name, color = excluded.color, merged_into = excluded.merged_into,
           updated_at = excluded.updated_at",
        params![
            repo_id,
            key,
            text(row, "name").unwrap_or_else(|| key.to_string()),
            text(row, "color"),
            text(row, "mergedInto"),
            now_rfc3339()
        ],
    )
    .map(|_| ())
    .map_err(db_error)
}

/// 一个标签组：名字、颜色和排第几。
pub(in super::super) static TAG_GROUP: RecordKind = RecordKind {
    name: "tagGroup",
    sparse: false,
    read: |site, connection, id| read_group(site.library(), connection, id),
    write: |site, tx, id, _, row| {
        write_group(site.library(), tx, id, row)?;
        write_back(site, tx)
    },
    named: |site, connection, id, row| {
        let found = read_group(site.library(), connection, id)?;
        let mut rows = [found.as_ref(), row].into_iter().flatten();
        let name = rows.find_map(|row| text(row, "name"));
        Ok(Named::Other(format!(
            "标签组「{}」",
            name.unwrap_or_default()
        )))
    },
};

fn read_group(
    repo_id: &LibraryKey,
    connection: &Connection,
    group_id: &str,
) -> Result<Option<Row>, String> {
    connection
        .prepare_cached(
            "SELECT g.name, g.sort_order, c.color FROM tag_groups g
             LEFT JOIN tag_group_colors c ON c.repo_id = g.repo_id AND c.group_id = g.tag_group_id
             WHERE g.repo_id = ?1 AND g.tag_group_id = ?2",
        )
        .and_then(|mut statement| {
            statement
                .query_row(params![repo_id, group_id], |row| {
                    Ok(row_of([
                        ("name", json!(row.get::<_, String>(0)?)),
                        ("sortOrder", json!(row.get::<_, i64>(1)?)),
                        ("color", json!(row.get::<_, Option<String>>(2)?)),
                    ]))
                })
                .optional()
        })
        .map_err(db_error)
}

fn write_group(
    repo_id: &LibraryKey,
    tx: &Transaction<'_>,
    group_id: &str,
    row: Option<&Row>,
) -> Result<(), String> {
    let key = params![repo_id, group_id];
    tx.execute(
        "DELETE FROM tag_group_colors WHERE repo_id = ?1 AND group_id = ?2",
        key,
    )
    .map_err(db_error)?;
    let Some(row) = row else {
        let kept = tx
            .prepare_cached(
                "SELECT 1 FROM tag_group_members WHERE repo_id = ?1 AND tag_group_id = ?2",
            )
            .and_then(|mut statement| statement.exists(key))
            .map_err(db_error)?;
        if kept {
            return Err("组里又放了标签，没有动它".to_string());
        }
        tx.execute(
            "DELETE FROM tag_groups WHERE repo_id = ?1 AND tag_group_id = ?2",
            key,
        )
        .map_err(db_error)?;
        return Ok(());
    };
    tx.execute(
        "INSERT INTO tag_groups (tag_group_id, repo_id, name, sort_order, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5)
         ON CONFLICT(tag_group_id) DO UPDATE SET
           name = excluded.name, sort_order = excluded.sort_order, updated_at = excluded.updated_at",
        params![
            group_id,
            repo_id,
            text(row, "name").unwrap_or_default(),
            row.get("sortOrder").and_then(Value::as_i64).unwrap_or(0),
            now_rfc3339()
        ],
    )
    .map_err(db_error)?;
    if let Some(color) = text(row, "color") {
        tx.execute(
            "INSERT INTO tag_group_colors (repo_id, group_id, color) VALUES (?1, ?2, ?3)",
            params![repo_id, group_id, color],
        )
        .map_err(db_error)?;
    }
    Ok(())
}

/// 组里的一个标签，`id` 是 `<组>/<小写的名字>`。组的编号里没有斜杠，标签里可以有。
pub(in super::super) static TAG_GROUP_MEMBER: RecordKind = RecordKind {
    name: "tagGroupMember",
    sparse: false,
    read: |site, connection, id| read_member(site.library(), connection, id),
    write: |site, tx, id, before, row| {
        restore_member(site.library(), tx, id, before, row)?;
        write_back(site, tx)
    },
    named: |_, _, id, row| {
        let name = row.and_then(|row| text(row, "tag"));
        let (_, key) = id.split_once('/').unwrap_or_default();
        Ok(named_tag(&name.unwrap_or_else(|| key.to_string())))
    },
};

/// 撤销时放回组里：名字后来并给了别的，就放新名字，组里已经有新名字的不用再放。
fn restore_member(
    repo_id: &LibraryKey,
    tx: &Transaction<'_>,
    id: &str,
    before: Option<&Row>,
    row: Option<&Row>,
) -> Result<(), String> {
    let (group_id, key) = split_member(id)?;
    let new = match (before, row) {
        (None, Some(_)) => pointers(tx, repo_id).map_err(db_error)?.points_at(key),
        _ => None,
    };
    let (Some(new), Some(row)) = (new, row) else {
        return write_member(repo_id, tx, id, row);
    };
    let id = member_id(group_id, &tag_key(&new));
    if read_member(repo_id, tx, &id)?.is_some() {
        return Ok(());
    }
    let order = row.get("sortOrder").and_then(Value::as_i64).unwrap_or(0);
    write_member(repo_id, tx, &id, Some(&member_row(&new, order)))
}

/// 组里的一个标签怎么称呼。
pub(super) fn member_id(group_id: &str, key: &str) -> String {
    format!("{group_id}/{key}")
}

pub(super) fn member_row(tag: &str, order: i64) -> Row {
    row_of([("tag", json!(tag)), ("sortOrder", json!(order))])
}

fn split_member(id: &str) -> Result<(&str, &str), String> {
    id.split_once('/')
        .ok_or_else(|| format!("操作记录里少了标签：{id}"))
}

fn read_member(
    repo_id: &LibraryKey,
    connection: &Connection,
    id: &str,
) -> Result<Option<Row>, String> {
    let (group_id, key) = split_member(id)?;
    connection
        .prepare_cached(
            "SELECT tag, sort_order FROM tag_group_members
             WHERE repo_id = ?1 AND tag_group_id = ?2 AND normalized_tag = ?3",
        )
        .and_then(|mut statement| {
            statement
                .query_row(params![repo_id, group_id, key], |row| {
                    Ok(member_row(&row.get::<_, String>(0)?, row.get(1)?))
                })
                .optional()
        })
        .map_err(db_error)
}

fn write_member(
    repo_id: &LibraryKey,
    tx: &Transaction<'_>,
    id: &str,
    row: Option<&Row>,
) -> Result<(), String> {
    let (group_id, key) = split_member(id)?;
    let Some(row) = row else {
        tx.execute(
            "DELETE FROM tag_group_members
             WHERE repo_id = ?1 AND tag_group_id = ?2 AND normalized_tag = ?3",
            params![repo_id, group_id, key],
        )
        .map_err(db_error)?;
        return Ok(());
    };
    if read_group(repo_id, tx, group_id)?.is_none() {
        return Err(missing("它的标签组"));
    }
    tx.execute(
        "INSERT INTO tag_group_members (tag_group_id, repo_id, tag, normalized_tag, sort_order)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(tag_group_id, normalized_tag) DO UPDATE SET
           tag = excluded.tag, sort_order = excluded.sort_order",
        params![
            group_id,
            repo_id,
            text(row, "tag").unwrap_or_else(|| key.to_string()),
            key,
            row.get("sortOrder").and_then(Value::as_i64).unwrap_or(0)
        ],
    )
    .map(|_| ())
    .map_err(db_error)
}

/// 智能文件夹的条件。名字、上级这些不归它管。
pub(in super::super) static SMART_FOLDER: RecordKind = RecordKind {
    name: "smartFolder",
    sparse: false,
    read: |site, connection, id| {
        let folder = load_smart_folder(connection, site.library(), id).map_err(db_error)?;
        folder.map(|folder| smart_folder_row(&folder)).transpose()
    },
    write: |site, tx, id, _, row| {
        write_smart_folder(site.library(), tx, id, row)?;
        write_back(site, tx)
    },
    named: |site, connection, id, _| {
        let folder = load_smart_folder(connection, site.library(), id).map_err(db_error)?;
        let name = folder.map(|folder| folder.name).unwrap_or_default();
        Ok(Named::Other(format!("智能文件夹「{name}」")))
    },
};

pub(super) fn smart_folder_row(folder: &SmartFolder) -> Result<Row, String> {
    let query = serde_json::to_value(&folder.query).map_err(json_error)?;
    Ok(row_of([("query", query)]))
}

fn write_smart_folder(
    repo_id: &LibraryKey,
    tx: &Transaction<'_>,
    id: &str,
    row: Option<&Row>,
) -> Result<(), String> {
    let folder = load_smart_folder(tx, repo_id, id).map_err(db_error)?;
    let (Some(folder), Some(query)) = (folder, row.and_then(|row| row.get("query"))) else {
        return Err(missing("智能文件夹"));
    };
    let folder = SmartFolder {
        query: serde_json::from_value(query.clone()).map_err(json_error)?,
        updated_at: now_rfc3339(),
        ..folder
    };
    save_smart_folder(tx, repo_id, &folder).map_err(db_error)
}

/// 收进这个文件夹就加的标签，`id` 是文件夹编号，最外层是空的。
pub(in super::super) static FOLDER_TAGS: RecordKind = RecordKind {
    name: "folderTags",
    sparse: false,
    read: |site, connection, id| {
        let rules = folder_tag_rows(connection, site.library())?;
        let rule = rules.into_iter().find(|(folder_id, _)| folder_id == id);
        Ok(rule.map(|(_, tags)| tags_row(&tags)))
    },
    write: |site, tx, id, _, row| write_folder_tags(site.library(), tx, id, row),
    named: |site, connection, id, row| (folder_info::FOLDER_INFO.named)(site, connection, id, row),
};

pub(super) fn tags_row(tags: &[String]) -> Row {
    row_of([("tags", json!(tags))])
}

/// 全部文件夹标签，文件夹编号 → 标签。文件夹暂时不见了的也在里面。
pub(super) fn folder_tag_rows(
    connection: &Connection,
    repo_id: &LibraryKey,
) -> Result<Vec<(String, Vec<String>)>, String> {
    let rows = connection
        .prepare_cached(
            "SELECT folder_id, tags_json FROM folder_tag_rules WHERE repo_id = ?1 ORDER BY 1",
        )
        .and_then(|mut statement| {
            let rows = statement.query_map([repo_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
            rows.collect::<Result<Vec<(String, String)>, _>>()
        })
        .map_err(db_error)?;
    rows.into_iter()
        .map(|(folder_id, tags)| Ok((folder_id, serde_json::from_str(&tags).map_err(json_error)?)))
        .collect()
}

fn write_folder_tags(
    repo_id: &LibraryKey,
    tx: &Transaction<'_>,
    folder_id: &str,
    row: Option<&Row>,
) -> Result<(), String> {
    gather::write_folder_tags(tx, repo_id, folder_id, &list(row))
}

/// 仓库动作的步骤和开没开。
pub(in super::super) static ACTION: RecordKind = RecordKind {
    name: "action",
    sparse: false,
    read: |site, connection, id| {
        let action = load_repository_action(connection, site.library(), id).map_err(db_error)?;
        Ok(action.as_ref().map(action_row))
    },
    write: |site, tx, id, _, row| {
        write_action(site.library(), tx, id, row)?;
        write_back(site, tx)
    },
    named: |site, connection, id, _| {
        let action = load_repository_action(connection, site.library(), id).map_err(db_error)?;
        let name = action.map(|action| action.name).unwrap_or_default();
        Ok(Named::Other(format!("动作「{name}」")))
    },
};

/// 步骤的编号不记：挂载的资源库每次同步都重新编。原文里的 `enabled` 也不记，写回来源时照这边的开没开补上。
pub(super) fn action_row(action: &RepositoryAction) -> Row {
    let steps = action.steps.iter().map(|step| {
        let step = row_of([
            ("kind", json!(step.step_kind)),
            ("label", json!(step.label)),
            ("status", json!(step.status)),
            ("config", step.config.clone()),
            ("raw", step.raw.clone()),
            ("unsupportedReason", json!(step.unsupported_reason)),
        ]);
        json!(step)
    });
    let mut raw = action.raw.clone();
    if let Some(raw) = raw.as_object_mut() {
        raw.remove("enabled");
    }
    row_of([
        ("enabled", json!(action.enabled)),
        ("steps", steps.collect()),
        ("raw", raw),
    ])
}

fn write_action(
    repo_id: &LibraryKey,
    tx: &Transaction<'_>,
    id: &str,
    row: Option<&Row>,
) -> Result<(), String> {
    let known = load_repository_action_steps(tx, repo_id, id).map_err(db_error)?;
    let row = row.ok_or_else(|| missing("动作"))?;
    let steps = row.get("steps").and_then(Value::as_array);
    let steps = steps.map(Vec::as_slice).unwrap_or_default();
    let changed = tx
        .execute(
            "UPDATE repository_actions SET enabled = ?3, raw_json = ?4, updated_at = ?5
             WHERE repo_id = ?1 AND action_id = ?2",
            params![
                repo_id,
                id,
                row.get("enabled").and_then(Value::as_bool).unwrap_or(false),
                row.get("raw").cloned().unwrap_or_default().to_string(),
                now_rfc3339()
            ],
        )
        .map_err(db_error)?;
    if changed == 0 {
        return Err(missing("动作"));
    }
    // 步数没变的原地改，编号留着；多了少了的整个换掉，跑过的记录里那几步也跟着去掉。
    let same = known.len() == steps.len();
    if !same {
        for table in ["repository_action_run_steps", "repository_action_steps"] {
            tx.execute(
                &format!(
                    "DELETE FROM {table} WHERE step_id IN (
                       SELECT step_id FROM repository_action_steps WHERE action_id = ?1
                     )"
                ),
                [id],
            )
            .map_err(db_error)?;
        }
    }
    let mut save = tx
        .prepare_cached(
            "INSERT INTO repository_action_steps (step_id, action_id, repo_id, step_kind, label,
               status, config_json, raw_json, unsupported_reason, sort_order)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(step_id) DO UPDATE SET
               step_kind = excluded.step_kind, label = excluded.label, status = excluded.status,
               config_json = excluded.config_json, raw_json = excluded.raw_json,
               unsupported_reason = excluded.unsupported_reason",
        )
        .map_err(db_error)?;
    for (index, step) in steps.iter().enumerate() {
        let text = |key: &str| step.get(key).and_then(Value::as_str);
        let json = |key: &str| step.get(key).cloned().unwrap_or_default().to_string();
        let known = known.get(index).filter(|_| same);
        let step_id =
            known.map_or_else(|| format!("{id}-step-{index}"), |step| step.step_id.clone());
        save.execute(params![
            step_id,
            id,
            repo_id,
            text("kind").unwrap_or_default(),
            text("label").unwrap_or_default(),
            text("status").unwrap_or_default(),
            json("config"),
            json("raw"),
            text("unsupportedReason"),
            index as i64
        ])
        .map_err(db_error)?;
    }
    Ok(())
}

/// 这台电脑上一条监视规则的标签，`id` 是规则编号。它在本机的登记库里，不和资源库的库一起提交，见 `operation::run`。
pub(in super::super) static WATCH_TAGS: RecordKind = RecordKind {
    name: "watchTags",
    sparse: false,
    read: |site, _, id| {
        let tags = gather::tags_of_watch_rule(site.service_root, id)?;
        Ok(tags.map(|tags| tags_row(&tags)))
    },
    write: |site, _, id, before, after| {
        gather::set_watch_rule_tags(site.service_root, id, &list(before), &list(after))
    },
    named: |site, _, id, _| {
        let source = gather::watch_rule_source(site.service_root, id)?;
        Ok(Named::Other(format!(
            "监视的文件夹「{}」",
            source.unwrap_or_default()
        )))
    },
};
