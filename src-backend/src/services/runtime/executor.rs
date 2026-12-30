//! 资源库读写的执行边界：读直接在调用线程上做，写在 Runtime 级写锁后面做，改动资源库集合的写完成后
//! 重新同步文件监听。宿主在自己的任务线程里调用，这里不再借 Tokio 的阻塞池。

use std::sync::{MutexGuard, TryLockError};
use std::thread;
use std::time::{Duration, Instant};

use super::{sync_watched_paths, RepositoryRuntime};
use crate::services::mutsuki_runner::WriteTurn;
use crate::services::repository::{waiting_until, NeverCancelled, RepositoryState, WriteHold};

/// 限时排队时每隔多久看一次轮到没有。
const RETRY_EVERY: Duration = Duration::from_millis(5);

fn log_runtime_operation_error(action: &str, message: &str, error: &str) {
    crate::app_log!(
        "error",
        "runtime.executor",
        action,
        message,
        serde_json::json!({ "error": error })
    );
}

impl RepositoryRuntime {
    /// 只读操作。失败记日志后交回原因。
    pub fn read<T>(
        &self,
        operation: impl FnOnce(&RepositoryState) -> Result<T, String>,
    ) -> Result<T, String> {
        let result = operation(&self.repository_state);
        if let Err(error) = &result {
            log_runtime_operation_error("readFailed", "资源库读取操作失败。", error);
        }
        result
    }

    /// 写操作，拿着 Runtime 级写锁做，写入互相排队。
    pub fn write<T>(
        &self,
        operation: impl FnOnce(&RepositoryState) -> Result<T, String>,
    ) -> Result<T, String> {
        self.write_until(None, operation)
    }

    /// 和 [`Self::write`] 一样，最多等到 `until`：在这里排队、等别的进程、等数据库都算；到时还轮不到就报错，
    /// 什么也不写。
    pub fn write_until<T>(
        &self,
        until: Option<Instant>,
        operation: impl FnOnce(&RepositoryState) -> Result<T, String>,
    ) -> Result<T, String> {
        let result = self
            .take_turn(until)
            .and_then(|_guard| waiting_until(until, || operation(&self.repository_state)));
        if let Err(error) = &result {
            log_runtime_operation_error("writeFailed", "资源库写入操作失败。", error);
        }
        result
    }

    /// 占着写锁做，做得久的能隔一会儿让一让，见 [`WriteHold`]。
    pub(crate) fn write_in_turns<T>(
        &self,
        operation: impl FnOnce(&RepositoryState, &dyn WriteHold) -> Result<T, String>,
    ) -> Result<T, String> {
        let turn = WriteTurn::new(&self.write_lock, &NeverCancelled);
        let (mut operation, mut done) = (Some(operation), None);
        let result = turn.hold(&mut || {
            if let Some(operation) = operation.take() {
                done = Some(operation(&self.repository_state, &turn)?);
            }
            Ok(())
        });
        let result = result.and_then(|()| done.ok_or_else(|| "资源库写入没有结果".to_string()));
        if let Err(error) = &result {
            log_runtime_operation_error("writeFailed", "资源库写入操作失败。", error);
        }
        result
    }

    fn take_turn(&self, until: Option<Instant>) -> Result<MutexGuard<'_, ()>, String> {
        let poisoned = || "repository write lock poisoned".to_string();
        let Some(until) = until else {
            return self.write_lock.lock().map_err(|_| poisoned());
        };
        loop {
            match self.write_lock.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(TryLockError::Poisoned(_)) => return Err(poisoned()),
                Err(TryLockError::WouldBlock) if Instant::now() >= until => {
                    return Err("资源库正忙着别的事，没有等到".to_string());
                }
                Err(TryLockError::WouldBlock) => thread::sleep(RETRY_EVERY),
            }
        }
    }

    /// 改动资源库集合（新建、删除、换位置）的写操作，完成后按新的资源库列表重新同步文件监听。
    pub fn collection_write<T>(
        &self,
        operation: impl FnOnce(&RepositoryState) -> Result<T, String>,
    ) -> Result<T, String> {
        let result = self
            .write_lock
            .lock()
            .map_err(|_| "repository write lock poisoned".to_string())
            .and_then(|_guard| {
                let response = operation(&self.repository_state)?;
                sync_watched_paths(&self.repository_state, &self.watcher_handle)?;
                Ok(response)
            });
        if let Err(error) = &result {
            log_runtime_operation_error("collectionWriteFailed", "资源库集合写入操作失败。", error);
        }
        result
    }
}
