//! 界面调用的执行通道：短时限、可取消、不和普通调用互相排队。
//!
//! 插件代码一旦开始就没法中断，所以时限只作用在等待的一方：到点就返回，晚到的结果丢弃。为了不让一次
//! 卡住的调用挡住后面的，全部执行单元都卡在已经放弃的调用上时再开一个，最多 [`MAX_WORKERS`] 个。

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::process::ProcessSupervisor;
use super::restart::{RestartPolicy, RestartTracker};
use crate::services::plugin_error::{
    PluginCallError, PLUGIN_UNAVAILABLE, RESPONSE_TOO_LARGE, UI_BUSY, UI_CANCELLED, UI_TIMEOUT,
};

/// 每个插件同时存在的界面执行单元上限：一个卡住时还有一个能用。
const MAX_WORKERS: usize = 2;
/// 排队上限，超过时直接返回忙，不让界面积压无用的请求。
const QUEUE_LIMIT: usize = 32;
/// 等待期间检查取消和执行单元状态的间隔。
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// 界面调用的取消开关。宿主留一份克隆，用户离开界面时调 [`Self::cancel`]。
#[derive(Clone, Debug, Default)]
pub struct PluginUiCancellation(Arc<AtomicBool>);

impl PluginUiCancellation {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// 发一次界面调用，返回插件的输出。
type SessionCall = Box<dyn Fn(&str, Value) -> Result<Value, SessionFailure> + Send>;
/// 新开一个进程内会话。
pub(super) type SessionFactory = Arc<dyn Fn() -> Result<SessionCall, String> + Send + Sync>;

/// 进程内会话的一次失败；`broken` 表示会话已经错位，不能再用。
pub(super) struct SessionFailure {
    pub(super) error: PluginCallError,
    pub(super) broken: bool,
}

/// 一个执行单元实际调用插件的方式。
pub(super) enum UiBackend {
    Process {
        supervisor: Arc<ProcessSupervisor>,
        next_request: u64,
    },
    Session(SessionBackend),
}

/// 进程内插件的界面会话。会话超时后响应会错位，只能弃用重开。
pub(super) struct SessionBackend {
    plugin_id: String,
    factory: SessionFactory,
    current: Option<SessionCall>,
    tracker: RestartTracker,
}

impl SessionBackend {
    pub(super) fn new(plugin_id: String, factory: SessionFactory, policy: RestartPolicy) -> Self {
        Self {
            plugin_id,
            factory,
            current: None,
            tracker: RestartTracker::new(policy),
        }
    }

    fn call(&mut self, method: &str, payload: Value) -> Result<Value, PluginCallError> {
        let session = match self.current.take() {
            Some(session) => session,
            None => {
                self.tracker.check(Instant::now())?;
                (self.factory)().map_err(|error| {
                    self.discard(&error);
                    PluginCallError::new(PLUGIN_UNAVAILABLE, error)
                })?
            }
        };
        match session(method, payload) {
            Ok(value) => {
                self.current = Some(session);
                Ok(value)
            }
            Err(failure) => {
                if failure.broken {
                    self.discard(&failure.error.message);
                    // 释放会话要等插件应答，插件卡住时会等很久，放到单独的线程里。
                    let release = thread::Builder::new()
                        .name(format!("momo-plugin-ui-release-{}", self.plugin_id));
                    if let Err(error) = release.spawn(move || drop(session)) {
                        eprintln!("[momobako] 界面会话释放线程启动失败：{error}");
                    }
                } else {
                    self.current = Some(session);
                }
                Err(failure.error)
            }
        }
    }

    fn discard(&mut self, reason: &str) {
        let gave_up = self.tracker.record_failure(reason, Instant::now());
        crate::app_log!(
            "error",
            "plugin.runtime",
            "uiSessionDiscarded",
            "进程内插件的界面会话失效，已弃用。",
            serde_json::json!({
                "pluginId": self.plugin_id,
                "failures": self.tracker.failure_count(),
                "gaveUp": gave_up,
                "reason": reason,
            })
        );
    }
}

impl UiBackend {
    fn call(&mut self, method: &str, payload: Value) -> Result<Value, PluginCallError> {
        match self {
            Self::Process {
                supervisor,
                next_request,
            } => {
                *next_request += 1;
                supervisor.call(*next_request, method, payload)
            }
            Self::Session(session) => session.call(method, payload),
        }
    }
}

type BackendFactory = Box<dyn Fn() -> UiBackend + Send + Sync>;

/// 一个插件的界面通道。第一次调用时才启动执行单元。
pub(super) struct UiLane {
    plugin_id: String,
    max_response_bytes: usize,
    backend: BackendFactory,
    shared: Arc<LaneShared>,
}

#[derive(Default)]
struct LaneShared {
    state: Mutex<LaneState>,
    /// 有新任务、有结果或通道关闭时通知。
    changed: Condvar,
}

#[derive(Default)]
struct LaneState {
    queue: VecDeque<UiJob>,
    next_job: u64,
    results: BTreeMap<u64, Result<Value, PluginCallError>>,
    /// 等待方已经放弃、插件还没返回的任务。
    abandoned: BTreeSet<u64>,
    workers: usize,
    processes: Vec<Arc<ProcessSupervisor>>,
    closed: bool,
}

struct UiJob {
    id: u64,
    method: String,
    payload: Value,
}

impl LaneShared {
    fn lock(&self) -> MutexGuard<'_, LaneState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl UiLane {
    pub(super) fn new(
        plugin_id: String,
        max_response_bytes: usize,
        backend: BackendFactory,
    ) -> Self {
        Self {
            plugin_id,
            max_response_bytes,
            backend,
            shared: Arc::default(),
        }
    }

