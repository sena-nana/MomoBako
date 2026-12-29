//! 在已经排好的手动次序里挪几件，不列出整个地方：只查落点和它前一件，挪一件写一行。
//!
//! 走不了的（落点没排过、要排到没排过的后面、两件次序撞了、缝里插不下了）交回去整批来。

use super::arrange::Move;
use super::list::OrderPlace;
use super::*;

/// 每次往前看这么多件，找落点前面看得见的那几件。
const LOOK_BACK: i64 = 64;

/// 比所有次序都大。
const TOP: &str = "~";

/// 次序里的一件。
struct Placed {
    asset_id: String,
    rank: String,
    shown: bool,
}

/// 挪好了返回真；返回假时什么也没写，要整批来。
///
/// 没排过的总是显示在最后，落点在排过的那些中间时不碍事；要排到最后时才看有没有，因为要先给它们补上。
pub(super) fn nudge(
    tx: &Transaction<'_>,
    touched: &mut Touched<'_>,
    place: &OrderPlace<'_>,
    moved: &Move<'_>,
) -> Result<bool, String> {
    let library = touched.site().library();
    let mut taken = HashSet::new();
    let mut ids = Vec::new();
    for id in moved.ids {
        if is_here(library, tx, place, id)? && taken.insert(id.as_str()) {
            ids.push(id.as_str());
        }
    }
    if ids.is_empty() {
        return Err(NOT_HERE.to_string());
    }
    let mut before = None;
    if let Some(id) = moved.before {
        let Some(mut at) = placed(library, tx, place, id)?.filter(|one| one.shown) else {
            return Ok(false);
        };
        // 落点本身也在挪的里面时，往后找第一个不挪的。
        before = loop {
            if !taken.contains(at.asset_id.as_str()) {
                break Some(at);
            }
            match next(library, tx, place, &at.rank)? {
                Next::One(one) => at = one,
                Next::Shared => return Ok(false),
                Next::Last => break None,
            }
        };
    }
    let high = before.as_ref().map(|one| one.rank.as_str());
    let blocked = match high {
        Some(high) => sharing(library, tx, place, high)? > 1,
        None => has_unplaced(library, tx, place)?,
    };
    if blocked {
        return Ok(false);
    }
    let previous = previous(library, tx, place, high, ids.len() as i64 + LOOK_BACK)?;
    // 已经挨着排在那里的，不算挪。
    let shown = previous.iter().filter(|one| one.shown);
    if shown
        .map(|one| one.asset_id.as_str())
        .take(ids.len())
        .eq(ids.iter().rev().copied())
    {
        return Ok(true);
    }
    // 看不见的也算进来，免得和它们撞上。
    let mut low = previous.iter();
    let Some(low) = low
        .find(|one| !taken.contains(one.asset_id.as_str()))
        .map(|one| Some(one.rank.as_str()))
        .or_else(|| (previous.len() < ids.len() + LOOK_BACK as usize).then_some(None))
    else {
        return Ok(false);
    };
    let Some(ranks) = rank::between(low, high, ids.len()) else {
        return Ok(false);
    };
    for (id, rank) in ids.into_iter().zip(ranks) {
        touched.touch(tx, &PLACEMENT, &place.container.placement(id))?;
        set_rank(library, tx, &place.container, id, Some(&rank))?;
    }
    Ok(true)
}

/// 这一件在不在这里，在回收站里的不算。
fn is_here(
    library: &LibraryKey,
    connection: &Connection,
    place: &OrderPlace<'_>,
    asset_id: &str,
) -> Result<bool, String> {
    if place.folder.is_none() {
        return exists(
            connection,
            "SELECT 1 FROM placements p JOIN assets a ON a.asset_id = p.asset_id
             WHERE p.repo_id = ?1 AND p.container_kind = 'collection' AND p.container_id = ?2
               AND p.asset_id = ?3 AND a.status != 'deleted'",
            &[&library, &place.container.id, &asset_id],
        );
    }
    let path = connection
        .prepare_cached(
            "SELECT path FROM assets
             WHERE repo_id = ?1 AND asset_id = ?2 AND status != 'deleted'",
        )
        .and_then(|mut one| {
            one.query_row(params![library, asset_id], |row| row.get::<_, String>(0))
                .optional()
        })
        .map_err(db_error)?;
    Ok(path.is_some_and(|path| place.holds(&path)))
}

