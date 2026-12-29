//! 撤销和重做改名时，标签组跟着用户后来放的走。
//!
//! 改名在组里是一对记录：旧名字拿出来，新名字站到它的位置。用户后来把新名字换了组、拿出了组，照记录原样退就会
//! 把旧名字放回他已经改掉的地方，新的组里还留着一个没人用的名字。所以：
//!
//! - 新名字已经不在当时那一组，旧名字就不放回那一组（[`partner_left`]）；
//! - 它现在在哪几组，旧名字就站到它旁边，它自己没有素材在用了就让开（[`places`]）；哪组都不在，旧名字也不进组。
//!
//! 重做反过来，新名字接旧名字现在的位置。并到本来就有的标签里的，那个标签自己进出组不带着旧名字走。

use super::records::{member_id, member_row, write_member};
use super::step::{Own, TagStep};
use super::*;

/// 一个标签在哪一组、排第几。
type Spot = (String, i64);

/// 这件事动过的组里的标签：组的编号和小写的名字。
fn recorded(tx: &Transaction<'_>, operation_id: &str) -> Result<Vec<(String, String)>, String> {
    let start = format!("{}/", TAG_GROUP_MEMBER.name);
    let targets = tx
        .prepare_cached(
            "SELECT target FROM operation_items
             WHERE operation_id = ?1 AND what = 'record' AND instr(target, ?2) = 1
             ORDER BY position",
        )
        .and_then(|mut statement| {
            let rows = statement.query_map(params![operation_id, start], |row| row.get(0))?;
            rows.collect::<Result<Vec<String>, _>>()
        })
        .map_err(db_error)?;
    let member = |target: String| {
        let (group_id, key) = target.strip_prefix(&start)?.split_once('/')?;
        Some((group_id.to_string(), key.to_string()))
    };
    Ok(targets.into_iter().filter_map(member).collect())
}

