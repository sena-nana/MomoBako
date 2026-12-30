//! 合集、名单和次序在操作记录里的样子：一行怎么读、怎么写回去。
//!
//! 写回去时别的东西可能已经变了（上级合集删了、里面又放了东西），对不上的不写，返回一句原因。

use super::*;
use crate::services::repository::operation::{Named, RecordKind, Row};
use serde_json::{json, Value};

/// 合集自己，`id` 是合集编号。
pub(in super::super) static COLLECTION: RecordKind = RecordKind {
    name: "collection",
    sparse: false,
    read: |_, connection, id| read_collection(connection, id),
    write: |site, tx, id, _, row| write_collection(site.library(), tx, id, row),
    named: |_, connection, id, row| {
        let found = read_collection(connection, id)?;
        let name = [found.as_ref(), row]
            .into_iter()
            .flatten()
            .find_map(|row| row.get("name").and_then(Value::as_str));
        Ok(Named::Other(format!(
            "合集「{}」",
            name.unwrap_or_default()
        )))
    },
};

/// 一件素材在一个合集或文件夹里，`id` 是 `<collection|folder>/<编号>/<素材编号>`。
pub(in super::super) static PLACEMENT: RecordKind = RecordKind {
    name: "placement",
    sparse: false,
    read: |site, connection, id| {
        let (container, asset_id) = Container::with_asset(id)?;
        read_placement(site.library(), connection, &container, asset_id)
    },
    write: |site, tx, id, _, row| {
        let (container, asset_id) = Container::with_asset(id)?;
        write_placement(site.library(), tx, &container, asset_id, row)
    },
    named: |_, connection, id, _| Named::asset(connection, Container::with_asset(id)?.1),
};

/// 头一次手动排之前给整批补上的次序，`id` 是 `<collection|folder>/<编号>`，内容是素材编号 → 次序。
pub(in super::super) static PLACEMENT_ORDER: RecordKind = RecordKind {
    name: "placementOrder",
    sparse: true,
    read: |site, connection, id| read_order(site.library(), connection, &Container::parse(id)?),
    write: |site, tx, id, before, after| {
        write_order(site.library(), tx, &Container::parse(id)?, before, after)
    },
    named: |site, connection, id, row| {
        let container = Container::parse(id)?;
        match container.kind {
            ContainerKind::Collection => (COLLECTION.named)(site, connection, container.id, row),
            ContainerKind::Folder => {
                (folder_info::FOLDER_INFO.named)(site, connection, container.id, row)
            }
        }
    },
};

/// 删掉一个合集时它的整份名单，`id` 是合集编号，内容是素材编号 → [次序, 什么时候放进来的]。
pub(in super::super) static COLLECTION_MEMBERS: RecordKind = RecordKind {
    name: "collectionMembers",
    sparse: true,
    read: |site, connection, id| read_members(site.library(), connection, id),
    write: |site, tx, id, before, after| write_members(site.library(), tx, id, before, after),
    named: |site, connection, id, _| (COLLECTION.named)(site, connection, id, None),
};

/// 排次序的是哪种地方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum ContainerKind {
    Collection,
    Folder,
}

impl ContainerKind {
    pub(in super::super) fn as_str(self) -> &'static str {
        match self {
            Self::Collection => "collection",
            Self::Folder => "folder",
        }
    }
}

/// 一个合集，或者一个文件夹（最外层的编号是空的）。
#[derive(Debug, Clone, Copy)]
pub(in super::super) struct Container<'i> {
    pub(in super::super) kind: ContainerKind,
    pub(in super::super) id: &'i str,
}

impl<'i> Container<'i> {
    pub(in super::super) fn collection(id: &'i str) -> Self {
        let kind = ContainerKind::Collection;
        Self { kind, id }
    }

    pub(in super::super) fn folder(id: &'i str) -> Self {
        let kind = ContainerKind::Folder;
        Self { kind, id }
    }

