//! 手动排次序：拖一件只写一行（`nudge.rs`）；头一次排、或者有几件还没排过时，先照屏幕上的次序补齐（`plan.rs`），
//! 整批记一项。
//!
//! 十万件的地方头一次排要写十万行，怎么不挡着别人：
//! - 列出来、算次序时不占写锁。占上以后看到别人改过这个资源库，放开重算；算了 [`TRIES`] 次还赶不上，
//!   就占着锁算；
//! - 要写的多时先把改前改后登记成「在做」，再一批批写，隔一会儿让出写锁，最后一批才改成照手动的看
//!   （[`Operation::change_in_slices`]）。断电以后照登记的写完，取消就照登记的写回去，不会留下半套；
//! - 写以前随时能取消。

use super::nudge::nudge;
use super::plan::{Plan, Rewrite};
use super::spot::Spot;
use super::*;
use crate::services::repository::operation::{Direction, Pace, Slices, WriteHold};

/// 不占写锁算几次。
const TRIES: usize = 2;
/// 变了的多过这么多件就分批写。
const SLICED_OVER: usize = 2_000;
/// 一批写几件。
const SLICE: usize = 500;

/// 占一次写锁做一段，做的时候能让一让。
pub(crate) type Held<'a> =
    dyn Fn(&mut dyn FnMut(&dyn WriteHold) -> Result<(), String>) -> Result<(), String> + 'a;

/// 一件素材排到哪去：放在谁前面，没有就是最后。
pub(super) struct Move<'m> {
    pub(super) ids: &'m [String],
    pub(super) before: Option<&'m str>,
}

/// 要把一个地方改成什么样。
pub(super) struct Wanted {
    repo_id: String,
    container: OrderContainer,
    /// 照不照手动的看。
    on: bool,
    /// 挪哪几件、放到哪一件前面。只换看法时没有。
    moved: Option<(Vec<String>, Option<String>)>,
    sort: Vec<SearchSort>,
    pub(super) seed: Option<u64>,
}

impl From<OrderChange> for Wanted {
    fn from(change: OrderChange) -> Self {
        match change {
            OrderChange::Arrange(request) => Self {
                repo_id: request.repo_id,
                container: request.container,
                on: true,
                moved: Some((request.move_ids, request.before)),
                sort: request.sort,
                seed: request.seed,
            },
            OrderChange::SetManual(request) => Self {
                repo_id: request.repo_id,
                container: request.container,
                on: request.on,
                moved: None,
                sort: request.sort,
                seed: request.seed,
            },
        }
    }
}

impl Wanted {
    pub(super) fn moved(&self) -> Option<Move<'_>> {
        let (ids, before) = self.moved.as_ref()?;
        let before = before.as_deref();
        Some(Move { ids, before })
    }

    /// 以前手动排过的留着：换成手动看法时，或者屏幕上本来就是手动次序时。
    pub(super) fn keeps(&self, manual: bool) -> bool {
        let sort = self.sort(manual);
        self.moved.is_none() || sort.first().is_some_and(|sort| sort.field == MANUAL_SORT)
    }

    /// 屏幕上按什么排，没说时是这里现在的次序。
    pub(super) fn sort(&self, manual: bool) -> Vec<SearchSort> {
        match self.sort.is_empty() && manual {
            true => vec![SearchSort::ascending(MANUAL_SORT)],
            false => self.sort.clone(),
        }
    }

    fn sentence(&self, place: &Spot) -> String {
        match &self.moved {
            Some((ids, _)) => format!("排了「{}」里 {} 项的次序", place.name, ids.len()),
            None if self.on => format!("「{}」改成按手动排的次序", place.name),
            None => format!("「{}」不再按手动排的次序", place.name),
        }
    }
}

/// 不占写锁先算好的一份，和算它的连接。
struct Ahead {
    plan: Plan,
    connection: Connection,
    /// 开始算以前，别的连接往库里写过第几次。
    commits: i64,
}

impl Ahead {
    /// 从开始算到现在没人动过：库里什么也没写过，或者写的是别的东西，这个资源库内容的版本没变。
    fn is_current(&self, kinds: &Arc<AssetKinds>) -> Result<bool, String> {
        Ok(commits_seen(&self.connection)? == self.commits
            || self.plan.is_current(&self.connection, kinds)?)
    }
}

fn commits_seen(connection: &Connection) -> Result<i64, String> {
    connection
        .query_row("PRAGMA data_version", [], |row| row.get(0))
        .map_err(db_error)
}

