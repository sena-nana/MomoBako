//! `operations` 和 `operation_items` 两张表的存取。

use super::*;

/// 记录最多留这么多天、这么多件，先到为准。
const KEPT_DAYS: i64 = 90;
const KEPT_OPERATIONS: i64 = 2_000;

/// 一项动的是什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum What {
    /// 一个文件；`target` 是素材编号，没有索引过的文件是空的。
    File,
    /// 整个文件夹连同里面的；`target` 是文件夹编号。
    Folder,
    /// 一个空文件夹的新建（只有 `after`）或去掉（只有 `before`）。
    EmptyFolder,
    /// 一个素材的元数据；`before`、`after` 是第一次和最后一次修订。
    Metadata,
    /// 库里素材以外的一行；`target` 是 `<种类>/<编号>`，见 `records`。
    Record,
}

/// 一项走到哪了。动手之前先记「在做」「在退」，动完再记结果，所以停在这两种状态的要看磁盘才知道做没做成。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum ItemState {
    Pending,
    Moving,
    Done,
    /// 没做成，还是原来的样子。
    Failed,
    Undoing,
    /// 做过，又退回了。
    Undone,
    /// 没轮到就停了，不用做了。
    Skipped,
}

/// 文字和取值的对照，存库用。
macro_rules! stored_text {
    ($type:ty, $what:literal, $($text:literal => $value:path),+ $(,)?) => {
        impl $type {
            pub(in super::super) fn as_str(self) -> &'static str {
                match self { $($value => $text),+ }
            }

            pub(super) fn parse(value: &str) -> Result<Self, String> {
                match value {
                    $($text => Ok($value),)+
                    _ => Err(format!("操作记录里的{}认不出：{value}", $what)),
                }
            }
        }
    };
}

stored_text!(What, "对象",
    "file" => Self::File, "folder" => Self::Folder,
    "emptyFolder" => Self::EmptyFolder, "metadata" => Self::Metadata,
    "record" => Self::Record);
stored_text!(ItemState, "步骤状态",
    "pending" => Self::Pending, "moving" => Self::Moving, "done" => Self::Done,
    "failed" => Self::Failed, "undoing" => Self::Undoing, "undone" => Self::Undone,
    "skipped" => Self::Skipped);
stored_text!(OperationState, "状态",
    "running" => Self::Running, "done" => Self::Done,
    "undoing" => Self::Undoing, "undone" => Self::Undone);
stored_text!(OperationKind, "种类",
    "move" => Self::Move, "rename" => Self::Rename, "trash" => Self::Trash,
    "restore" => Self::Restore, "create" => Self::Create, "import" => Self::Import,
    "copy" => Self::Copy, "metadata" => Self::Metadata, "organize" => Self::Organize,
    "plugin" => Self::Plugin, "collection" => Self::Collection, "arrange" => Self::Arrange,
    "folderInfo" => Self::FolderInfo, "tag" => Self::Tag, "duplicate" => Self::Duplicate);

/// 文件的大小和修改时间。
pub(in super::super) type Stamp = (i64, String);

/// 文件在哪，或者元数据是哪一次修订。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(in super::super) enum Place {
    /// 资源库里的相对路径。收进来的文件带上当时的大小和修改时间，撤销前核对。
    Path {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stamp: Option<Stamp>,
    },
    /// 回收站里的相对路径；空的是还没放进去，动手前才定。文件带上放进去时的大小和修改时间，拿出来前核对。
    /// `folder_id` 是当时所在文件夹的编号，它后来改了名、挪了位置，放回时跟过去；在最外层的没有。
    Trash {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stamp: Option<Stamp>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder_id: Option<String>,
    },
    /// 修订号。
    Revision { id: String },
    /// 库里一行改过的几列；那一行没有时是空的。
    Record { value: Option<Row> },
}

impl Place {
    pub(in super::super) fn path(path: impl Into<String>) -> Self {
        Self::Path {
            path: path.into(),
            stamp: None,
        }
    }

    /// 回收站，具体放哪动手前才定。
    pub(super) fn trash() -> Self {
        Self::Trash {
            path: String::new(),
            stamp: None,
            folder_id: None,
        }
    }

    /// 资源库里的路径，在回收站里的没有。
    pub(in super::super) fn library_path(&self) -> Option<&str> {
        match self {
            Self::Path { path, .. } => Some(path),
            _ => None,
        }
    }
}

