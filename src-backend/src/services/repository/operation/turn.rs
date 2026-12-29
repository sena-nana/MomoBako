//! 做很久的事隔一会儿放开写锁，让同步、别的操作进来一下。
//!
//! 放开的时候这件事还没做完，恢复锁不能真的放：别的进程会当它是断掉的，替它做完。所以锁还拿着，只借给同一个进程里
//! 的别人（他们靠写锁排队），并说明是哪件事借出来的，收拾断掉的事时跳过它。

use std::cell::Cell;
use std::sync::{LazyLock, PoisonError};
use std::time::Instant;

use super::*;

/// 占着写锁最多这么久。
const HELD_FOR: Duration = Duration::from_millis(200);
/// 放开以后至少等这么久：等着的隔十毫秒才看一眼写锁。
const LET_OTHERS_IN: Duration = Duration::from_millis(12);

/// 资源库写锁怎么占、怎么让。
pub(crate) trait WriteHold {
    /// 占上写锁做一段。
    fn hold(&self, work: &mut dyn FnMut() -> Result<(), String>) -> Result<(), String>;
    /// 正占着写锁时放开它做一段，做完再占回来。
    fn outside(&self, work: &mut dyn FnMut()) -> Result<(), String>;
}

/// 这一轮写锁占了多久。
pub(crate) struct Pace<'a> {
    turn: &'a dyn WriteHold,
    since: Cell<Instant>,
}

impl<'a> Pace<'a> {
    pub(crate) fn new(turn: &'a dyn WriteHold) -> Self {
        Self {
            turn,
            since: Cell::new(Instant::now()),
        }
    }

    /// 占得够久了就让一让，交回让过没有。放开的时候资源库可能搬走了、换成了别的，那就停下。
    pub(super) fn rest_if_due(
        &self,
        state: &RepositoryState,
        repo: &RepositoryRecord,
        lock: &OperationLock,
        operation_id: &str,
    ) -> Result<bool, String> {
        if self.since.get().elapsed() < held_for() {
            return Ok(false);
        }
        let lent = lock.lend(operation_id);
        self.turn.outside(&mut || thread::sleep(LET_OTHERS_IN))?;
        drop(lent);
        self.since.set(Instant::now());
        let now = state.load_repository_record(&repo.summary.repo_id)?;
        if now.library != repo.library || now.summary.path != repo.summary.path {
            return Err("资源库中途搬走了或者换成了别的，停在这里".to_string());
        }
        Ok(true)
    }
}

/// 借出去的恢复锁，按锁文件的位置放。
static LENT: LazyLock<Mutex<HashMap<PathBuf, Vec<LentLock>>>> = LazyLock::new(Mutex::default);

struct LentLock {
    operation_id: String,
    file: Arc<File>,
}

fn lent() -> std::sync::MutexGuard<'static, HashMap<PathBuf, Vec<LentLock>>> {
    LENT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 借出去的一段，放下就收回。
pub(super) struct Lent {
    path: PathBuf,
    operation_id: String,
}

impl Lent {
    pub(super) fn new(path: &Path, operation_id: &str, file: Arc<File>) -> Self {
        lent()
            .entry(path.to_path_buf())
            .or_default()
            .push(LentLock {
                operation_id: operation_id.to_string(),
                file,
            });
        Self {
            path: path.to_path_buf(),
            operation_id: operation_id.to_string(),
        }
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        let mut lent = lent();
        if let Some(locks) = lent.get_mut(&self.path) {
            locks.retain(|lock| lock.operation_id != self.operation_id);
            if locks.is_empty() {
                lent.remove(&self.path);
            }
        }
    }
}

/// 这把锁借出来了的话，拿一份。
pub(super) fn borrow_lock(path: &Path) -> Option<Arc<File>> {
    let lent = lent();
    Some(lent.get(path)?.first()?.file.clone())
}

/// 这把锁是哪几件还没做完的事借出来的。
pub(super) fn lenders(path: &Path) -> Vec<String> {
    let lent = lent();
    let locks = lent.get(path).into_iter().flatten();
    locks.map(|lock| lock.operation_id.clone()).collect()
}

#[cfg(not(test))]
fn held_for() -> Duration {
    HELD_FOR
}

#[cfg(test)]
thread_local! {
    static HELD_FOR_NOW: Cell<Duration> = const { Cell::new(HELD_FOR) };
}

#[cfg(test)]
fn held_for() -> Duration {
    HELD_FOR_NOW.with(Cell::get)
}

/// 每一步都让一让。
#[cfg(test)]
pub(crate) fn rest_at_every_step() {
    HELD_FOR_NOW.with(|cell| cell.set(Duration::ZERO));
}

/// 没有别人和它抢写锁，直接做。
#[cfg(test)]
pub(crate) struct Alone;

#[cfg(test)]
impl WriteHold for Alone {
    fn hold(&self, work: &mut dyn FnMut() -> Result<(), String>) -> Result<(), String> {
        work()
    }

    fn outside(&self, work: &mut dyn FnMut()) -> Result<(), String> {
        work();
        Ok(())
    }
}