/// 改一次次序。
pub(crate) struct OrderTask<'a> {
    pub(crate) state: &'a RepositoryState,
    pub(crate) cancellation: &'a dyn CancellationCheck,
    pub(crate) report: &'a dyn Fn(OperationProgress),
    pub(crate) held: &'a Held<'a>,
}

impl<'a> OrderTask<'a> {
    pub(crate) fn run(&self, change: OrderChange) -> Result<(), String> {
        let wanted = Wanted::from(change);
        if !wanted.on {
            return (self.held)(&mut |_| {
                let (mut operation, place) = self.begin(&wanted)?;
                operation.change_records(|tx, touched| place.set_manual(tx, touched, false))?;
                operation.finish(None).map(|_| ())
            });
        }
        if wanted.moved.is_some() && self.nudged(&wanted)? {
            return Ok(());
        }
        let mut tries = 0;
        loop {
            self.cancellation.checkpoint()?;
            let mut ahead = match tries < TRIES {
                true => Some(self.plan_aside(&wanted)?),
                false => None,
            };
            self.cancellation.checkpoint()?;
            let mut done = false;
            (self.held)(&mut |turn| {
                let (operation, place) = self.begin(&wanted)?;
                done = self.write(operation, &place, &wanted, ahead.take(), turn)?;
                Ok(())
            })?;
            if done {
                return Ok(());
            }
            tries += 1;
        }
    }

    /// 占着写锁时调用。同一个地方上一次还没记完就不接着排：它让出写锁的时候，这里只写了一半。
    fn begin(&self, wanted: &Wanted) -> Result<(Operation<'a>, Spot), String> {
        self.cancellation.checkpoint()?;
        let place = Spot::find(self.state, &wanted.repo_id, &wanted.container)?;
        let sentence = wanted.sentence(&place);
        let (origin, kind) = (self.state.desktop_origin(), OperationKind::Arrange);
        let describe = move |_| sentence.clone();
        let operation = Operation::begin(self.state, &wanted.repo_id, origin, kind, describe)?;
        let path = place.container().path();
        if operation.is_being_changed(&PLACEMENT_ORDER, &HashSet::from([path.as_str()]))? {
            return Err("这里上一次排的次序还没记完，等一下再排".to_string());
        }
        Ok((operation, place))
    }

    /// 本来就照手动的看着的，先试试只动挪的那几件。走不了时返回假，什么也没写。
    fn nudged(&self, wanted: &Wanted) -> Result<bool, String> {
        let place = Spot::find(self.state, &wanted.repo_id, &wanted.container)?;
        let (repo, connection) = open_repository(self.state, &wanted.repo_id)?;
        let manual = place.is_manual(&connection, &repo.library)?;
        let (true, Some(moved)) = (manual && wanted.keeps(true), wanted.moved()) else {
            return Ok(false);
        };
        drop(connection);
        let mut nudged = false;
        (self.held)(&mut |_| {
            let (mut operation, place) = self.begin(wanted)?;
            let kinds = AssetKinds::load(self.state);
            let repo = operation.repo().clone();
            let connection: &Connection = operation.connection();
            // 占上写锁以前别人可能刚改成不照手动的看。
            if !place.is_manual(connection, &repo.library)? {
                return Ok(());
            }
            let whole = WholeFolders::load(connection, &repo.library, &kinds).map_err(db_error)?;
            let order_place = place.order_place(&whole);
            nudged =
                operation.change_records(|tx, touched| nudge(tx, touched, &order_place, &moved))?;
            operation.finish(None).map(|_| ())
        })?;
        Ok(nudged)
    }

    /// 不占写锁算好。
    fn plan_aside(&self, wanted: &Wanted) -> Result<Ahead, String> {
        let place = Spot::find(self.state, &wanted.repo_id, &wanted.container)?;
        let (repo, connection) = open_repository(self.state, &wanted.repo_id)?;
        let kinds = AssetKinds::load(self.state);
        let checkpoint = || self.cancellation.checkpoint();
        let commits = commits_seen(&connection)?;
        let plan = Plan::make(&connection, &repo, &kinds, &place, wanted, &checkpoint)?;
        Ok(Ahead {
            plan,
            connection,
            commits,
        })
    }

