//! 元数据改动的登记和恢复。
//!
//! 一项只存修订号：第一次修订之前、最后一次修订之后各是什么样，都从 `revisions` 里读。恢复时只碰这件事改过
//! 的字段，而且现在的值得还是当时留下的那个；恢复本身是一条新修订，不动以前的。标签例外：只收回当时增减的那几个，
//! 后来另外加的、去掉的都留着，不挡着撤销。

use super::*;

const TAGS: &str = "tagGroups";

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
            // 后来并过、改过名的标签按新名字算，旧名字不会跟着回来。撤合并自己时指向已经先撤了。
            let renames = tags::pointers(tx, site.library()).map_err(db_error)?;
            for change in changes.fields {
                let (mut expected, mut wanted) = match direction {
                    Direction::Forward => (change.before, change.after),
                    Direction::Back => (change.after, change.before),
                };
                if change.key == TAGS {
                    for tags in [&mut expected, &mut wanted].into_iter().flatten() {
                        if let Some(next) = renames.value(tags) {
                            *tags = next;
                        }
                    }
                }
                let current = fields.get(&change.key);
                if current == wanted.as_ref() {
                    continue;
                }
                if current != expected.as_ref() {
                    if change.key != TAGS {
                        return Err("后来又改过，没有动它".to_string());
                    }
                    let list = metadata_tags_from_tag_groups;
                    let current = list(current);
                    let tags =
                        stepped_tags(&current, &list(expected.as_ref()), &list(wanted.as_ref()));
                    if tags != current {
                        touched = true;
                        fields.insert(change.key, serde_json::json!(tags));
                    }
                    continue;
                }
                touched = true;
                match recorded.get(&change.key) {
                    Some(by) => origins.insert(change.key.clone(), by.clone()),
                    None => origins.remove(&change.key),
                };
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

/// 后来又改过的标签照当时从 `from` 到 `to` 的增减走一步：当时多出来的加上，少掉的拿掉，别的不动。
///
/// 加上的站在 `to` 里排在它前面、现在也有的那个后面；只换了大小写的换写法。
fn stepped_tags(current: &[String], from: &[String], to: &[String]) -> Vec<String> {
    let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
    let find = |tags: &[String], tag: &str| tags.iter().position(|known| same(known, tag));
    let mut tags = current.to_vec();
    tags.retain(|tag| find(from, tag).is_none() || find(to, tag).is_some());
    for (index, tag) in to.iter().enumerate() {
        match (find(from, tag), find(&tags, tag)) {
            (Some(old), Some(at)) if tags[at] == from[old] => tags[at] = tag.clone(),
            (None, None) => {
                let before = to[..index].iter().rev();
                let after = before.filter_map(|known| find(&tags, known)).next();
                tags.insert(after.map_or(0, |at| at + 1), tag.clone());
            }
            _ => {}
        }
    }
    tags
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_tags_of_the_change_are_taken_back() {
        let list = |tags: &str| {
            tags.split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        for (current, from, to, expected) in [
            // 合并以后又加了一个：旧名字回到原来的位置，后加的留着。
            ("甲 人物 乙 新", "甲 人物 乙", "甲 角色 乙", "甲 角色 乙 新"),
            // 两个都有的合成一个，退回时两个都在。
            ("人物 新", "人物", "角色 人物", "角色 人物 新"),
            // 后来去掉的别的标签不回来。
            ("人物", "甲 人物", "甲 角色", "角色"),
            // 加标签退回：拿掉当时加的，留着后来加的。
            ("甲 新", "甲", "", "新"),
            // 当时加的已经自己去掉了。
            ("新", "甲", "", "新"),
            ("Hero 新", "Hero", "hero", "hero 新"),
            // 写法后来又改过的不动。
            ("HERO", "Hero", "hero", "HERO"),
        ] {
            let got = stepped_tags(&list(current), &list(from), &list(to));
            assert_eq!(got, list(expected), "{current}: {from} -> {to}");
        }
    }
}
