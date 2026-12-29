//! 元数据改动的登记和恢复。
//!
//! 一项只存修订号：第一次修订之前、最后一次修订之后各是什么样，都从 `revisions` 里读。恢复时只碰这件事改过
//! 的字段，而且现在的值得还是当时留下的那个；恢复本身是一条新修订，不动以前的。标签例外：只收回当时增减的那几个，
//! 后来另外加的、去掉的都留着，不挡着撤销，见 [`tags::TagStep`]。

use super::*;

const TAGS: &str = "tagGroups";

/// 登记「在做」时写下的一串标签。
pub(super) fn tags_place(tags: &[String]) -> Place {
    let value = Row::from([(TAGS.to_string(), serde_json::json!(tags))]);
    Place::Record { value: Some(value) }
}

/// 这件事改过的字段，做之前和做之后各是什么。
struct Changed {
    key: String,
    before: Option<serde_json::Value>,
    after: Option<serde_json::Value>,
}

/// 一件事改过的字段，和做之前、做之后每一项是谁填的。
struct Changes {
    fields: Vec<Changed>,
    /// 以前的修订没有记，为空。
    before: Option<Origins>,
    after: Option<Origins>,
}

/// 最近一次修订的次序，用来认出随后一次改动写下了哪几条。
pub(super) fn latest_revision_mark(tx: &Transaction<'_>) -> Result<i64, String> {
    tx.query_row("SELECT COALESCE(MAX(rowid), 0) FROM revisions", [], |row| {
        row.get(0)
    })
    .map_err(db_error)
}

/// `mark` 以后给这个素材写下的第一条和最后一条修订。
pub(super) fn revisions_since(
    tx: &Transaction<'_>,
    asset_id: &str,
    mark: i64,
) -> Result<Option<(String, String)>, String> {
    let ids = tx
        .prepare_cached(
            "SELECT revision_id FROM revisions WHERE asset_id = ?1 AND rowid > ?2 ORDER BY rowid",
        )
        .and_then(|mut statement| {
            statement
                .query_map(params![asset_id, mark], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(db_error)?;
    Ok(ids.first().cloned().zip(ids.last().cloned()))
}

/// 这个素材最近一次修订。
pub(in super::super) fn latest_revision(
    tx: &Transaction<'_>,
    asset_id: &str,
) -> Result<Option<String>, String> {
    Ok(revisions_since(tx, asset_id, 0)?.map(|(_, last)| last))
}

fn load_changes(tx: &Transaction<'_>, item: &Item) -> Result<Changes, String> {
    // 断在写来源以后、照登记补做的，只有前后的标签。
    if let (Some(Place::Record { value: before }), Some(Place::Record { value: after })) =
        (&item.before, &item.after)
    {
        let value = |row: &Option<Row>| row.as_ref().and_then(|row| row.get(TAGS)).cloned();
        let tags = Changed {
            key: TAGS.to_string(),
            before: value(before),
            after: value(after),
        };
        return Ok(Changes {
            fields: vec![tags],
            before: None,
            after: None,
        });
    }
    let snapshot = |place: &Option<Place>| {
        let Some(Place::Revision { id }) = place else {
            return Err("操作记录里少了修订号".to_string());
        };
        let revision = load_revision_by_id(tx, id)
            .map_err(db_error)?
            .ok_or_else(|| "当时的修改历史已经不在了".to_string())?;
        let origins = load_revision_origins(tx, id).map_err(db_error)?;
        Ok((revision, origins))
    };
    let (first, first_origins) = snapshot(&item.before)?;
    let (last, last_origins) = snapshot(&item.after)?;
    let (first, last) = (first.before, last.after);
    let keys = [&first, &last]
        .into_iter()
        .filter_map(serde_json::Value::as_object)
        .flat_map(|fields| fields.keys())
        .collect::<std::collections::BTreeSet<_>>();
    let fields = keys
        .into_iter()
        .filter(|key| first.get(key) != last.get(key))
        .map(|key| Changed {
            key: key.clone(),
            before: first.get(key).cloned(),
            after: last.get(key).cloned(),
        })
        .collect();
    Ok(Changes {
        fields,
        before: first_origins.map(|origins| origins.before),
        after: last_origins.map(|origins| origins.after),
    })
}

/// 把一个素材的元数据恢复成做之前（退回）或做之后（重做）的样子，同一个事务里记下这一项的新状态。
/// 有一个字段后来又改过就都不动。
pub(super) fn restore(
    site: &Site<'_>,
    connection: &mut Connection,
    item: &Item,
    direction: Direction,
) -> Result<(), String> {
    let (operation, source) = match direction {
        Direction::Forward => ("revision.redo", "redo"),
        Direction::Back => ("revision.undo", "undo"),
    };
    let asset_id = &item.target;
    revision::change_metadata(
        site.service_root,
        &site.repo,
        connection,
        asset_id,
        source,
        |tx| {
            if load_asset_summary_from_transaction(tx, site.library(), asset_id)
                .map_err(db_error)?
                .is_none()
            {
                return Err("素材已经不在资源库里".to_string());
            }
            // 没动的字段来源照旧，换回来的用当时的。
            let MetadataState {
                values: mut fields,
                mut origins,
            } = MetadataState::load(tx, asset_id).map_err(db_error)?;
            let mut touched = false;
            let changes = load_changes(tx, item)?;
            let recorded = match direction {
                Direction::Forward => changes.after,
                Direction::Back => changes.before,
            }
            .unwrap_or_default();
            let list = metadata_tags_from_tag_groups;
            for change in changes.fields {
                let (expected, mut wanted) = match direction {
                    Direction::Forward => (change.before, change.after),
                    Direction::Back => (change.after, change.before),
                };
                let current = fields.get(&change.key);
                let mut whole = current == expected.as_ref();
                if change.key == TAGS {
                    let step = tags::TagStep::load(tx, site.library(), &item.operation_id)?;
                    let (now, to) = (list(current), list(wanted.as_ref()));
                    let next = step.tags(&now, &list(expected.as_ref()), &to)?;
                    if next == now {
                        continue;
                    }
                    if next != to {
                        whole = false;
                        wanted = Some(serde_json::json!(next));
                    }
                } else if current == wanted.as_ref() {
                    continue;
                } else if !whole {
                    return Err(CHANGED_SINCE.to_string());
                }
                touched = true;
                if whole {
                    match recorded.get(&change.key) {
                        Some(by) => origins.insert(change.key.clone(), by.clone()),
                        None => origins.remove(&change.key),
                    };
                }
                match wanted {
                    Some(value) => fields.insert(change.key, value),
                    None => fields.remove(&change.key),
                };
            }
            if touched {
                let target = serde_json::json!(fields);
                apply_revision_state(
                    tx,
                    site.library(),
                    asset_id,
                    &target,
                    Some(&origins),
                    operation,
                    source,
                )
                .map_err(db_error)?;
            }
            save_item(tx, item).map_err(db_error)
        },
    )
}
