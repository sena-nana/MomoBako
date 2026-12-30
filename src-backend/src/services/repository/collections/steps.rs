//! 整批次序的撤销和重做：要写的多时分成几批，写到一半能让出写锁（[`Operation::change_in_slices`] 是头一次写时的）。
//!
//! 写到一半别人会往合集里放东西。这时库里一半是写以前的次序、一半是写以后的，只看库里最大的一个，新来的会落在中间，
//! 所以连登记着的两头一起看（[`last_rank`]），写完还是撤回去，它都在最后。文件夹里新来的没有次序，本来就在最后。

use super::arrange::{slice_size, sliced_over};
use super::*;
use crate::services::repository::operation::Row;

/// 改成这样的一件：编号、原来的次序、以后的次序。
#[derive(Debug, Clone)]
pub(in super::super) struct Rerank {
    asset_id: String,
    from: Option<String>,
    to: Option<String>,
}

/// 把 `current` 改成 `wanted` 分几批写。不多的交回空的，一次写完；`resumed` 是接着写断在半路的，再少也分。
///
/// 一批一批露出来也不乱：这里没照手动的看，看的就不是它；正照手动的看时，先从最后往前去掉不再有次序的，再把换次序的
/// 不管多少放在同一批里一起换，最后从前往后给没排过的接上。
pub(in super::super) fn order_steps(
    site: &Site<'_>,
    connection: &Connection,
    id: &str,
    current: &Row,
    wanted: &Row,
    resumed: bool,
) -> Result<Option<Vec<Vec<Rerank>>>, String> {
    let gone = current.keys().filter(|id| !wanted.contains_key(*id));
    let changed = wanted
        .keys()
        .filter(|id| current.get(*id) != wanted.get(*id));
    let mut gone = gone.collect::<Vec<_>>();
    if !resumed && gone.len() + changed.clone().count() <= sliced_over() {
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

/// 要从这里拿出 `asset_ids`：整批次序正写到一半时，已经换成新次序的先换回写以前的。
///
/// 拿出去那件事记着它当时的次序，撤销时照着放回来。写着的这一件比它后做完、先被撤掉，正在撤的以后也是写以前的样子，
/// 所以放回来时别的都是写以前的次序，它也得是。没有在写的、途中得了新次序的不动。
pub(in super::super) fn take_back_ranks(
    library: &LibraryKey,
    tx: &Transaction<'_>,
    container: &Container<'_>,
    asset_ids: &[String],
) -> Result<(), String> {
    let target = format!("{}/{}", PLACEMENT_ORDER.name, container.path());
    let wanted = serde_json::json!(asset_ids).to_string();
    let written = tx
        .prepare_cached(
            "SELECT one.key, MAX(CASE side.key WHEN 0 THEN one.value END),
               MAX(CASE side.key WHEN 1 THEN one.value END)
             FROM operations JOIN operation_items item USING (operation_id),
               json_each(json_array(item.before_json, item.after_json)) side,
               json_each(side.value, '$.record.value') one
             WHERE operations.repo_id = ?1 AND operations.state IN ('running', 'undoing')
               AND item.target = ?2 AND one.key IN (SELECT value FROM json_each(?3))
             GROUP BY one.key",
        )
        .and_then(|mut statement| {
            let rows = statement.query_map(params![library, target, wanted], |row| {
                let rank = |index| row.get::<_, Option<String>>(index);
                Ok((row.get::<_, String>(0)?, rank(1)?, rank(2)?))
            });
            rows?.collect::<Result<Vec<_>, _>>()
        })
        .map_err(db_error)?;
    for (asset_id, before, after) in written {
        let (from, to) = (after.as_deref(), before.as_deref());
        replace_rank(library, tx, container, &asset_id, from, to)?;
    }
    Ok(())
}