/// 看得见的里面有没有还没排过的。
fn has_unplaced(
    library: &LibraryKey,
    connection: &Connection,
    place: &OrderPlace<'_>,
) -> Result<bool, String> {
    let id = &place.container.id;
    let Some(folder) = &place.folder else {
        return exists(
            connection,
            "SELECT 1 FROM placements p JOIN assets a ON a.asset_id = p.asset_id
             WHERE p.repo_id = ?1 AND p.container_kind = 'collection' AND p.container_id = ?2
               AND p.rank IS NULL AND a.status != 'deleted'",
            &[&library, id],
        );
    };
    let (from, to) = match folder.directory() {
        "" => (String::new(), "\u{10ffff}".to_string()),
        directory => folders::below(directory),
    };
    if exists(
        connection,
        "SELECT 1 FROM assets a
         WHERE a.repo_id = ?1 AND a.path >= ?3 AND a.path < ?4
           AND instr(substr(a.path, length(?3) + 1), '/') = 0 AND a.status != 'deleted'
           AND NOT EXISTS (
             SELECT 1 FROM placements p
             WHERE p.repo_id = ?1 AND p.container_kind = 'folder' AND p.container_id = ?2
               AND p.asset_id = a.asset_id AND p.rank IS NOT NULL)",
        &[&library, id, &from, &to],
    )? {
        return Ok(true);
    }
    for lead in folder.leads() {
        let placed = exists(
            connection,
            "SELECT 1 FROM placements p JOIN assets a ON a.asset_id = p.asset_id
             WHERE p.repo_id = ?1 AND p.container_kind = 'folder' AND p.container_id = ?2
               AND p.rank IS NOT NULL AND a.repo_id = ?1 AND a.path = ?3",
            &[&library, id, &lead],
        )?;
        if !placed {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 一件在这里排在哪。没排过的没有。
fn placed(
    library: &LibraryKey,
    connection: &Connection,
    place: &OrderPlace<'_>,
    asset_id: &str,
) -> Result<Option<Placed>, String> {
    let found = select(
        connection,
        place,
        "AND p.asset_id = ?3",
        params![
            library,
            place.container.id,
            asset_id,
            place.container.kind.as_str()
        ],
    )?;
    Ok(found.into_iter().next())
}

/// 后面的一件。
enum Next {
    One(Placed),
    /// 有几件的次序一样，分不出先后。
    Shared,
    Last,
}

fn next(
    library: &LibraryKey,
    connection: &Connection,
    place: &OrderPlace<'_>,
    rank: &str,
) -> Result<Next, String> {
    let kind = place.container.kind.as_str();
    let mut from = rank.to_string();
    if sharing(library, connection, place, rank)? > 1 {
        return Ok(Next::Shared);
    }
    // 看不见的跳过去。
    loop {
        let found = select(
            connection,
            place,
            "AND p.rank > ?3 ORDER BY p.rank LIMIT 1",
            params![library, place.container.id, from, kind],
        )?;
        match found.into_iter().next() {
            None => return Ok(Next::Last),
            Some(one) if one.shown => return Ok(Next::One(one)),
            Some(one) => from = one.rank,
        }
    }
}

/// 有几件的次序就是 `rank`。
fn sharing(
    library: &LibraryKey,
    connection: &Connection,
    place: &OrderPlace<'_>,
    rank: &str,
) -> Result<usize, String> {
    let kind = place.container.kind.as_str();
    let found = select(
        connection,
        place,
        "AND p.rank = ?3 LIMIT 2",
        params![library, place.container.id, rank, kind],
    )?;
    Ok(found.len())
}

/// `high` 前面的几件（没有 `high` 就从最后一件起），由近到远。
fn previous(
    library: &LibraryKey,
    connection: &Connection,
    place: &OrderPlace<'_>,
    high: Option<&str>,
    count: i64,
) -> Result<Vec<Placed>, String> {
    let kind = place.container.kind.as_str();
    select(
        connection,
        place,
        "AND p.rank < ?3 ORDER BY p.rank DESC LIMIT ?5",
        // 没有上限时给一个比什么都大的，写成「或者没有上限」就用不上索引了。
        params![
            library,
            place.container.id,
            high.unwrap_or(TOP),
            kind,
            count
        ],
    )
}

fn select(
    connection: &Connection,
    place: &OrderPlace<'_>,
    condition: &str,
    values: &[&dyn rusqlite::ToSql],
) -> Result<Vec<Placed>, String> {
    connection
        .prepare_cached(&format!(
            "SELECT p.asset_id, p.rank, a.path, a.status != 'deleted'
             FROM placements p JOIN assets a ON a.asset_id = p.asset_id
             WHERE p.repo_id = ?1 AND p.container_id = ?2 AND p.container_kind = ?4
               AND p.rank IS NOT NULL {condition}"
        ))
        .and_then(|mut statement| {
            statement
                .query_map(values, |row| {
                    let path = row.get::<_, String>(2)?;
                    Ok(Placed {
                        asset_id: row.get(0)?,
                        rank: row.get(1)?,
                        shown: row.get::<_, bool>(3)? && place.holds(&path),
                    })
                })?
                .collect()
        })
        .map_err(db_error)
}
