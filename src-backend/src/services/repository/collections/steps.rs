//! 整批次序的撤销和重做：要写的多时分成几批，写到一半能让出写锁（[`Operation::change_in_slices`] 是头一次写时的）。
//!
//! 写到一半别人会往合集里放东西。这时库里一半是写以前的次序、一半是写以后的，只看库里最大的一个，新来的会落在中间，
//! 所以连登记着的两头一起看（[`last_rank`]），写完还是撤回去，它都在最后。文件夹里新来的没有次序，本来就在最后。

use super::arrange::{slice_size, sliced_over};
use super::*;
use crate::services::repository::operation::Row;

/// 改成这样的一件：编号和以后的次序。
type Rewrite = (String, Option<String>);

/// 把 `current` 改成 `wanted` 分几批写。不多的、分开写会被人看到乱着的交回空的，要一次写完。
///
/// 一批一批露出来也不乱：这里没照手动的看，看的就不是它；照手动的看时，只能是给没排过的接在后面，或者从最后往前去掉。
/// 有次序又换成别的次序的几件放在同一批里，多到一批放不下时不分。
pub(in super::super) fn order_steps(
    site: &Site<'_>,
    connection: &Connection,
    id: &str,
    current: &Row,
    wanted: &Row,
) -> Result<Option<Vec<Vec<Rewrite>>>, String> {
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
    if moved.len() > slice_size() {
        return Ok(None);
    }
    gone.sort_by_cached_key(|id| std::cmp::Reverse(rank_of(current, id)));
    added.sort_by_cached_key(|id| rank_of(wanted, id));
    let written = |id: &String| (id.clone(), rank_of(wanted, id).map(str::to_string));
    let mut steps = vec![moved.into_iter().map(written).collect::<Vec<_>>()];
    steps.retain(|step| !step.is_empty());
    let rest = gone.into_iter().chain(added).map(written);
    let rest = rest.collect::<Vec<_>>();
    steps.extend(rest.chunks(slice_size()).map(<[Rewrite]>::to_vec));
    Ok(Some(steps))
}

fn rank_of<'r>(row: &'r Row, id: &str) -> Option<&'r str> {
    row.get(id)?.as_str()
}

/// 写一批。
pub(in super::super) fn write_order_step(
    site: &Site<'_>,
    tx: &Transaction<'_>,
    id: &str,
    step: &[Rewrite],
) -> Result<(), String> {
    let container = Container::parse(id)?;
    for (asset_id, rank) in step {
        set_rank(site.library(), tx, &container, asset_id, rank.as_deref())?;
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
