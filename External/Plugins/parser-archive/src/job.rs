//! 后台任务：宿主等一次调用最多 30 秒，解一个大文件可能要几分钟，所以在自己的线程里做，宿主反复来问。
//!
//! 第一次带着新编号来的调用开始做，每次最多等 [`WAIT`]，没做完就交回写了多少。做完的结果交出去就忘掉。宿主
//! 不来问了（关了页面、重启了）时任务自己停。

use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// 一次调用最多等这么久，后面还有别的调用排着。
const WAIT: Duration = Duration::from_millis(400);
/// 这么久没人来问就不做了。
const ABANDONED: Duration = Duration::from_secs(60);

/// 限定时间内没读完。
pub const OUT_OF_TIME: &str =
    "压缩包太大，或同一批的压缩包太多，没有在限定时间内读完；可以单独再读一次";

/// 一个任务的进度，做事的线程和来问的调用都看它。
pub struct Ticket {
    cancelled: AtomicBool,
    bytes: AtomicU64,
    asked: Mutex<Instant>,
    /// 到点就停，不等人来问。
    deadline: Option<Instant>,
}

impl Ticket {
    fn new(deadline: Option<Instant>) -> Self {
        Self {
            cancelled: AtomicBool::new(false),
            bytes: AtomicU64::new(0),
            asked: Mutex::new(Instant::now()),
            deadline,
        }
    }

    /// 在一次调用里做完的事用它。
    pub fn until(deadline: Instant) -> Self {
        Self::new(Some(deadline))
    }

    /// 还要不要接着做。
    pub fn check(&self) -> Result<(), String> {
        if self.cancelled.load(Ordering::Relaxed) || locked(&self.asked).elapsed() > ABANDONED {
            return Err("已取消".into());
        }
        if self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            return Err(OUT_OF_TIME.into());
        }
        Ok(())
    }

    pub fn add(&self, bytes: u64) {
        self.bytes.fetch_add(bytes, Ordering::Relaxed);
    }
}

/// 读的时候顺便看还要不要接着做。
pub struct Watched<'a, R> {
    pub inner: R,
    pub ticket: &'a Ticket,
}

impl<R: Read> Read for Watched<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.ticket.check().map_err(io::Error::other)?;
        self.inner.read(buffer)
    }
}

impl<R: Seek> Seek for Watched<'_, R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.inner.seek(to)
    }
}

struct Job {
    ticket: Ticket,
    result: Mutex<Option<Result<Value, String>>>,
    done: Condvar,
}

static JOBS: LazyLock<Mutex<HashMap<String, Arc<Job>>>> = LazyLock::new(Mutex::default);

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 开始或接着等一个任务。
pub fn run(
    id: &str,
    work: impl FnOnce(&Ticket) -> Result<Value, String> + Send + 'static,
) -> Result<Value, String> {
    let job = {
        let mut jobs = locked(&JOBS);
        jobs.retain(|_, job| locked(&job.ticket.asked).elapsed() <= ABANDONED);
        match jobs.get(id) {
            Some(job) => job.clone(),
            None => {
                let job = Arc::new(Job {
                    ticket: Ticket::new(None),
                    result: Mutex::new(None),
                    done: Condvar::new(),
                });
                let worker = job.clone();
                std::thread::Builder::new()
                    .name("archive-job".into())
                    .spawn(move || {
                        let result = catch_unwind(AssertUnwindSafe(|| work(&worker.ticket)))
                            .unwrap_or_else(|_| Err("压缩包内容异常，读取中断".into()));
                        *locked(&worker.result) = Some(result);
                        worker.done.notify_all();
                    })
                    .map_err(|error| format!("开不了读取线程（{error}）"))?;
                jobs.insert(id.to_string(), job.clone());
                job
            }
        }
    };
    *locked(&job.ticket.asked) = Instant::now();
    let waiting = locked(&job.result);
    let (mut result, _) = job
        .done
        .wait_timeout_while(waiting, WAIT, |result| result.is_none())
        .unwrap_or_else(PoisonError::into_inner);
    match result.take() {
        Some(result) => {
            locked(&JOBS).remove(id);
            result
        }
        None => Ok(json!({ "pending": true, "bytes": job.ticket.bytes.load(Ordering::Relaxed) })),
    }
}

/// 不要了。没有这个任务时什么也不做。
pub fn cancel(id: &str) {
    if let Some(job) = locked(&JOBS).remove(id) {
        job.ticket.cancelled.store(true, Ordering::Relaxed);
    }
}
