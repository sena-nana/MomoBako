//! 手动排次序：拖一件只写一行（`nudge.rs`）；头一次排、或者有几件还没排过时，先照屏幕上的次序补齐，整批记一项。

use super::list::OrderPlace;
use super::nudge::nudge;
use super::*;

/// 一件素材排到哪去：放在谁前面，没有就是最后。
pub(super) struct Move<'m> {
    pub(super) ids: &'m [String],
    pub(super) before: Option<&'m str>,
}

/// 挪几件素材，并改成按手动次序看。
pub(in super::super) fn arrange(
    state: &RepositoryState,
    request: ArrangeRequest,
) -> Result<(), String> {
    let ArrangeRequest {
        repo_id,
        container,
        move_ids,
        before,
        sort,
        seed,
    } = request;
    let place = Spot::find(state, &repo_id, &container)?;
    let sentence = format!("排了「{}」里 {} 项的次序", place.name, move_ids.len());
    let (origin, kind) = (state.desktop_origin(), OperationKind::Arrange);
    let mut operation = Operation::begin(state, &repo_id, origin, kind, move |_| sentence.clone())?;
    let moved = Move {
        ids: &move_ids,
        before: before.as_deref(),
    };
    reorder(&mut operation, &place, &sort, seed, Some(moved))?;
    operation.finish(None).map(|_| ())
}

/// 改成按手动次序看，或者不再这样看。改成手动时给没排过的补上次序；关掉时排过的次序留着。
pub(in super::super) fn set_manual_order(
    state: &RepositoryState,
    request: ManualOrderRequest,
) -> Result<(), String> {
    let place = Spot::find(state, &request.repo_id, &request.container)?;
    let sentence = match request.on {
        true => format!("「{}」改成按手动排的次序", place.name),
        false => format!("「{}」不再按手动排的次序", place.name),
    };
    let (origin, kind) = (state.desktop_origin(), OperationKind::Arrange);
    let repo_id = &request.repo_id;
    let mut operation = Operation::begin(state, repo_id, origin, kind, move |_| sentence.clone())?;
    if request.on {
        reorder(&mut operation, &place, &request.sort, request.seed, None)?;
    } else {
        operation.change_records(|tx, touched| place.set_manual(tx, touched, false))?;
    }
    operation.finish(None).map(|_| ())
}

/// 请求里说的那个地方，换成了编号。
struct Spot {
    kind: ContainerKind,
    /// 合集或文件夹的编号，最外层是空的。
    id: String,
    /// 文件夹的路径，合集的是空的。
    path: String,
    name: String,
}

impl Spot {
    fn find(
        state: &RepositoryState,
        repo_id: &str,
        container: &OrderContainer,
    ) -> Result<Self, String> {
        let (repo, connection) = open_repository(state, repo_id)?;
        let library = &repo.library;
        match container {
            OrderContainer::Collection(id) => {
                let name = connection
                    .query_row(
                        "SELECT name FROM collections WHERE repo_id = ?1 AND collection_id = ?2",
                        params![library, id],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(db_error)?;
                Ok(Self {
                    kind: ContainerKind::Collection,
                    id: id.clone(),
                    path: String::new(),
                    name: name.ok_or("合集已经不在了")?,
                })
            }
            OrderContainer::Folder(path) => {
                let path = normalize_directory_path(path)?;
                Ok(Self {
                    kind: ContainerKind::Folder,
                    id: folder_info::folder_id_for(&connection, library, &path)?,
                    name: match operation::entry_name(&path) {
                        "" => repo.summary.name.clone(),
                        name => name.to_string(),
                    },
                    path,
                })
            }
        }
    }

    fn container(&self) -> Container<'_> {
        Container {
            kind: self.kind,
            id: &self.id,
        }
    }

    fn order_place<'p>(&'p self, whole: &'p WholeFolders) -> OrderPlace<'p> {
        match self.kind {
            ContainerKind::Collection => OrderPlace::collection(&self.id),
            ContainerKind::Folder => OrderPlace::folder(&self.id, &self.path, whole),
        }
    }

    /// 现在是不是按手动次序看。
    fn is_manual(&self, connection: &Connection, library: &LibraryKey) -> Result<bool, String> {
        let table = match self.kind {
            ContainerKind::Collection => ("collections", "collection_id"),
            ContainerKind::Folder => ("folder_info", "folder_id"),
        };
        exists(
            connection,
            &format!(
                "SELECT 1 FROM {} WHERE repo_id = ?1 AND {} = ?2 AND manual_order != 0",
                table.0, table.1
            ),
            &[&library, &self.id],
        )
    }

    fn set_manual(
        &self,
        tx: &Transaction<'_>,
        touched: &mut Touched<'_>,
        on: bool,
    ) -> Result<(), String> {
        let library = touched.site().library();
        match self.kind {
            ContainerKind::Collection => {
                touched.touch(tx, &COLLECTION, &self.id)?;
                tx.execute(
                    "UPDATE collections SET manual_order = ?3, updated_at = ?4
                     WHERE repo_id = ?1 AND collection_id = ?2 AND manual_order != ?3",
                    params![library, self.id, on, now_rfc3339()],
                )
                .map(|_| ())
                .map_err(db_error)
            }
            ContainerKind::Folder => folder_info::set_manual(tx, touched, &self.id, on),
        }
    }

