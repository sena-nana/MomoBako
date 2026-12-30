//! 排次序以前先算好每一件的新次序，算的时候不动库，也不用占写锁。
//!
//! 算法：列出这里全部的来排。屏幕上本来就是手动次序时，排过的一个不动，没排过的接在最后，挪的那几件插进两个
//! 之间；屏幕上是别的次序时，以前手动排过什么都不算，整批照屏幕上的重新排。看不见的（在回收站里的、藏在整件
//! 文件夹里的）留着自己的位置，重新排时接在最后。
//!
//! 先记下资源库内容的版本再读，写以前再看一次：版本没变，算的时候别人就没有动过。

use super::arrange::{Move, Wanted};
use super::spot::Spot;
use super::*;

/// 算好的一份。
pub(super) struct Plan {
    old: Ranks,
    new: Ranks,
    manual: bool,
    /// 开始算时内容的版本，说不准时没有。
    revision: Option<String>,
}

/// 要写的一件：编号，原来和以后的次序。
pub(super) struct Rewrite<'p> {
    pub(super) asset_id: &'p str,
    pub(super) old: Option<&'p str>,
    pub(super) new: Option<&'p str>,
}

fn content(connection: &Connection, kinds: &Arc<AssetKinds>) -> Result<Option<String>, String> {
    let found = search_index::revisions(connection, kinds).map_err(db_error)?;
    Ok(found.content)
}

impl Plan {
    pub(super) fn make(
        connection: &Connection,
        repo: &RepositoryRecord,
        kinds: &Arc<AssetKinds>,
        place: &Spot,
        wanted: &Wanted,
        checkpoint: &dyn Fn() -> Result<(), String>,
    ) -> Result<Self, String> {
        let revision = content(connection, kinds)?;
        let library = &repo.library;
        let manual = place.is_manual(connection, library)?;
        let whole = WholeFolders::load(connection, library, kinds).map_err(db_error)?;
        let order_place = place.order_place(&whole);
        let sort = wanted.sort(manual);
        let shown = place.listed(connection, repo, kinds, &order_place, sort, wanted.seed)?;
        checkpoint()?;
        let old = load_ranks(library, connection, &place.container())?;
        let mut new = settled(&old, &shown, wanted.keeps(manual));
        checkpoint()?;
        if let Some(moved) = wanted.moved() {
            place_before(&mut new, &shown, &moved)?;
        }
        if place.kind == ContainerKind::Folder {
            drop_left(library, connection, &mut new, &shown)?;
        }
        Ok(Self {
            old,
            new,
            manual,
            revision,
        })
    }

    /// 从开始算到现在没人动过这个资源库。
    pub(super) fn is_current(
        &self,
        connection: &Connection,
        kinds: &Arc<AssetKinds>,
    ) -> Result<bool, String> {
        Ok(self.revision.is_some() && self.revision == content(connection, kinds)?)
    }

    /// 变了的几件，照以后的先后；不再有次序的在最前面。
    pub(super) fn rewrites(&self) -> Vec<Rewrite<'_>> {
        let ids = self.old.keys().filter(|id| !self.new.contains_key(*id));
        let ids = ids.chain(self.new.keys());
        let rewrites = ids.map(|id| Rewrite {
            asset_id: id,
            old: self.old.get(id).map(String::as_str),
            new: self.new.get(id).map(String::as_str),
        });
        let mut rewrites = rewrites
            .filter(|one| one.old != one.new)
            .collect::<Vec<_>>();
        rewrites.sort_by_key(|one| (one.new, one.asset_id));
        rewrites
    }

    /// 分几批写，写到一半时别人看到的也不乱：这里还没照手动的看，看的就不是它；已经照手动的看时，只能是给没排过的
    /// 接在最后，挪的那几件之外排过的都不动。
    pub(super) fn can_be_sliced(&self, rewrites: &[Rewrite<'_>], moved: Option<&Move<'_>>) -> bool {
        let moved = moved.map(|moved| moved.ids.iter().map(String::as_str));
        let moved = moved.into_iter().flatten().collect::<HashSet<_>>();
        let mut rewrites = rewrites.iter();
        !self.manual || rewrites.all(|one| one.old.is_none() || moved.contains(one.asset_id))
    }
}

pub(super) type Ranks = HashMap<String, String>;