    /// 发一次界面调用，等到有结果、到 `deadline` 或被取消为止。
    ///
    /// 还在排队就超时或取消的任务直接撤下，插件不会收到；已经开始的留给插件跑完，结果丢弃。
    pub(super) fn call(
        &self,
        method: &str,
        payload: Value,
        deadline: Instant,
        cancellation: &PluginUiCancellation,
    ) -> Result<Value, PluginCallError> {
        let mut state = self.shared.lock();
        if state.queue.len() >= QUEUE_LIMIT {
            return Err(PluginCallError::new(UI_BUSY, "排队的界面调用太多"));
        }
        let id = state.next_job;
        state.next_job += 1;
        state.queue.push_back(UiJob {
            id,
            method: method.to_string(),
            payload,
        });
        self.shared.changed.notify_all();
        loop {
            if let Some(result) = state.results.remove(&id) {
                return result;
            }
            let now = Instant::now();
            let given_up = if state.closed {
                Some(PluginCallError::new(PLUGIN_UNAVAILABLE, "插件正在重新加载"))
            } else if cancellation.is_cancelled() {
                Some(PluginCallError::new(UI_CANCELLED, "界面调用已取消"))
            } else if now >= deadline {
                Some(PluginCallError::new(
                    UI_TIMEOUT,
                    format!("插件没有在时限内响应 {method}"),
                ))
            } else {
                None
            };
            let queued = state.queue.iter().any(|job| job.id == id);
            let given_up = match given_up {
                None if queued => self.ensure_worker(&mut state).err(),
                other => other,
            };
            if let Some(error) = given_up {
                if queued {
                    state.queue.retain(|job| job.id != id);
                } else {
                    state.abandoned.insert(id);
                }
                return Err(error);
            }
            let wait = POLL_INTERVAL.min(deadline - now);
            state = self
                .shared
                .changed
                .wait_timeout(state, wait)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// 保证至少有一个执行单元没有卡住。已经到上限就返回忙。
    fn ensure_worker(&self, state: &mut LaneState) -> Result<(), PluginCallError> {
        if state.workers > state.abandoned.len() {
            return Ok(());
        }
        if state.workers >= MAX_WORKERS {
            return Err(PluginCallError::new(
                UI_BUSY,
                format!("插件还有 {} 次超时或取消的界面调用没有结束", state.workers),
            ));
        }
        let backend = (self.backend)();
        if let UiBackend::Process { supervisor, .. } = &backend {
            state.processes.push(supervisor.clone());
        }
        let shared = self.shared.clone();
        let plugin_id = self.plugin_id.clone();
        let max_response_bytes = self.max_response_bytes;
        thread::Builder::new()
            .name(format!("momo-plugin-ui-{}", self.plugin_id))
            .spawn(move || run_worker(&plugin_id, &shared, backend, max_response_bytes))
            .map_err(|error| {
                PluginCallError::new(PLUGIN_UNAVAILABLE, format!("界面线程启动失败：{error}"))
            })?;
        state.workers += 1;
        Ok(())
    }

    /// 关闭通道：等待中的调用立即返回，界面进程结束，执行线程自己退出。
    pub(super) fn close(&self) {
        let processes = {
            let mut state = self.shared.lock();
            state.closed = true;
            state.queue.clear();
            std::mem::take(&mut state.processes)
        };
        self.shared.changed.notify_all();
        for process in processes {
            process.terminate();
        }
    }
}

impl Drop for UiLane {
    fn drop(&mut self) {
        self.close();
    }
}

/// 执行单元：一次取一个任务跑完，等待方已经放弃的结果只记日志。
fn run_worker(
    plugin_id: &str,
    shared: &LaneShared,
    mut backend: UiBackend,
    max_response_bytes: usize,
) {
    let mut state = shared.lock();
    loop {
        if state.closed {
            return;
        }
        let Some(job) = state.queue.pop_front() else {
            state = shared
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
            continue;
        };
        drop(state);
        let started = Instant::now();
        let result = backend
            .call(&job.method, job.payload)
            .and_then(|value| limit_response(value, max_response_bytes));
        state = shared.lock();
        if state.abandoned.remove(&job.id) {
            crate::app_log!(
                "warn",
                "plugin.runtime",
                "uiLateResult",
                "界面调用超时或取消以后插件才返回，结果已丢弃。",
                serde_json::json!({
                    "pluginId": plugin_id,
                    "method": job.method,
                    "elapsedMs": started.elapsed().as_millis() as u64,
                    "succeeded": result.is_ok(),
                })
            );
        } else {
            state.results.insert(job.id, result);
        }
        shared.changed.notify_all();
    }
}

/// 进程插件在读取时已经限过一次，这里再按输出本身的大小统一检查，进程内插件也走这里。
fn limit_response(value: Value, limit: usize) -> Result<Value, PluginCallError> {
    let size = serde_json::to_vec(&value).map_or(usize::MAX, |bytes| bytes.len());
    if size > limit {
        return Err(PluginCallError::new(
            RESPONSE_TOO_LARGE,
            format!("插件响应 {size} 字节，上限 {limit} 字节"),
        ));
    }
    Ok(value)
}

#[cfg(test)]
#[path = "ui_lane_tests.rs"]
mod tests;
