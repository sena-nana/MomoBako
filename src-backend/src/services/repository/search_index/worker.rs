//! 后台补索引的线程：一个库一次一个，随时能叫停。
//!
//! 线程自己开着一个数据库连接。Windows 上开着的文件删不掉也改不了名，所以要动库文件的操作
//! 先用 [`pause`] 叫停它、等它关掉连接，做完以前也不让新的开始。

use super::build::{clean_stale, index_batch, is_current, log_failure, write};
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, LazyLock, MutexGuard, PoisonError};
use std::time::Instant;

/// 后台一次补多少件，补完一次就让别的写入先走，也看一眼要不要停。
const BATCH: usize = 1_000;
/// 等后台停下最多等这么久：够等完一次写锁，再加补完手上这一批。
const PAUSE_WAIT: Duration = Duration::from_secs(15);

#[derive(Default)]
struct Workers {
    /// 正在补的库和它的停止标志。
    running: HashMap<PathBuf, Arc<AtomicBool>>,
    /// 有操作要独占的文件夹或库文件，里面的库先不补。
    paused: Vec<PathBuf>,
}

static WORKERS: LazyLock<Mutex<Workers>> = LazyLock::new(Mutex::default);
/// 有线程退出时通知。
static FINISHED: Condvar = Condvar::new();

fn workers() -> MutexGuard<'static, Workers> {
    WORKERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 同一个地方只有一种写法，链接和 Windows 的长路径前缀不影响比较。
fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// 占着「正在补」的位置。线程正常结束、出错、崩溃都会让出来。
pub(super) struct Working {
    database: PathBuf,
    /// 有操作要独占这个库时变成真，批与批之间看一眼。
    pub(super) stop: Arc<AtomicBool>,
}

impl Working {
    /// 占下这个库；已经有线程在补、或者有操作要独占它时没有。
    pub(super) fn claim(database: &Path) -> Option<Self> {
        let database = canonical(database);
        let mut workers = workers();
        if workers.running.contains_key(&database)
            || workers.paused.iter().any(|at| database.starts_with(at))
        {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        workers.running.insert(database.clone(), stop.clone());
        Some(Self { database, stop })
    }
}

impl Drop for Working {
    fn drop(&mut self) {
        if thread::panicking() {
            crate::app_log!(
                "error",
                "repository.search",
                "backgroundBuildPanicked",
                "后台补搜索索引时崩溃，下次查询再补。",
                serde_json::json!({ "path": self.database.to_string_lossy() })
            );
        }
        workers().running.remove(&self.database);
        FINISHED.notify_all();
    }
}

/// 后台把剩下的补完，再清掉旧编号留下的行。已经在补、或者有操作要独占这个库时什么也不做。
pub(super) fn spawn(connection: &Connection, repo_id: &LibraryKey, kinds: &Arc<AssetKinds>) {
    let Some(path) = connection.path().filter(|path| !path.is_empty()) else {
        return;
    };
    let Some(working) = Working::claim(Path::new(path)) else {
        return;
    };
    let (repo_id, kinds) = (repo_id.clone(), kinds.clone());
    let started = thread::Builder::new()
        .name("search-index".to_string())
        .spawn(move || {
            // 连接在 `finish` 返回时关掉，之后 `working` 才让出位置。
            if let Err(error) = finish(&working.database, &repo_id, &kinds, &working.stop) {
                log_failure("backgroundBuildFailed", &repo_id, &error);
            }
        });
    if let Err(error) = started {
        crate::app_log!(
            "warn",
            "repository.search",
            "startIndexThreadFailed",
            "没能启动补搜索索引的线程，下次查询再试。",
            serde_json::json!({ "error": error.to_string() })
        );
    }
}

fn finish(
    database: &Path,
    repo_id: &LibraryKey,
    kinds: &AssetKinds,
    stop: &AtomicBool,
) -> Result<(), rusqlite::Error> {
    let stopped = || stop.load(Ordering::Relaxed);
    if stopped() {
        return Ok(());
    }
    // 库可能刚被移走，不能顺手建一个空的。
    let connection =
        Connection::open_with_flags(database, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    configure_repository_connection(&connection)?;
    loop {
        if stopped() {
            return Ok(());
        }
        let done = write(&connection, |tx| {
            // 别的进程换过清单就让它去补，免得两边来回重建。
            if !is_current(tx, kinds)? {
                return Ok(0);
            }
            index_batch(tx, repo_id, kinds, BATCH)
        })?;
        if done == 0 {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    if stopped() {
        return Ok(());
    }
    clean_stale(&connection)
}

/// 拿着它的时候，这个地方的库不会在后台补索引。
#[derive(Debug)]
pub(in super::super) struct Paused(PathBuf);

impl Drop for Paused {
    fn drop(&mut self) {
        let mut workers = workers();
        if let Some(at) = workers.paused.iter().position(|path| *path == self.0) {
            workers.paused.swap_remove(at);
        }
    }
}

/// 删除、改名或挪走库文件以前调用：叫停 `place`（库文件或它外面的文件夹）里的后台线程并等它们退出。
/// 等不到就报错，调用方这时一个文件都不要动。
pub(in super::super) fn pause(place: &Path) -> Result<Paused, String> {
    pause_within(place, PAUSE_WAIT)
}

pub(super) fn pause_within(place: &Path, wait: Duration) -> Result<Paused, String> {
    let deadline = Instant::now() + wait;
    let place = canonical(place);
    let mut workers = workers();
    workers.paused.push(place.clone());
    let paused = Paused(place);
    loop {
        let mut busy = false;
        for (database, stop) in &workers.running {
            if database.starts_with(&paused.0) {
                stop.store(true, Ordering::Relaxed);
                busy = true;
            }
        }
        if !busy {
            // 先放开锁再交出去，`Paused` 放掉时还要拿它。
            drop(workers);
            return Ok(paused);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            drop(workers);
            crate::app_log!(
                "warn",
                "repository.search",
                "pauseIndexTimedOut",
                "后台还在整理搜索索引，没等到它停下，库文件没有改动。",
                serde_json::json!({ "path": paused.0.to_string_lossy() })
            );
            return Err("后台还在整理这个资源库的搜索索引，请稍后再试。文件没有改动。".to_string());
        }
        workers = FINISHED
            .wait_timeout(workers, left)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
}