fn load_ranks(
    library: &LibraryKey,
    connection: &Connection,
    container: &Container<'_>,
) -> Result<Ranks, String> {
    connection
        .prepare_cached(
            "SELECT asset_id, rank FROM placements
             WHERE repo_id = ?1 AND container_kind = ?2 AND container_id = ?3 AND rank IS NOT NULL",
        )
        .and_then(|mut statement| {
            statement
                .query_map(
                    params![library, container.kind.as_str(), container.id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?
                .collect()
        })
        .map_err(db_error)
}

/// 看得见的都有次序。`keeps` 时排过的不动，没排过的照看到的先后接在最后；否则整批照看到的重排，看不见的接在最后。
fn settled(old: &Ranks, shown: &[String], keeps: bool) -> Ranks {
    if !keeps {
        return respaced(old, shown.to_vec()).into_iter().collect();
    }
    let missing = shown.iter().filter(|id| !old.contains_key(*id)).cloned();
    if old.values().collect::<HashSet<_>>().len() < old.len() {
        // 有两件次序一样，中间插不进去：先后不变，重新隔开。
        let order = in_order(old).cloned().chain(missing).collect();
        return respaced(old, order).into_iter().collect();
    }
    let missing = missing.collect::<Vec<_>>();
    let last = old.values().max().map(String::as_str);
    let added = rank::after(last, missing.len());
    let mut ranks = old.clone();
    ranks.extend(missing.into_iter().zip(added));
    ranks
}

/// 把要挪的几件挨着插到 `before` 前面。挪了和没挪一样时什么也不动。
fn place_before(ranks: &mut Ranks, shown: &[String], moved: &Move<'_>) -> Result<(), String> {
    let known = shown.iter().map(String::as_str).collect::<HashSet<_>>();
    let mut taken = HashSet::new();
    let ids = moved.ids.iter().map(String::as_str);
    let ids = ids.filter(|id| known.contains(id) && taken.insert(*id));
    let ids = ids.collect::<Vec<_>>();
    if ids.is_empty() {
        return Err(NOT_HERE.to_string());
    }
    let mut order = shown.iter().map(String::as_str).collect::<Vec<_>>();
    order.sort_by_key(|id| ranks.get(*id));
    // 落点本身也在挪的里面时，往后找第一个不挪的。
    let before = match moved.before {
        None => None,
        Some(before) => {
            let at = order.iter().position(|id| *id == before);
            let at = at.ok_or(SPOT_GONE)?;
            order[at..].iter().find(|id| !taken.contains(*id)).copied()
        }
    };
    let mut wanted = order.clone();
    wanted.retain(|id| !taken.contains(id));
    let at = before.and_then(|before| wanted.iter().position(|id| *id == before));
    let at = at.unwrap_or(wanted.len());
    wanted.splice(at..at, ids.iter().copied());
    if wanted == order {
        return Ok(());
    }
    // 看不见的也算进来，免得和它们撞上。
    let others = ranks.iter().filter(|(id, _)| !taken.contains(id.as_str()));
    let high = before.and_then(|before| ranks.get(before));
    let low = others.map(|(_, rank)| rank);
    let low = low
        .filter(|rank| high.is_none_or(|high| *rank < high))
        .max();
    let placed = rank::between(low.map(String::as_str), high.map(String::as_str), ids.len());
    // 两头挨着、插不进去了：先后不变，整批重新隔开。
    let placed = match placed {
        Some(placed) => ids.iter().map(|id| id.to_string()).zip(placed).collect(),
        None => respaced(ranks, wanted.iter().map(|id| id.to_string()).collect()),
    };
    ranks.extend(placed);
    Ok(())
}

/// 照 `order` 从头排开，不在里面的照原来的先后接在最后。
fn respaced(ranks: &Ranks, mut order: Vec<String>) -> Vec<(String, String)> {
    let listed = order.iter().cloned().collect::<HashSet<_>>();
    order.extend(in_order(ranks).filter(|id| !listed.contains(*id)).cloned());
    let spread = rank::spread(order.len());
    order.into_iter().zip(spread).collect()
}

/// 排过的，按先后。
fn in_order(ranks: &Ranks) -> impl Iterator<Item = &String> {
    let mut ranked = ranks.iter().collect::<Vec<_>>();
    ranked.sort_by_key(|(id, rank)| (*rank, *id));
    ranked.into_iter().map(|(id, _)| id)
}

/// 文件夹里的只是次序：素材已经搬去别处的去掉。在回收站里的留着，放回来时还在原处。
fn drop_left(
    library: &LibraryKey,
    connection: &Connection,
    ranks: &mut Ranks,
    shown: &[String],
) -> Result<(), String> {
    let shown = shown.iter().collect::<HashSet<_>>();
    let hidden = ranks.keys().filter(|id| !shown.contains(id)).cloned();
    for asset_id in hidden.collect::<Vec<_>>() {
        let trashed = exists(
            connection,
            "SELECT 1 FROM assets WHERE repo_id = ?1 AND asset_id = ?2 AND status = 'deleted'",
            &[&library, &asset_id],
        )?;
        if !trashed {
            ranks.remove(&asset_id);
        }
    }
    Ok(())
}