/// 存着的一项。
#[derive(Debug, Clone)]
pub(in super::super) struct Item {
    pub operation_id: String,
    pub position: i64,
    pub what: What,
    pub target: String,
    /// 做之前在哪；收进来和新建的没有。
    pub before: Option<Place>,
    /// 做之后在哪；去掉的空文件夹没有。
    pub after: Option<Place>,
    pub state: ItemState,
    pub error: Option<String>,
    /// 同一组的几项要么都做、要么都不做，见 `group`。
    pub group: Option<i64>,
}

impl Item {
    pub(in super::super) fn new(
        what: What,
        target: impl Into<String>,
        before: Option<Place>,
        after: Option<Place>,
    ) -> Self {
        Self {
            operation_id: String::new(),
            position: 0,
            what,
            target: target.into(),
            before,
            after,
            state: ItemState::Pending,
            error: None,
            group: None,
        }
    }

    /// 移动的起点和终点都在资源库里时给出两条路径。
    pub(in super::super) fn paths(&self) -> Option<(&str, &str)> {
        Some((
            self.before.as_ref()?.library_path()?,
            self.after.as_ref()?.library_path()?,
        ))
    }

    /// 在资源库里的那一头：在回收站里的是原来的位置。
    pub(super) fn home(&self) -> Option<&str> {
        [&self.before, &self.after]
            .into_iter()
            .flatten()
            .find_map(Place::library_path)
    }

    /// 要写进来或新建的，做之前没有。
    pub(super) fn is_new_entry(&self) -> bool {
        self.is_entry() && self.before.is_none()
    }

    /// 移到一半没能记下、也没能放回的，要看磁盘才知道到哪了。
    pub(super) fn is_stuck(&self) -> bool {
        matches!(self.state, ItemState::Moving | ItemState::Undoing)
    }

    /// 动的是文件或整个文件夹，不是元数据和库里的记录，也不是路上顺手建的空文件夹。
    pub(super) fn is_entry(&self) -> bool {
        matches!(self.what, What::File | What::Folder)
    }

    /// 出错或跳过了，什么也没动。
    pub(super) fn came_to_nothing(&self) -> bool {
        matches!(self.state, ItemState::Failed | ItemState::Skipped)
    }

    /// 借临时名字让位的那一步，不单算一项。
    pub(super) fn borrows_name(&self) -> bool {
        self.paths().is_some_and(|(_, to)| is_temporary(to))
    }

    /// 给人看的路径：做成了的在新位置，进了回收站的给原来的。
    pub(super) fn shown_path(&self) -> &str {
        let (first, second) = if matches!(self.state, ItemState::Done | ItemState::Undoing) {
            (&self.after, &self.before)
        } else {
            (&self.before, &self.after)
        };
        [first, second]
            .into_iter()
            .flatten()
            .find_map(Place::library_path)
            .unwrap_or_default()
    }
}

/// 一件事本身。
#[derive(Debug, Clone)]
pub(in super::super) struct Header {
    pub operation_id: String,
    /// 数据库里存着的，填进接口的用资源库自己那份。
    pub library_id: LibraryId,
    pub kind: OperationKind,
    pub summary: String,
    pub note: Option<String>,
    /// 种类自己要留的一句，整理计划放模板。
    pub detail: Option<String>,
    pub actor: String,
    pub session_id: Option<String>,
    pub state: OperationState,
    /// 撤销的次序：空的是没撤过，0 是撤过但不能再重做，其余越大越晚撤。
    pub undone_sequence: Option<i64>,
    pub created_at: String,
    pub updated_at: String,
}

const HEADER_COLUMNS: &str =
    "operation_id, repo_id, kind, summary, note, detail, actor, session_id,
     state, undone_sequence, created_at, updated_at";

fn invalid(error: String) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(0, Type::Text, error.into())
}

