//! 恢复锁：同一个资源库同时只有一个进程在动文件、收拾上次断掉的事。
//!
//! 锁在资源库数据库旁边的一个空文件上，由系统管，进程没了自动放开。同一进程里已经靠写锁排队，这里防的是
//! 同时开了两个 MomoBako。做到一半让一让的事把它借给同一进程里的别人，见 `turn`。

use std::fs::TryLockError;
use std::time::Instant;

use super::super::patience::patience;
use super::*;

const LOCK_FILE_NAME: &str = "operations.lock";
/// 拿不到时每隔多久再试一次、一共等多久。
const RETRY_EVERY: Duration = Duration::from_millis(100);
const WAIT: Duration = Duration::from_secs(3);

/// 拿着的锁，放下就放开。
pub(super) struct OperationLock {
    path: PathBuf,
    file: Arc<File>,
}

impl OperationLock {
    /// 等上几秒，还拿不到就报错。这一次说好了最多等到什么时候的（[`patience`]），到时就不等了。
    pub(super) fn acquire(
        state: &RepositoryState,
        repo: &RepositoryRecord,
    ) -> Result<Self, String> {
        let (started, wait) = (Instant::now(), patience(WAIT));
        loop {
            if let Some(lock) = Self::try_acquire(&state.root, repo)? {
                return Ok(lock);
            }
            let left = wait.saturating_sub(started.elapsed());
            if left.is_zero() {
                break;
            }
            thread::sleep(RETRY_EVERY.min(left));
        }
        log_operation(
            "warn",
            "lockBusy",
            "另一个进程一直占着这个资源库。",
            &repo.summary.repo_id,
            serde_json::json!({ "waitedMs": started.elapsed().as_millis() as u64 }),
        );
        Err("另一个 MomoBako 正在改这个资源库，稍后再试".to_string())
    }

    /// 别人拿着时交回空的，不等。
    pub(super) fn try_acquire(
        service_root: &Path,
        repo: &RepositoryRecord,
    ) -> Result<Option<Self>, String> {
        let path = lock_path(service_root, repo)?;
        let file = match turn::borrow_lock(&path) {
            Some(file) => Some(file),
            None => try_lock(&path)?.map(Arc::new),
        };
        Ok(file.map(|file| Self { path, file }))
    }

    /// `operation_id` 这件事还没做完，先把锁借给同一进程里的别人。放下交回的就收回来。
    pub(super) fn lend(&self, operation_id: &str) -> Lent {
        Lent::new(&self.path, operation_id, self.file.clone())
    }

    /// 是哪几件还没做完的事借出来的。
    pub(super) fn lenders(&self) -> Vec<String> {
        turn::lenders(&self.path)
    }
}

fn lock_path(service_root: &Path, repo: &RepositoryRecord) -> Result<PathBuf, String> {
    let storage = ensure_repository_storage_paths(
        service_root,
        &repo.summary.repo_id,
        Path::new(&repo.summary.path),
        &repo.backend_record.plugin_id,
    )?;
    Ok(storage.metadata_dir.join(LOCK_FILE_NAME))
}

/// 别人拿着时交回空的。
fn try_lock(path: &Path) -> Result<Option<File>, String> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .map_err(io_error)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(io_error(error)),
    }
}
