//! 恢复锁：同一个资源库同时只有一个进程在动文件、收拾上次断掉的事。
//!
//! 锁在资源库数据库旁边的一个空文件上，由系统管，进程没了自动放开。同一进程里已经靠写锁排队，这里防的是
//! 同时开了两个 MomoBako。
//!
//! 一件事分几段做时，段与段之间要把恢复锁让出来（[`AliveMark`]）：它另外一直拿着自己的一把锁，别的进程看得出
//! 它还在做，不会当成断掉的去收拾。

use std::fs::TryLockError;

use super::*;

const LOCK_FILE_NAME: &str = "operations.lock";
/// 拿不到时每隔多久再试一次、一共试几次。
const RETRY_EVERY: Duration = Duration::from_millis(100);
const ATTEMPTS: usize = 30;

/// 拿着的锁，放下就放开。
pub(super) struct OperationLock {
    _file: File,
}

impl OperationLock {
    /// 等上几秒，还拿不到就报错。
    pub(super) fn acquire(
        state: &RepositoryState,
        repo: &RepositoryRecord,
    ) -> Result<Self, String> {
        for attempt in 0..ATTEMPTS {
            if attempt > 0 {
                thread::sleep(RETRY_EVERY);
            }
            if let Some(lock) = Self::try_acquire(&state.root, repo)? {
                return Ok(lock);
            }
        }
        log_operation(
            "warn",
            "lockBusy",
            "另一个进程一直占着这个资源库。",
            &repo.summary.repo_id,
            serde_json::json!({ "attempts": ATTEMPTS }),
        );
        Err("另一个 MomoBako 正在改这个资源库，稍后再试".to_string())
    }

    /// 别人拿着时交回空的，不等。
    pub(super) fn try_acquire(
        service_root: &Path,
        repo: &RepositoryRecord,
    ) -> Result<Option<Self>, String> {
        let file = try_lock(&lock_path(service_root, repo, LOCK_FILE_NAME)?)?;
        Ok(file.map(|file| Self { _file: file }))
    }
}

/// 一件事自己的锁：拿着就是还在做。放下时连文件一起去掉。
pub(super) struct AliveMark {
    file: Option<File>,
    path: PathBuf,
}

impl AliveMark {
    /// 要在还拿着恢复锁的时候做，别的进程才不会在中间看走眼。
    pub(super) fn hold(
        service_root: &Path,
        repo: &RepositoryRecord,
        operation_id: &str,
    ) -> Result<Self, String> {
        let path = lock_path(service_root, repo, &alive_file_name(operation_id))?;
        let file = try_lock(&path)?.ok_or("这件事已经有人在做")?;
        Ok(Self {
            file: Some(file),
            path,
        })
    }
}

impl Drop for AliveMark {
    fn drop(&mut self) {
        self.file = None;
        remove_leftover(&self.path);
    }
}

/// 这件事是不是还有人在做，哪个进程都算。拿着恢复锁调用；进程没了剩下的空文件顺手去掉。
pub(super) fn is_alive(
    service_root: &Path,
    repo: &RepositoryRecord,
    operation_id: &str,
) -> Result<bool, String> {
    let path = lock_path(service_root, repo, &alive_file_name(operation_id))?;
    if !path.exists() {
        return Ok(false);
    }
    if try_lock(&path)?.is_none() {
        return Ok(true);
    }
    remove_leftover(&path);
    Ok(false)
}

fn alive_file_name(operation_id: &str) -> String {
    format!("{operation_id}.lock")
}

fn lock_path(service_root: &Path, repo: &RepositoryRecord, name: &str) -> Result<PathBuf, String> {
    let storage = ensure_repository_storage_paths(
        service_root,
        &repo.summary.repo_id,
        Path::new(&repo.summary.path),
        &repo.backend_record.plugin_id,
    )?;
    Ok(storage.metadata_dir.join(name))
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

/// 去不掉也不要紧：没有人拿着，下次还当它是断掉的。
fn remove_leftover(path: &Path) {
    if let Err(error) = fs::remove_file(path) {
        crate::app_log!(
            "warn",
            "repository.operation",
            "lockLeftover",
            "用完的锁文件没能去掉。",
            serde_json::json!({ "error": error.to_string() })
        );
    }
}
