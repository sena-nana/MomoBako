//! 整批次序的撤销和重做：要写的多时分成几批，写到一半能让出写锁（[`Operation::change_in_slices`] 是头一次写时的）。
//!
//! 写到一半别人会往合集里放东西。这时库里一半是写以前的次序、一半是写以后的，只看库里最大的一个，新来的会落在中间，
//! 所以连登记着的两头一起看（[`last_rank`]），写完还是撤回去，它都在最后。文件夹里新来的没有次序，本来就在最后。

use super::arrange::{slice_size, sliced_over};
use super::*;
use crate::services::repository::operation::Row;
use serde_json::{json, Value};

/// 改成这样的一件：编号、原来的次序、以后的次序。
#[derive(Debug, Clone)]
pub(in super::super) struct Rerank {
    asset_id: String,
    from: Option<String>,
    to: Option<String>,
}

/// 把 `current` 改成 `wanted` 分几批写。不多的交回空的，一次写完。
///
/// 一批一批露出来也不乱：这里没照手动的看，看的就不是它；正照手动的看时，先从最后往前去掉不再有次序的，再把换次序的
/// 不管多少放在同一批里一起换，最后从前往后给没排过的接上。
pub(in super::super) fn order_steps(
    site: &Site<'_>,
    connection: &Connection,
    id: &str,
    current: &Row,
    wanted: &Row,
) -> Result<Option<Vec<Vec<Rerank>>>, String> {
    let gone = current.keys().filter(|id| !wanted.contains_key(*id));
    let changed = wanted
        .keys()
        .filter(|id| current.get(*id) != wanted.get(*id));
    let mut gone = gone.collect::<Vec<_>>();
    if gone.len() + changed.clone().count() <= sliced_over() {
        return Ok(None);
    }
    let manual = Container::parse(id)?.is_manual(connection, site.library())?;
    let (moved, mut added) =
        changed.partition::<Vec<_>, _>(|id| manual && current.contains_key(*id));
    gone.sort_by_cached_key(|id| std::cmp::Reverse(rank_of(current, id)));
    added.sort_by_cached_key(|id| rank_of(wanted, id));
    let written = |id: &String| Rerank {
        asset_id: id.clone(),
        from: rank_of(current, id).map(str::to_string),
        to: rank_of(wanted, id).map(str::to_string),
    };
    let batch = |ids: &[&String]| ids.iter().copied().map(written).collect::<Vec<_>>();
    let mut steps = gone.chunks(slice_size()).map(batch).collect::<Vec<_>>();
    if !moved.is_empty() {
        steps.push(batch(&moved));
    }
    steps.extend(added.chunks(slice_size()).map(batch));
    Ok(Some(steps))
}

fn rank_of<'r>(row: &'r Row, id: &str) -> Option<&'r str> {
    row.get(id)?.as_str()
}

/// 写一批。算好以后别人改过的那几件不动，见 [`replace_rank`]。
pub(in super::super) fn write_order_step(
    site: &Site<'_>,
    tx: &Transaction<'_>,
    id: &str,
    step: &[Rerank],
) -> Result<(), String> {
    let container = Container::parse(id)?;
    for one in step {
        let (from, to) = (one.from.as_deref(), one.to.as_deref());
        replace_rank(site.library(), tx, &container, &one.asset_id, from, to)?;
    }
    Ok(())
}

/// 合集里最后一件的次序，新来的接在它后面。整批次序正写到一半时，写以前和写以后的也算。
pub(super) fn last_rank(
    library: &LibraryKey,
    connection: &Connection,
    container: &Container<'_>,
) -> Result<Option<String>, String> {
    let now = connection
        .query_row(
            "SELECT MAX(rank) FROM placements
             WHERE repo_id = ?1 AND container_kind = ?2 AND container_id = ?3",
            params![library, container.kind.as_str(), container.id],
            |row| row.get::<_, Option<String>>(0),
        )
        .map_err(db_error)?;
    Ok(now.max(rank_in_motion(library, connection, container)?))
}

/// 拿走的一件写着它那时正在哪件排次序里、排完该是什么次序：`[操作编号, 次序]`，见 [`touch_leaving`]。
const ORDERING: &str = "ordering";