fn read_header(row: &rusqlite::Row<'_>) -> Result<Header, rusqlite::Error> {
    Ok(Header {
        operation_id: row.get(0)?,
        library_id: row.get(1)?,
        kind: OperationKind::parse(&row.get::<_, String>(2)?).map_err(invalid)?,
        summary: row.get(3)?,
        note: row.get(4)?,
        detail: row.get(5)?,
        actor: row.get(6)?,
        session_id: row.get(7)?,
        state: OperationState::parse(&row.get::<_, String>(8)?).map_err(invalid)?,
        undone_sequence: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

/// 按条件找几件事，`condition` 里可以带排序。
pub(in super::super) fn find_headers(
    connection: &Connection,
    condition: &str,
    values: &[&dyn rusqlite::ToSql],
) -> Result<Vec<Header>, rusqlite::Error> {
    let mut statement = connection.prepare_cached(&format!(
        "SELECT {HEADER_COLUMNS} FROM operations WHERE {condition}"
    ))?;
    let rows = statement.query_map(values, read_header)?;
    rows.collect()
}

pub(in super::super) fn load_header(
    connection: &Connection,
    repo_id: &LibraryKey,
    operation_id: &str,
) -> Result<Header, String> {
    find_headers(
        connection,
        "repo_id = ?1 AND operation_id = ?2",
        &[&repo_id, &operation_id],
    )
    .map_err(db_error)?
    .pop()
    .ok_or_else(|| "这件事的记录已经不在了".to_string())
}

/// 登记一件新事，并让这个窗口里撤了没重做的作废。
pub(super) fn insert_header(tx: &Transaction<'_>, header: &Header) -> Result<(), rusqlite::Error> {
    tx.execute(
        "INSERT INTO operations (
           operation_id, repo_id, sequence, kind, summary, note, detail, actor, session_id, state,
           undone_sequence, created_at, updated_at
         ) VALUES (
           ?1, ?2, (SELECT COALESCE(MAX(sequence), 0) + 1 FROM operations),
           ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, ?10, ?10
         )",
        params![
            header.operation_id,
            header.library_id,
            header.kind.as_str(),
            header.summary,
            header.note,
            header.detail,
            header.actor,
            header.session_id,
            header.state.as_str(),
            header.created_at
        ],
    )?;
    void_redo(tx, header)
}

/// 用户又做了 `header` 这件新的事，这个窗口里撤了没重做的作废。
fn void_redo(connection: &Connection, header: &Header) -> Result<(), rusqlite::Error> {
    if header.actor == Origin::UI {
        connection.execute(
            "UPDATE operations SET undone_sequence = 0
             WHERE repo_id = ?1 AND session_id IS ?2 AND actor = 'ui' AND undone_sequence > 0",
            params![header.library_id, header.session_id],
        )?;
    }
    Ok(())
}

/// 做到一半让别人先做了几件：这件要接着做，算最近的，Ctrl+Z 先撤它。
pub(super) fn keep_newest(
    connection: &mut Connection,
    header: &Header,
) -> Result<(), rusqlite::Error> {
    let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if put_last(&tx, &header.operation_id)? {
        void_redo(&tx, header)?;
    }
    tx.commit()
}

/// 把一件事排到最近，本来就是最近的不动。交回动过没有。
pub(super) fn put_last(
    connection: &Connection,
    operation_id: &str,
) -> Result<bool, rusqlite::Error> {
    let moved = connection.execute(
        "UPDATE operations SET sequence = (SELECT MAX(sequence) + 1 FROM operations)
         WHERE operation_id = ?1 AND sequence < (SELECT MAX(sequence) FROM operations)",
        [operation_id],
    )?;
    Ok(moved > 0)
}

/// 现在最近的一件排在第几。
pub(super) fn newest_sequence(connection: &Connection) -> Result<i64, String> {
    connection
        .query_row(
            "SELECT COALESCE(MAX(sequence), 0) FROM operations",
            [],
            |row| row.get(0),
        )
        .map_err(db_error)
}

pub(super) fn save_header(connection: &Connection, header: &Header) -> Result<(), String> {
    connection
        .execute(
            "UPDATE operations
             SET summary = ?2, note = ?3, state = ?4, undone_sequence = ?5, updated_at = ?6
             WHERE operation_id = ?1",
            params![
                header.operation_id,
                header.summary,
                header.note,
                header.state.as_str(),
                header.undone_sequence,
                now_rfc3339()
            ],
        )
        .map(|_| ())
        .map_err(db_error)
}

pub(super) fn delete_operation(
    connection: &Connection,
    operation_id: &str,
) -> Result<(), rusqlite::Error> {
    connection
        .execute(
            "DELETE FROM operations WHERE operation_id = ?1",
            [operation_id],
        )
        .map(|_| ())
}

/// 下一个撤销次序。
pub(super) fn next_undone_sequence(connection: &Connection) -> Result<i64, String> {
    connection
        .query_row(
            "SELECT COALESCE(MAX(undone_sequence), 0) + 1 FROM operations",
            [],
            |row| row.get(0),
        )
        .map_err(db_error)
}

fn place_text(place: &Option<Place>) -> Result<Option<String>, rusqlite::Error> {
    place
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))
}