    /// 现在是不是按手动次序看。
    pub(super) fn is_manual(
        &self,
        connection: &Connection,
        library: &LibraryKey,
    ) -> Result<bool, String> {
        let (table, id) = match self.kind {
            ContainerKind::Collection => ("collections", "collection_id"),
            ContainerKind::Folder => ("folder_info", "folder_id"),
        };
        exists(
            connection,
            &format!(
                "SELECT 1 FROM {table} WHERE repo_id = ?1 AND {id} = ?2 AND manual_order != 0"
            ),
            &[&library, &self.id],
        )
    }

    /// 在操作记录里的编号，整批次序用。
    pub(super) fn path(&self) -> String {
        format!("{}/{}", self.kind.as_str(), self.id)
    }

    /// 一件素材在这里的那一行，在操作记录里的编号。
    pub(super) fn placement(&self, asset_id: &str) -> String {
        format!("{}/{asset_id}", self.path())
    }

    pub(super) fn parse(text: &'i str) -> Result<Self, String> {
        let (kind, id) = text.split_once('/').unwrap_or((text, ""));
        let kind = match kind {
            "collection" => ContainerKind::Collection,
            "folder" => ContainerKind::Folder,
            _ => return Err(format!("操作记录里的位置认不出：{text}")),
        };
        Ok(Self { kind, id })
    }

    /// 拆出后面跟着的素材编号。合集和文件夹的编号里没有斜杠。
    fn with_asset(text: &'i str) -> Result<(Self, &'i str), String> {
        let container = Self::parse(text)?;
        let (id, asset_id) = container
            .id
            .split_once('/')
            .ok_or_else(|| format!("操作记录里少了素材编号：{text}"))?;
        Ok((Self { id, ..container }, asset_id))
    }
}

fn text(row: &Row, key: &str) -> Option<String> {
    row.get(key).and_then(Value::as_str).map(str::to_string)
}

/// 去掉空着的列。
fn row_of<const N: usize>(columns: [(&str, Value); N]) -> Row {
    columns
        .into_iter()
        .filter(|(_, value)| !value.is_null())
        .map(|(key, value)| (key.to_string(), value))
        .collect()
}

pub(super) fn exists(
    connection: &Connection,
    sql: &str,
    values: &[&dyn rusqlite::ToSql],
) -> Result<bool, String> {
    connection
        .prepare_cached(sql)
        .and_then(|mut statement| statement.exists(values))
        .map_err(db_error)
}

fn read_collection(connection: &Connection, id: &str) -> Result<Option<Row>, String> {
    connection
        .prepare_cached(
            "SELECT parent_id, name, icon, color, note, manual_order, sort_order, created_at
             FROM collections WHERE collection_id = ?1",
        )
        .and_then(|mut statement| {
            statement
                .query_row([id], |row| {
                    let text = |index| row.get::<_, Option<String>>(index);
                    Ok(row_of([
                        ("parentId", json!(text(0)?)),
                        ("name", json!(text(1)?)),
                        ("icon", json!(text(2)?)),
                        ("color", json!(text(3)?)),
                        ("note", json!(text(4)?)),
                        ("manualOrder", json!(row.get::<_, bool>(5)?)),
                        ("sortOrder", json!(row.get::<_, i64>(6)?)),
                        ("createdAt", json!(text(7)?)),
                    ]))
                })
                .optional()
        })
        .map_err(db_error)
}