/// 要从合集里拿走几件。平常就记它们现在的样子；整批次序正写到一半时，现在的次序是半路上的，两头都可能对不上，
/// 所以记写以前的次序，并记着是哪件排次序、排完是什么。撤回来时照那件最后做成了没有挑一头（[`settled_placement`]）。
/// 两头都不是的是途中刚放回来的，次序是它自己的，照平常记。
pub(in super::super) fn touch_leaving(
    tx: &Transaction<'_>,
    touched: &mut Touched<'_>,
    container: &Container<'_>,
    asset_ids: &[impl AsRef<str>],
) -> Result<(), String> {
    let site = touched.site();
    // 登记着的两头可能有十万件，只读一次。
    let order = order_in_motion(site.library(), tx, container)?;
    for asset_id in asset_ids.iter().map(AsRef::as_ref) {
        let id = container.placement(asset_id);
        if let Some((operation_id, before, after)) = &order {
            let moving = |row: &Row| {
                let known = before.contains_key(asset_id) || after.contains_key(asset_id);
                let rank = rank_of(row, "rank");
                known
                    && [before, after]
                        .iter()
                        .any(|side| rank == rank_of(side, asset_id))
            };
            if let Some(mut row) = (PLACEMENT.read)(site, tx, &id)?.filter(moving) {
                let settled = json!([operation_id, rank_of(after, asset_id)]);
                row.insert("rank".to_string(), json!(rank_of(before, asset_id)));
                row.insert(ORDERING.to_string(), settled);
                touched.touch_as(&PLACEMENT, &id, row);
                continue;
            }
        }
        touched.touch(tx, &PLACEMENT, &id)?;
    }
    Ok(())
}

/// 正在哪件整批次序里，和它登记着的两头。
fn order_in_motion(
    library: &LibraryKey,
    connection: &Connection,
    container: &Container<'_>,
) -> Result<Option<(String, Row, Row)>, String> {
    let target = format!("{}/{}", PLACEMENT_ORDER.name, container.path());
    connection
        .prepare_cached(
            "SELECT operation_id, item.before_json, item.after_json
             FROM operations JOIN operation_items item USING (operation_id)
             WHERE operations.repo_id = ?1 AND operations.state IN ('running', 'undoing')
               AND item.target = ?2",
        )
        .and_then(|mut statement| {
            statement
                .query_row(params![library, target], |row| {
                    let side = |at| registered(row.get(at)?);
                    Ok((row.get(0)?, side(1)?, side(2)?))
                })
                .optional()
        })
        .map_err(db_error)
}

/// 登记着的一头：素材编号 → 次序。
fn registered(place: Option<String>) -> Result<Row, rusqlite::Error> {
    let place = place.map(|text| serde_json::from_str::<Value>(&text));
    let place = place.transpose().map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error))
    })?;
    let value = place.and_then(|place| place.pointer("/record/value").cloned());
    Ok(value
        .and_then(|value| value.as_object().cloned())
        .map(|row| row.into_iter().collect())
        .unwrap_or_default())
}

/// 记着的一件现在该是什么样：拿走时正排着次序的，那件排次序现在算数就照排完的，撤了、取消了就照原来的。
pub(in super::super) fn settled_placement(
    connection: &Connection,
    row: &Option<Row>,
) -> Result<Option<Row>, String> {
    let mut row = row.clone();
    let Some(known) = row.as_mut() else {
        return Ok(None);
    };
    let Some(ordering) = known.remove(ORDERING) else {
        return Ok(row);
    };
    let stands = exists(
        connection,
        "SELECT 1 FROM operations WHERE operation_id = ?1 AND state = 'done'",
        &[&ordering[0].as_str()],
    )?;
    if stands {
        known.insert("rank".to_string(), ordering[1].clone());
    }
    Ok(row)
}

/// `operation_id` 那次整批排次序的途中从这里拿出去过的全部素材。它们后来又放回来的，次序是新得的，那次排次序
/// 撤销、重做时不碰。
///
/// `target` 没有索引，整张表扫一遍，所以一次交回全部，不要一件一件地问。排次序的那件途中让过写锁的会重新排成
/// 最近的一件，拿出去的可能排在它前面也可能在后面，不能照先后少扫一些。
pub(in super::super) fn taken_out_during(
    connection: &Connection,
    operation_id: &str,
    container: &str,
) -> Result<HashSet<String>, String> {
    let within = format!("{}/{container}/", PLACEMENT.name);
    connection
        .prepare_cached(&format!(
            "SELECT substr(target, length(?1) + 1) FROM operation_items
             WHERE what = 'record' AND substr(target, 1, length(?1)) = ?1
               AND json_extract(before_json, '$.record.value.{ORDERING}[0]') = ?2"
        ))
        .and_then(|mut statement| {
            statement
                .query_map([within.as_str(), operation_id], |row| row.get(0))?
                .collect()
        })
        .map_err(db_error)
}

/// 整批次序正写到一半、正要写时，登记着的两头里最后的那个；没有在写时是空的。
pub(in super::super) fn rank_in_motion(
    library: &LibraryKey,
    connection: &Connection,
    container: &Container<'_>,
) -> Result<Option<String>, String> {
    connection
        .prepare_cached(
            "SELECT MAX(one.value)
             FROM operations JOIN operation_items item USING (operation_id),
               json_each(json_array(item.before_json, item.after_json)) side,
               json_each(side.value, '$.record.value') one
             WHERE operations.repo_id = ?1 AND operations.state IN ('running', 'undoing')
               AND item.target = ?2",
        )
        .and_then(|mut statement| {
            let target = format!("{}/{}", PLACEMENT_ORDER.name, container.path());
            statement.query_row(params![library, target], |row| row.get(0))
        })
        .map_err(db_error)
}
