//! 后台在一个资源库里慢慢补东西（搜索索引、图片指纹）的线程：同一个库同一种活一次一个，随时能叫停。
//!
//! 线程自己开着一个数据库连接。Windows 上开着的文件删不掉也改不了名，所以要动库文件的操作
//! 先用 [`pause`] 叫停它们、等它们关掉连接，做完以前也不让新的开始。

use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, LazyLock, MutexGuard, PoisonError};
use std::time::Instant;

/// 等后台停下最多等这么久：够等完一次写锁，再加补完手上这一批。
const PAUSE_WAIT: Duration = Duration::from_secs(15);

#[derive(Default)]
struct Workers {
    /// 正在补的库、做的是哪种活，和它的停止标志。
    running: HashMap<(PathBuf, &'static str), Arc<AtomicBool>>,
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

/// 这个库的这种活现在有没有线程在做。
pub(super) fn is_running(database: &Path, job: &'static str) -> bool {
    let key = (canonical(database), job);
    workers().running.contains_key(&key)
}

/// 占着「正在补」的位置。线程正常结束、出错、崩溃都会让出来。
pub(super) struct Working {
    pub(super) database: PathBuf,
    job: &'static str,
    /// 有操作要独占这个库时变成真，批与批之间看一眼。
    pub(super) stop: Arc<AtomicBool>,
}

impl Working {
    /// 占下这个库的这种活；已经有线程在做、或者有操作要独占它时没有。
    pub(super) fn claim(database: &Path, job: &'static str) -> Option<Self> {
        let database = canonical(database);
        let mut workers = workers();
        if workers.running.contains_key(&(database.clone(), job))
            || workers.paused.iter().any(|at| database.starts_with(at))
        {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        workers
            .running
            .insert((database.clone(), job), stop.clone());
        Some(Self {
            database,
            job,
            stop,
        })
    }

    pub(super) fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// 起一个线程去做 `work`。线程里的连接要在 `work` 返回以前关掉，之后才让出位置。
    pub(super) fn spawn(self, work: impl FnOnce(&Self) + Send + 'static) {
        let job = self.job;
        let started = thread::Builder::new()
            .name(job.to_string())
            .spawn(move || work(&self));
        if let Err(error) = started {
            crate::app_log!(
                "warn",
                "repository.background",
                "startThreadFailed",
                "没能启动后台线程，下次用到时再试。",
                serde_json::json!({ "job": job, "error": error.to_string() })
            );
        }
    }
}

impl Drop for Working {
    fn drop(&mut self) {
        if thread::panicking() {
            crate::app_log!(
                "error",
                "repository.background",
                "threadPanicked",
                "后台线程崩溃，下次用到时再补。",
                serde_json::json!({ "job": self.job, "path": self.database.to_string_lossy() })
            );
        }
        let key = (self.database.clone(), self.job);
        workers().running.remove(&key);
        FINISHED.notify_all();
    }
}

/// 拿着它的时候，后台不碰这个地方的库。
#[derive(Debug)]
pub(super) struct Paused(PathBuf);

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
pub(super) fn pause(place: &Path) -> Result<Paused, String> {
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
        for ((database, _), stop) in &workers.running {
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
                "repository.background",
                "pauseTimedOut",
                "后台还在整理资源库，没等到它停下，库文件没有改动。",
                serde_json::json!({ "path": paused.0.to_string_lossy() })
            );
            return Err("后台还在整理这个资源库，请稍后再试。文件没有改动。".to_string());
        }
        workers = FINISHED
            .wait_timeout(workers, left)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
}