fn write_collection(
    library: &LibraryKey,
    tx: &Transaction<'_>,
    id: &str,
    row: Option<&Row>,
) -> Result<(), String> {
    let Some(row) = row else {
        let used = exists(
            tx,
            "SELECT 1 FROM collections WHERE repo_id = ?1 AND parent_id = ?2
             UNION ALL
             SELECT 1 FROM placements
             WHERE repo_id = ?1 AND container_kind = 'collection' AND container_id = ?2",
            &[&library, &id],
        )?;
        if used {
            return Err("里面后来又放了东西，留着没有删".to_string());
        }
        return tx
            .execute("DELETE FROM collections WHERE collection_id = ?1", [id])
            .map(|_| ())
            .map_err(db_error);
    };
    let parent = text(row, "parentId");
    if let Some(parent) = &parent {
        refuse_parent(library, tx, id, parent)?;
    }
    tx.prepare_cached(
        "INSERT INTO collections (
           collection_id, repo_id, parent_id, name, icon, color, note, manual_order, sort_order,
           created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(collection_id) DO UPDATE SET
           parent_id = excluded.parent_id, name = excluded.name, icon = excluded.icon,
           color = excluded.color, note = excluded.note, manual_order = excluded.manual_order,
           sort_order = excluded.sort_order, created_at = excluded.created_at,
           updated_at = excluded.updated_at",
    )
    .and_then(|mut statement| {
        statement.execute(params![
            id,
            library,
            parent,
            text(row, "name").unwrap_or_default(),
            text(row, "icon"),
            text(row, "color"),
            text(row, "note"),
            row.get("manualOrder")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            row.get("sortOrder").and_then(Value::as_i64).unwrap_or(0),
            text(row, "createdAt").unwrap_or_else(now_rfc3339),
            now_rfc3339(),
        ])
    })
    .map(|_| ())
    .map_err(db_error)
}