    /// 占着写锁写。`ahead` 是先算好的，过时了就不写，返回假；没有先算好的就在这里算。
    fn write(
        &self,
        mut operation: Operation<'_>,
        place: &Spot,
        wanted: &Wanted,
        ahead: Option<Ahead>,
        turn: &dyn WriteHold,
    ) -> Result<bool, String> {
        let repo = operation.repo().clone();
        let kinds = AssetKinds::load(self.state);
        let connection: &Connection = operation.connection();
        let checkpoint = || self.cancellation.checkpoint();
        let plan = match ahead {
            Some(ahead) if ahead.is_current(&kinds)? => ahead.plan,
            Some(_) => return Ok(false),
            None => Plan::make(connection, &repo, &kinds, place, wanted, &checkpoint)?,
        };
        let moved = wanted.moved();
        let rewrites = plan.rewrites();
        self.cancellation.checkpoint()?;
        if rewrites.len() > sliced_over() && plan.can_be_sliced(&rewrites, moved.as_ref()) {
            self.write_slices(&mut operation, place, &rewrites, turn)?;
        } else {
            operation.change_records(|tx, touched| {
                write_ranks(tx, touched, place, &rewrites, moved.as_ref())?;
                place.set_manual(tx, touched, true)
            })?;
        }
        operation.finish(None)?;
        Ok(true)
    }

    fn write_slices(
        &self,
        operation: &mut Operation<'_>,
        place: &Spot,
        rewrites: &[Rewrite<'_>],
        turn: &dyn WriteHold,
    ) -> Result<(), String> {
        let (container, size) = (place.container(), slice_size());
        let row = |rank: for<'r> fn(&'r Rewrite<'_>) -> Option<&'r str>| {
            let ranked = rewrites.iter().filter_map(|one| {
                let rank = rank(one)?;
                Some((one.asset_id.to_string(), serde_json::Value::from(rank)))
            });
            ranked.collect::<operation::Row>()
        };
        let slices = Slices {
            kind: &PLACEMENT_ORDER,
            id: container.path(),
            before: row(|one| one.old),
            after: row(|one| one.new),
            count: rewrites.len().div_ceil(size),
            write: &|site, tx, index, direction| {
                let start = index * size;
                let end = (start + size).min(rewrites.len());
                for one in &rewrites[start..end] {
                    let (from, to) = match direction {
                        Direction::Forward => (one.old, one.new),
                        Direction::Back => (one.new, one.old),
                    };
                    replace_rank(site.library(), tx, &container, one.asset_id, from, to)?;
                }
                Ok(())
            },
            close: &|tx, touched| place.set_manual(tx, touched, true),
        };
        let mut wrote = |done: usize, total: usize| {
            (self.report)(OperationProgress {
                phase: "writing".to_string(),
                label: "正在记下次序".to_string(),
                current: (done * size).min(rewrites.len()),
                total: rewrites.len(),
                percent: done as f32 * 100.0 / total.max(1) as f32,
            });
        };
        operation.change_in_slices(slices, &Pace::new(turn), self.cancellation, &mut wrote)
    }
}

/// 变了的多过这么多件就分批写。
pub(super) fn sliced_over() -> usize {
    #[cfg(test)]
    if ALWAYS_SLICE.with(std::cell::Cell::get) {
        return 0;
    }
    SLICED_OVER
}

/// 一批写几件。
pub(super) fn slice_size() -> usize {
    #[cfg(test)]
    if ALWAYS_SLICE.with(std::cell::Cell::get) {
        return 1;
    }
    SLICE
}

#[cfg(test)]
thread_local! {
    static ALWAYS_SLICE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 这条线程上再少也分批写，一批一件。
#[cfg(test)]
pub(in super::super) fn always_slice() {
    ALWAYS_SLICE.with(|cell| cell.set(true));
}

/// 一次写完变了的几件。只有挪的那几件变了时一件记一项，否则整批记一项。
fn write_ranks(
    tx: &Transaction<'_>,
    touched: &mut Touched<'_>,
    place: &Spot,
    rewrites: &[Rewrite<'_>],
    moved: Option<&Move<'_>>,
) -> Result<(), String> {
    let library = touched.site().library();
    let container = place.container();
    let moved = moved.map(|moved| moved.ids.iter().map(String::as_str));
    let moved = moved.into_iter().flatten().collect::<HashSet<_>>();
    let mut all = rewrites.iter();
    if all.all(|one| one.new.is_some() && moved.contains(one.asset_id)) {
        for one in rewrites {
            touched.touch(tx, &PLACEMENT, &container.placement(one.asset_id))?;
        }
    } else {
        touched.touch(tx, &PLACEMENT_ORDER, &container.path())?;
    }
    for one in rewrites {
        set_rank(library, tx, &container, one.asset_id, one.new)?;
    }
    Ok(())
}