pub(super) fn insert_item(connection: &Connection, item: &Item) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            "INSERT INTO operation_items (
               operation_id, position, what, target, before_json, after_json, state, error,
               group_number
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )?
        .execute(params![
            item.operation_id,
            item.position,
            item.what.as_str(),
            item.target,
            place_text(&item.before)?,
            place_text(&item.after)?,
            item.state.as_str(),
            item.error,
            item.group
        ])
        .map(|_| ())
}

/// 接着往一件事里加，下一项是第几项。
pub(super) fn next_position(connection: &Connection, operation_id: &str) -> Result<usize, String> {
    connection
        .query_row(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM operation_items WHERE operation_id = ?1",
            [operation_id],
            |row| row.get::<_, i64>(0),
        )
        .map(|next| next as usize)
        .map_err(db_error)
}

/// 一项的状态、位置和说明都照现在的写回去。
///
/// 库里的记录改前改后是什么样，记下以后不会再变，只写状态：一项可能是十万件的名单，不值得来回写。
pub(super) fn save_item(connection: &Connection, item: &Item) -> Result<(), rusqlite::Error> {
    if item.what == What::Record {
        return connection
            .prepare_cached(
                "UPDATE operation_items SET state = ?3, error = ?4
                 WHERE operation_id = ?1 AND position = ?2",
            )?
            .execute(params![
                item.operation_id,
                item.position,
                item.state.as_str(),
                item.error
            ])
            .map(|_| ());
    }
    connection
        .prepare_cached(
            "UPDATE operation_items
             SET what = ?3, target = ?4, before_json = ?5, after_json = ?6, state = ?7, error = ?8
             WHERE operation_id = ?1 AND position = ?2",
        )?
        .execute(params![
            item.operation_id,
            item.position,
            item.what.as_str(),
            item.target,
            place_text(&item.before)?,
            place_text(&item.after)?,
            item.state.as_str(),
            item.error
        ])
        .map(|_| ())
}

/// 库里的一行改前、改后记的内容变了。平常不变，所以 [`save_item`] 不写它们：整批次序有好几兆。
pub(super) fn save_record(connection: &Connection, item: &Item) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            "UPDATE operation_items SET before_json = ?3, after_json = ?4
             WHERE operation_id = ?1 AND position = ?2",
        )?
        .execute(params![
            item.operation_id,
            item.position,
            place_text(&item.before)?,
            place_text(&item.after)?
        ])
        .map(|_| ())
}

const ITEM_COLUMNS: &str = "item.operation_id, item.position, item.what, item.target,
     item.before_json, item.after_json, item.state, item.error, item.group_number";

fn read_item(row: &rusqlite::Row<'_>) -> Result<Item, rusqlite::Error> {
    let place = |text: Option<String>| {
        text.map(|text| serde_json::from_str::<Place>(&text))
            .transpose()
            .map_err(|error| invalid(error.to_string()))
    };
    Ok(Item {
        operation_id: row.get(0)?,
        position: row.get(1)?,
        what: What::parse(&row.get::<_, String>(2)?).map_err(invalid)?,
        target: row.get(3)?,
        before: place(row.get(4)?)?,
        after: place(row.get(5)?)?,
        state: ItemState::parse(&row.get::<_, String>(6)?).map_err(invalid)?,
        error: row.get(7)?,
        group: row.get(8)?,
    })
}

/// 内容认不出的一项记日志跳过，不能因为它挡住别的事；库本身的错照样报。
fn readable(
    repo_id: &LibraryKey,
    row: Result<Item, rusqlite::Error>,
) -> Option<Result<Item, rusqlite::Error>> {
    match row {
        Err(error @ rusqlite::Error::FromSqlConversionFailure(..)) => {
            log_operation(
                "error",
                "stepUnreadable",
                "操作记录里有一步认不出来，先跳过。",
                repo_id.repo_id(),
                serde_json::json!({ "error": error.to_string() }),
            );
            None
        }
        row => Some(row),
    }
}