/// `parent` 能不能当 `id` 的上级：得还在，而且不能是它自己或者它里面的。
pub(super) fn refuse_parent(
    library: &LibraryKey,
    connection: &Connection,
    id: &str,
    parent: &str,
) -> Result<(), String> {
    // UNION 去重，库里万一已经绕成了圈也停得下来。
    let above = connection
        .prepare_cached(
            "WITH RECURSIVE above(id) AS (
               SELECT collection_id FROM collections WHERE repo_id = ?1 AND collection_id = ?2
               UNION
               SELECT parent_id FROM collections JOIN above ON collection_id = above.id
               WHERE parent_id IS NOT NULL
             ) SELECT id FROM above",
        )
        .and_then(|mut statement| {
            statement
                .query_map(params![library, parent], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(db_error)?;
    if above.is_empty() {
        return Err("上级合集已经不在了".to_string());
    }
    if above.iter().any(|above| above == id) {
        return Err("合集不能放进自己或者自己里面的合集".to_string());
    }
    Ok(())
}

fn read_placement(
    library: &LibraryKey,
    connection: &Connection,
    container: &Container<'_>,
    asset_id: &str,
) -> Result<Option<Row>, String> {
    connection
        .prepare_cached(
            "SELECT rank, added_at FROM placements
             WHERE repo_id = ?1 AND container_kind = ?2 AND container_id = ?3 AND asset_id = ?4",
        )
        .and_then(|mut statement| {
            statement
                .query_row(
                    params![library, container.kind.as_str(), container.id, asset_id],
                    |row| {
                        // 文件夹里的只是次序，什么时候记的没有意义，不拿它比。
                        let member = container.kind == ContainerKind::Collection;
                        let added_at = member.then(|| row.get::<_, String>(1)).transpose()?;
                        Ok(row_of([
                            ("rank", json!(row.get::<_, Option<String>>(0)?)),
                            ("addedAt", json!(added_at)),
                        ]))
                    },
                )
                .optional()
        })
        .map_err(db_error)
}

fn write_placement(
    library: &LibraryKey,
    tx: &Transaction<'_>,
    container: &Container<'_>,
    asset_id: &str,
    row: Option<&Row>,
) -> Result<(), String> {
    let kind = container.kind.as_str();
    let Some(row) = row else {
        return tx
            .prepare_cached(
                "DELETE FROM placements WHERE repo_id = ?1 AND container_kind = ?2
                   AND container_id = ?3 AND asset_id = ?4",
            )
            .and_then(|mut statement| {
                statement.execute(params![library, kind, container.id, asset_id])
            })
            .map(|_| ())
            .map_err(db_error);
    };
    if container.kind == ContainerKind::Collection
        && !exists(
            tx,
            "SELECT 1 FROM collections WHERE repo_id = ?1 AND collection_id = ?2",
            &[&library, &container.id],
        )?
    {
        return Err("合集已经不在了".to_string());
    }
    let added_at = text(row, "addedAt").unwrap_or_else(now_rfc3339);
    put_placement(
        library,
        tx,
        container,
        asset_id,
        text(row, "rank").as_deref(),
        &added_at,
    )
}

fn put_placement(
    library: &LibraryKey,
    tx: &Transaction<'_>,
    container: &Container<'_>,
    asset_id: &str,
    rank: Option<&str>,
    added_at: &str,
) -> Result<(), String> {
    let kind = container.kind.as_str();
    tx.prepare_cached(
        "INSERT INTO placements (repo_id, container_kind, container_id, asset_id, rank, added_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(repo_id, container_kind, container_id, asset_id)
         DO UPDATE SET rank = excluded.rank, added_at = excluded.added_at",
    )
    .and_then(|mut statement| {
        statement.execute(params![
            library,
            kind,
            container.id,
            asset_id,
            rank,
            added_at
        ])
    })
    .map(|_| ())
    .map_err(db_error)
}

/// 排过次序的全部素材。一件也没有时是空的一行，不是没有这一行：地方一直在。
fn read_order(
    library: &LibraryKey,
    connection: &Connection,
    container: &Container<'_>,
) -> Result<Option<Row>, String> {
    connection
        .prepare_cached(
            "SELECT asset_id, rank FROM placements
             WHERE repo_id = ?1 AND container_kind = ?2 AND container_id = ?3 AND rank IS NOT NULL",
        )
        .and_then(|mut statement| {
            statement
                .query_map(
                    params![library, container.kind.as_str(), container.id],
                    |row| Ok((row.get::<_, String>(0)?, json!(row.get::<_, String>(1)?))),
                )?
                .collect::<Result<Row, _>>()
        })
        .map(Some)
        .map_err(db_error)
}

/// 名单多过这么多件时，写回去以前先放大页缓存。
const MANY_MEMBERS: usize = 5_000;

/// 合集的整份名单。合集一直在，没有成员时是空的一行。
fn read_members(
    library: &LibraryKey,
    connection: &Connection,
    collection_id: &str,
) -> Result<Option<Row>, String> {
    connection
        .prepare_cached(
            "SELECT asset_id, rank, added_at FROM placements
             WHERE repo_id = ?1 AND container_kind = 'collection' AND container_id = ?2",
        )
        .and_then(|mut statement| {
            statement
                .query_map(params![library, collection_id], |row| {
                    let rank = row.get::<_, Option<String>>(1)?;
                    let added_at = row.get::<_, String>(2)?;
                    Ok((row.get(0)?, json!([rank, added_at])))
                })?
                .collect::<Result<Row, _>>()
        })
        .map(Some)
        .map_err(db_error)
}

/// 只写变了的几件：没有的放回来，多的拿掉。
fn write_members(
    library: &LibraryKey,
    tx: &Transaction<'_>,
    collection_id: &str,
    before: Option<&Row>,
    after: Option<&Row>,
) -> Result<(), String> {
    let none = Row::new();
    let (before, after) = (before.unwrap_or(&none), after.unwrap_or(&none));
    if after.len() > MANY_MEMBERS {
        // 次序那个索引是乱着插的，默认 2 MB 的页缓存放不下，每插一件都要读写磁盘。只管这个连接，用完就关了。
        tx.execute_batch("PRAGMA cache_size = -65536")
            .map_err(db_error)?;
    }
    let container = Container::collection(collection_id);
    let gone = before.keys().filter(|id| !after.contains_key(*id));
    for asset_id in gone {
        write_placement(library, tx, &container, asset_id, None)?;
    }
    // 没有的直接加：带 `ON CONFLICT` 的每插一件都要先备份碰到的几页，十万件时大半时间花在这上面。
    let mut insert = tx
        .prepare_cached(
            "INSERT INTO placements (repo_id, container_kind, container_id, asset_id, rank, added_at)
             VALUES (?1, 'collection', ?2, ?3, ?4, ?5)",
        )
        .map_err(db_error)?;
    let changed = after
        .iter()
        .filter(|(id, one)| before.get(*id) != Some(*one));
    for (asset_id, member) in changed {
        let (rank, added_at) =
            <(Option<String>, String)>::deserialize(member).map_err(json_error)?;
        if before.contains_key(asset_id) {
            put_placement(
                library,
                tx,
                &container,
                asset_id,
                rank.as_deref(),
                &added_at,
            )?;
        } else {
            insert
                .execute(params![library, collection_id, asset_id, rank, added_at])
                .map_err(db_error)?;
        }
    }
    Ok(())
}

/// 只写变了的几件。
fn write_order(
    library: &LibraryKey,
    tx: &Transaction<'_>,
    container: &Container<'_>,
    before: Option<&Row>,
    after: Option<&Row>,
) -> Result<(), String> {
    let none = Row::new();
    let (before, after) = (before.unwrap_or(&none), after.unwrap_or(&none));
    let ids = before
        .keys()
        .chain(after.keys().filter(|id| !before.contains_key(*id)));
    for asset_id in ids {
        let rank = after.get(asset_id);
        if before.get(asset_id) != rank {
            set_rank(
                library,
                tx,
                container,
                asset_id,
                rank.and_then(Value::as_str),
            )?;
        }
    }
    Ok(())
}

/// 给一件素材次序，或者去掉次序。合集里没有这一件时不放进去：补次序不是放进合集。
pub(super) fn set_rank(
    library: &LibraryKey,
    tx: &Transaction<'_>,
    container: &Container<'_>,
    asset_id: &str,
    rank: Option<&str>,
) -> Result<(), String> {
    let key = params![
        library,
        container.kind.as_str(),
        container.id,
        asset_id,
        rank,
        now_rfc3339()
    ];
    let sql = match (container.kind, rank) {
        (ContainerKind::Collection, _) => {
            "UPDATE placements SET rank = ?5 WHERE repo_id = ?1 AND container_kind = ?2
               AND container_id = ?3 AND asset_id = ?4 AND ?6 IS NOT NULL"
        }
        (ContainerKind::Folder, Some(_)) => {
            "INSERT INTO placements (repo_id, container_kind, container_id, asset_id, rank, added_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(repo_id, container_kind, container_id, asset_id)
             DO UPDATE SET rank = excluded.rank"
        }
        // 文件夹里的一行只是次序，没有次序就没有这一行。
        (ContainerKind::Folder, None) => {
            "DELETE FROM placements WHERE repo_id = ?1 AND container_kind = ?2
               AND container_id = ?3 AND asset_id = ?4 AND ?5 IS NULL AND ?6 IS NOT NULL"
        }
    };
    tx.prepare_cached(sql)
        .and_then(|mut statement| statement.execute(key))
        .map(|_| ())
        .map_err(db_error)
}

/// 库里还是 `from` 时才换成 `to`，不是就不动：分批写的时候这一件可能被拿出去又放回来，已经有了新的次序。
pub(super) fn replace_rank(
    library: &LibraryKey,
    tx: &Transaction<'_>,
    container: &Container<'_>,
    asset_id: &str,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<(), String> {
    let kind = container.kind.as_str();
    let now = tx
        .prepare_cached(
            "SELECT rank FROM placements WHERE repo_id = ?1 AND container_kind = ?2
               AND container_id = ?3 AND asset_id = ?4",
        )
        .and_then(|mut statement| {
            let key = params![library, kind, container.id, asset_id];
            let rank = statement.query_row(key, |row| row.get::<_, Option<String>>(0));
            rank.optional()
        })
        .map_err(db_error)?;
    if now.flatten().as_deref() != from {
        return Ok(());
    }
    set_rank(library, tx, container, asset_id, to)
}