    /// 按 `sort` 列出这里的全部素材，和界面看到的次序一样，不管界面上有没有筛选。
    fn listed(
        &self,
        connection: &Connection,
        repo: &RepositoryRecord,
        kinds: &Arc<AssetKinds>,
        place: &OrderPlace<'_>,
        sort: Vec<SearchSort>,
        seed: Option<u64>,
    ) -> Result<Vec<String>, String> {
        let is_folder = self.kind == ContainerKind::Folder;
        let within = Condition::field("asset.folder", "within", self.path.as_str());
        let query = EntryQuery {
            sort,
            collection_id: (!is_folder).then(|| self.id.clone()),
            ..EntryQuery::of(if is_folder {
                within
            } else {
                Condition::default()
            })
        };
        let list = entry_list::list_entries(connection, repo, kinds, &query, seed)?;
        let rows = list.rows.into_iter();
        let rows = rows.filter(|row| place.holds(&row.path));
        Ok(rows.map(|row| row.asset_id).collect())
    }
}

/// 照 `sort` 说的次序补齐，再挪 `moved` 里的几件，写成手动次序。
///
/// 算法：本来就是手动次序的，只动挪的那几件（[`nudge`]）。走不了时列出这里全部的来排：屏幕上本来就是
/// 手动次序时，排过的一个不动，没排过的接在最后，挪的那几件插进两个之间；屏幕上是别的次序
/// 时，以前手动排过什么都不算，整批照屏幕上的重新排。看不见的（在回收站里的、藏在整件文件夹里的）留着自己的位置，
/// 重新排时接在最后。
fn reorder(
    operation: &mut Operation<'_>,
    place: &Spot,
    sort: &[SearchSort],
    seed: Option<u64>,
    moved: Option<Move<'_>>,
) -> Result<(), String> {
    let repo = operation.repo().clone();
    let kinds = AssetKinds::load(operation.state());
    let connection: &Connection = operation.connection();
    let manual = place.is_manual(connection, &repo.library)?;
    let by_rank = [SearchSort::ascending(MANUAL_SORT)];
    let sort = match sort {
        [] if manual => &by_rank[..],
        sort => sort,
    };
    // 换成手动看法时，以前排过的留着；拖动时屏幕上是什么次序就从什么次序开始。
    let keeps = moved.is_none() || sort.first().is_some_and(|sort| sort.field == MANUAL_SORT);
    let whole = WholeFolders::load(connection, &repo.library, &kinds).map_err(db_error)?;
    let order_place = place.order_place(&whole);
    if let Some(moved) = moved.as_ref().filter(|_| manual && keeps) {
        if operation.change_records(|tx, touched| nudge(tx, touched, &order_place, moved))? {
            return Ok(());
        }
    }
    let connection: &Connection = operation.connection();
    let shown = place.listed(connection, &repo, &kinds, &order_place, sort.to_vec(), seed)?;
    operation.change_records(|tx, touched| {
        let library = touched.site().library();
        let old = load_ranks(library, tx, &place.container())?;
        let mut ranks = settled(&old, &shown, keeps);
        if let Some(moved) = &moved {
            place_before(&mut ranks, &shown, moved)?;
        }
        if place.kind == ContainerKind::Folder {
            drop_left(library, tx, &mut ranks, &shown)?;
        }
        write_ranks(tx, touched, place, &old, &ranks, moved.as_ref())?;
        place.set_manual(tx, touched, true)
    })
}

type Ranks = HashMap<String, String>;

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

/// 写变了的几件。只有挪的那几件变了时一件记一项，否则整批记一项。
fn write_ranks(
    tx: &Transaction<'_>,
    touched: &mut Touched<'_>,
    place: &Spot,
    old: &Ranks,
    new: &Ranks,
    moved: Option<&Move<'_>>,
) -> Result<(), String> {
    let library = touched.site().library();
    let container = place.container();
    let changed = new.iter().filter(|(id, rank)| old.get(*id) != Some(*rank));
    let changed = changed.collect::<Vec<_>>();
    let gone = old.keys().filter(|id| !new.contains_key(*id));
    let gone = gone.collect::<Vec<_>>();
    let is_moved = |id: &String| moved.is_some_and(|moved| moved.ids.contains(id));
    if gone.is_empty() && changed.iter().all(|(id, _)| is_moved(id)) {
        for (asset_id, _) in &changed {
            touched.touch(tx, &PLACEMENT, &container.placement(asset_id))?;
        }
    } else {
        touched.touch(tx, &PLACEMENT_ORDER, &container.path())?;
    }
    for (asset_id, rank) in changed {
        set_rank(library, tx, &container, asset_id, Some(rank))?;
    }
    for asset_id in gone {
        set_rank(library, tx, &container, asset_id, None)?;
    }
    Ok(())
}