fn spots(tx: &Transaction<'_>, library: &LibraryKey, key: &str) -> Result<Vec<Spot>, String> {
    tx.prepare_cached(
        "SELECT m.tag_group_id, m.sort_order FROM tag_group_members m
         JOIN tag_groups g ON g.repo_id = m.repo_id AND g.tag_group_id = m.tag_group_id
         WHERE m.repo_id = ?1 AND m.normalized_tag = ?2 ORDER BY g.sort_order, g.tag_group_id",
    )
    .and_then(|mut statement| {
        let rows =
            statement.query_map(params![library, key], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect()
    })
    .map_err(db_error)
}

/// 要把 `key` 放回 `group_id` 时，当时和它换位置的那几个是不是都已经不在这一组了。
pub(super) fn partner_left(
    tx: &Transaction<'_>,
    library: &LibraryKey,
    operation_id: &str,
    step: &TagStep,
    (group_id, key): (&str, &str),
) -> Result<bool, String> {
    let Some(Own {
        olds,
        new: Some(new),
        ..
    }) = &step.own
    else {
        return Ok(false);
    };
    let partner = |known: &str| match olds.contains(key) {
        true => known == new,
        false => olds.contains(known),
    };
    let mut swapped = recorded(tx, operation_id)?;
    swapped.retain(|(group, known)| group == group_id && partner(known));
    for (_, known) in &swapped {
        if spots(tx, library, known)?
            .iter()
            .any(|(group, _)| group == group_id)
        {
            return Ok(false);
        }
    }
    Ok(!swapped.is_empty())
}

/// 旧名字 `old` 的指向正在退回（`back`）或重做：用户后来放进的组照现在的走。返回动没动。
///
/// 这里只管别的组，当时动过的那一组由它自己的记录退。撤的时候指向最先退、素材最后退，所以「还有没有素材在用」
/// 要扣掉这件事等着退的；重做时素材已经改完了。
pub(super) fn places(
    tx: &Transaction<'_>,
    library: &LibraryKey,
    operation_id: &str,
    step: &TagStep,
    (old, back): (&str, bool),
) -> Result<bool, String> {
    let Some(own) = &step.own else {
        return Ok(false);
    };
    let Some(new) = own.new.as_ref().filter(|new| !own.olds.contains(*new)) else {
        return Ok(false);
    };
    if !own.olds.contains(old) {
        return Ok(false);
    }
    let recorded = recorded(tx, operation_id)?;
    let groups = |key: &str| {
        let own = recorded.iter().filter(|(_, known)| known == key);
        own.map(|(group, _)| group.as_str()).collect::<HashSet<_>>()
    };
    let elsewhere = |key: &str| -> Result<Vec<Spot>, String> {
        let mut spots = spots(tx, library, key)?;
        spots.retain(|(group, _)| !groups(key).contains(group.as_str()));
        Ok(spots)
    };
    let leave = |group_id: &str, key: &str| -> Result<bool, String> {
        let waiting = if back { operation_id } else { "" };
        let unused = !in_use(tx, library, waiting, key)?;
        if unused {
            write_member(library, tx, &member_id(group_id, key), None)?;
        }
        Ok(unused)
    };
    let mut moved = false;
    if !back {
        for (group_id, order) in elsewhere(old)? {
            // 新名字已经在哪个组里了，旧名字只管让开。
            if spots(tx, library, new)?.is_empty() {
                moved |= join(tx, library, &group_id, own.named(new), order)?;
            }
            moved |= leave(&group_id, old)?;
        }
        return Ok(moved);
    }
    let taken = groups(new);
    // 和它换过位置的跟着走。谁都没有组的，新名字是这次改出来的才跟着走。
    let follows = |old: &String| match groups(old) {
        left if left.is_empty() => taken.is_empty() && !own.merged,
        left => !left.is_disjoint(&taken),
    };
    let mut following = own
        .olds
        .iter()
        .filter(|old| follows(old))
        .collect::<Vec<_>>();
    following.sort_unstable();
    for (group_id, order) in elsewhere(new)? {
        for old in &following {
            moved |= join(tx, library, &group_id, own.named(old), order)?;
        }
        if !own.merged {
            moved |= leave(&group_id, new)?;
        }
    }
    Ok(moved)
}

/// 只改大小写的那一件：标签已经不在当时那一组，它现在在的组里照样换写法。返回动没动。
pub(super) fn respell(
    tx: &Transaction<'_>,
    library: &LibraryKey,
    key: &str,
    tag: &str,
) -> Result<bool, String> {
    let spots = spots(tx, library, key)?;
    for (group_id, order) in &spots {
        let row = member_row(tag, *order);
        write_member(library, tx, &member_id(group_id, key), Some(&row))?;
    }
    Ok(!spots.is_empty())
}

/// 放进一组，已经在里面的不动。返回放没放。
fn join(
    tx: &Transaction<'_>,
    library: &LibraryKey,
    group_id: &str,
    (key, name): (&str, &str),
    order: i64,
) -> Result<bool, String> {
    let known = spots(tx, library, key)?;
    if known.iter().any(|(group, _)| group == group_id) {
        return Ok(false);
    }
    let row = member_row(name, order);
    write_member(library, tx, &member_id(group_id, key), Some(&row))?;
    Ok(true)
}

/// 还有没有素材在用它，回收站里的不算。`waiting` 这件事里等着退的那些素材也不算。
fn in_use(
    tx: &Transaction<'_>,
    library: &LibraryKey,
    waiting: &str,
    key: &str,
) -> Result<bool, String> {
    tx.prepare_cached(
        "SELECT EXISTS (
           SELECT 1 FROM tags t JOIN assets a ON a.asset_id = t.asset_id
           WHERE a.repo_id = ?1 AND t.normalized_tag = ?2 AND a.status != 'deleted'
             AND NOT EXISTS (
               SELECT 1 FROM operation_items i
               WHERE i.operation_id = ?3 AND i.what = 'metadata' AND i.target = a.asset_id
                 AND i.state IN ('done', 'undoing')))",
    )
    .and_then(|mut statement| statement.query_row(params![library, key, waiting], |row| row.get(0)))
    .map_err(db_error)
}