/// 按次序看一件事里符合条件的几项，`visit` 交回假就不再往下读。一件事可能有十万项，只要头几项时用它。
pub(super) fn visit_items(
    connection: &Connection,
    operation_id: &str,
    condition: &str,
    mut visit: impl FnMut(Item) -> Result<bool, String>,
) -> Result<(), String> {
    let mut statement = connection
        .prepare_cached(&format!(
            "SELECT {ITEM_COLUMNS} FROM operation_items item
             WHERE item.operation_id = ?1 AND {condition} ORDER BY item.position"
        ))
        .map_err(db_error)?;
    let mut rows = statement.query([operation_id]).map_err(db_error)?;
    while let Some(row) = rows.next().map_err(db_error)? {
        if !visit(read_item(row).map_err(db_error)?)? {
            break;
        }
    }
    Ok(())
}

pub(in super::super) fn load_items(
    connection: &Connection,
    operation_id: &str,
) -> Result<Vec<Item>, String> {
    let mut items = Vec::new();
    visit_items(connection, operation_id, "TRUE", |item| {
        items.push(item);
        Ok(true)
    })?;
    Ok(items)
}

/// 回收站里 `wanted` 这些位置上的文件当初是哪个素材，和放进去时的样子。没有记录的不在里面。
pub(super) fn assets_put_in_trash(
    connection: &Connection,
    repo_id: &LibraryKey,
    wanted: &HashSet<&str>,
) -> Result<HashMap<String, (String, Option<Stamp>)>, String> {
    let mut statement = connection
        .prepare_cached(&format!(
            "SELECT {ITEM_COLUMNS}
             FROM operation_items item JOIN operations operation USING (operation_id)
             WHERE operation.repo_id = ?1 AND item.what = 'file' AND item.target != ''
               AND (instr(item.before_json, '{{\"trash\"') = 1
                    OR instr(item.after_json, '{{\"trash\"') = 1)"
        ))
        .map_err(db_error)?;
    let mut found = HashMap::new();
    let mut rows = statement.query([repo_id]).map_err(db_error)?;
    while let Some(row) = rows.next().map_err(db_error)? {
        let Some(item) = readable(repo_id, read_item(row)) else {
            continue;
        };
        let item = item.map_err(db_error)?;
        for place in [&item.before, &item.after].into_iter().flatten() {
            if let Place::Trash { path, stamp, .. } = place {
                if wanted.contains(path.as_str()) {
                    found.insert(path.clone(), (item.target.clone(), stamp.clone()));
                }
            }
        }
    }
    Ok(found)
}

/// 没做完的事里，还没有定论的文件和文件夹。绝大多数时候一条也没有。
pub(super) fn load_unsettled_items(
    connection: &Connection,
    repo_id: &LibraryKey,
) -> Result<Vec<Item>, String> {
    connection
        .prepare_cached(&format!(
            "SELECT {ITEM_COLUMNS}
             FROM operation_items item JOIN operations operation USING (operation_id)
             WHERE operation.repo_id = ?1 AND operation.state IN ('running', 'undoing')
               AND item.what IN ('file', 'folder')
               AND item.state IN ('pending', 'moving', 'undoing')
             ORDER BY operation.sequence, item.position"
        ))
        .and_then(|mut statement| {
            let rows = statement.query_map([repo_id], read_item)?;
            rows.filter_map(|row| readable(repo_id, row)).collect()
        })
        .map_err(db_error)
}

/// 清掉太旧的记录，只删记录不动文件。没做完的（标签改了一半的也是），和做完还能退回的整理计划不清。
pub(super) fn prune(connection: &Connection, repo_id: &LibraryKey) -> Result<(), String> {
    let oldest = (OffsetDateTime::now_utc() - time::Duration::days(KEPT_DAYS))
        .format(&Rfc3339)
        .map_err(|error| error.to_string())?;
    let removed = connection
        .execute(
            "DELETE FROM operations
             WHERE repo_id = ?1 AND state IN ('done', 'undone')
               AND NOT (kind = 'organize' AND state = 'done')
               AND operation_id NOT IN (SELECT operation_id FROM tag_changes)
               AND (created_at < ?2 OR sequence <= COALESCE((
                 SELECT sequence FROM operations WHERE repo_id = ?1
                 ORDER BY sequence DESC LIMIT 1 OFFSET ?3
               ), 0))",
            params![repo_id, oldest, KEPT_OPERATIONS],
        )
        .map_err(db_error)?;
    if removed > 0 {
        log_operation(
            "info",
            "recordsPruned",
            "清掉了太旧的操作记录。",
            repo_id.repo_id(),
            serde_json::json!({ "removed": removed }),
        );
    }
    Ok(())
}
