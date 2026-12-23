//! 进程插件：逐行 JSON 协议、单次调用的硬时限，以及退出后的重新拉起。
//!
//! 一个 [`ProcessSupervisor`] 管一个进程，调用排队执行。进程失效时正在执行的调用返回原因，当时在排队的
//! 调用按「没有发出去」返回，之后来的调用才重新拉起进程。宿主从不重放调用，因为插件可能已经做了一部分。

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::Value;

use super::restart::{RestartPolicy, RestartTracker};
use crate::services::child_process;
use crate::services::plugin_error::{
    PluginCallError, PLUGIN_CALL_FAILED, PLUGIN_UNAVAILABLE, PROCESS_EXITED,
    PROCESS_INVALID_RESPONSE, PROCESS_QUEUE_ABORTED, PROCESS_TIMEOUT, PROCESS_UNAVAILABLE,
    RESPONSE_TOO_LARGE,
};

/// 单次调用的硬时限，超过就结束进程。
const PROCESS_CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// 启动一个插件进程需要的全部输入，重启时原样再用。
#[derive(Clone)]
pub(super) struct ProcessLaunch {
    pub(super) plugin_id: String,
    /// 用途：`main` 或 `ui`，只用来区分日志。
    pub(super) lane: &'static str,
    pub(super) executable: PathBuf,
    pub(super) runtime_dir: PathBuf,
    /// 每次调用都带给插件的 `runtime` 信封。
    pub(super) runtime: Value,
}

#[derive(Clone)]
pub(super) struct ProcessPolicy {
    pub(super) call_timeout: Duration,
    pub(super) restart: RestartPolicy,
    /// 一行响应的字节上限；不设表示不限。
    pub(super) max_response_bytes: Option<usize>,
}

impl Default for ProcessPolicy {
    fn default() -> Self {
        Self {
            call_timeout: PROCESS_CALL_TIMEOUT,
            restart: RestartPolicy::default(),
            max_response_bytes: None,
        }
    }
}

/// 一个会自动重启的插件进程。
pub(super) struct ProcessSupervisor {
    launch: ProcessLaunch,
    policy: ProcessPolicy,
    state: Mutex<SupervisorState>,
    /// 协议一次只跑一个调用，后来的在这把锁上排队。
    call_lock: Mutex<()>,
    /// 每次有调用因进程失效而失败就加一，排队的调用靠它判断自己是不是在失效以前排进来的。
    epoch: AtomicU64,
    closed: AtomicBool,
}

struct SupervisorState {
    connection: Option<Arc<ProcessConnection>>,
    tracker: RestartTracker,
}

struct ProcessConnection {
    /// 写入交给单独的线程：插件不读标准输入时不会卡住调用方，硬时限照样有效。
    requests: Sender<Vec<u8>>,
    responses: Mutex<Receiver<ResponseLine>>,
    child: Mutex<Child>,
}

/// 读到的一行响应。
#[derive(Debug, PartialEq, Eq)]
enum ResponseLine {
    Text(String),
    TooLarge,
    Unreadable(String),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProcessPluginResponse {
    id: u64,
    ok: bool,
    output: Option<Value>,
    error: Option<String>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ProcessSupervisor {
    pub(super) fn new(launch: ProcessLaunch, policy: ProcessPolicy) -> Self {
        Self {
            state: Mutex::new(SupervisorState {
                connection: None,
                tracker: RestartTracker::new(policy.restart.clone()),
            }),
            launch,
            policy,
            call_lock: Mutex::new(()),
            epoch: AtomicU64::new(0),
            closed: AtomicBool::new(false),
        }
    }

    /// 加载插件时先启动一次，启动不了就让整个加载失败。
    pub(super) fn start(&self) -> Result<(), String> {
        let connection = ProcessConnection::spawn(&self.launch, self.policy.max_response_bytes)?;
        lock(&self.state).connection = Some(Arc::new(connection));
        Ok(())
    }

    /// 执行一次调用。进程不在时先拉起；退避期内、放弃重启以后或排队期间进程失效都直接返回原因。
    pub(super) fn call(
        &self,
        request_id: u64,
        method: &str,
        payload: Value,
    ) -> Result<Value, PluginCallError> {
        let queued_at = self.epoch.load(Ordering::Acquire);
        let _turn = lock(&self.call_lock);
        if self.epoch.load(Ordering::Acquire) != queued_at {
            return Err(PluginCallError::new(
                PROCESS_QUEUE_ABORTED,
                "排队期间插件进程失效，这次调用没有发出去，可以重试",
            ));
        }
        let connection = self.live_connection()?;
        let request = serde_json::json!({
            "id": request_id,
            "method": method,
            "payload": payload,
            "runtime": self.launch.runtime,
        });
        let mut line = serde_json::to_vec(&request).map_err(|error| {
            PluginCallError::new(PLUGIN_CALL_FAILED, format!("插件请求编码失败：{error}"))
        })?;
        line.push(b'\n');
        // 写线程只在管道断开后退出，这时读端也会很快断开，原因由下面统一给出。
        let _ = connection.requests.send(line);
        let response = lock(&connection.responses).recv_timeout(self.policy.call_timeout);
        let text = match response {
            Ok(ResponseLine::Text(text)) => text,
            Ok(ResponseLine::TooLarge) => {
                return Err(PluginCallError::new(
                    RESPONSE_TOO_LARGE,
                    format!(
                        "插件响应超过 {} 字节",
                        self.policy.max_response_bytes.unwrap_or_default()
                    ),
                ));
            }
            Ok(ResponseLine::Unreadable(error)) => {
                // 真正的响应可能还在管道里，留着这个进程会让下一次调用读到它。
                let reason = format!("插件响应读不出来：{error}");
                return Err(self.fail(&connection, PROCESS_INVALID_RESPONSE, reason));
            }
            Err(RecvTimeoutError::Timeout) => {
                let reason = format!(
                    "调用 {method} 超过 {} 毫秒，进程已结束",
                    self.policy.call_timeout.as_millis()
                );
                return Err(self.fail(&connection, PROCESS_TIMEOUT, reason));
            }
            Err(RecvTimeoutError::Disconnected) => {
                let reason = format!(
                    "执行 {method} 时进程退出（{}），操作可能只完成了一部分",
                    connection.finish()
                );
                return Err(self.fail(&connection, PROCESS_EXITED, reason));
            }
        };
        let response = serde_json::from_str::<ProcessPluginResponse>(&text).map_err(|error| {
            let reason = format!("插件响应不是合法的 JSON 响应：{error}");
            self.fail(&connection, PROCESS_INVALID_RESPONSE, reason)
        })?;
        if response.id != request_id {
            // 编号对不上说明一问一答已经错位，留着这个进程后面的响应也不可信。
            let reason = format!("响应编号对不上：应为 {request_id}，实为 {}", response.id);
            return Err(self.fail(&connection, PROCESS_INVALID_RESPONSE, reason));
        }
        if response.ok {
            Ok(response.output.unwrap_or(Value::Null))
        } else {
            Err(PluginCallError::new(
                PLUGIN_CALL_FAILED,
                response
                    .error
                    .unwrap_or_else(|| "插件没有写明失败原因".to_string()),
            ))
        }
    }

    /// 放弃重启以后的原因；还能重启时为空。
    pub(super) fn unavailable_error(&self) -> Option<PluginCallError> {
        let state = lock(&self.state);
        let reason = state.tracker.given_up()?;
        Some(PluginCallError::new(PROCESS_UNAVAILABLE, reason))
    }

    /// 关闭并结束进程，之后不再拉起。
    pub(super) fn terminate(&self) {
        self.closed.store(true, Ordering::Release);
        if let Some(connection) = lock(&self.state).connection.take() {
            connection.kill();
        }
    }

    /// 现在能不能接调用：进程还在，或者按退避规则可以拉起。只检查，不启动进程。
    pub(super) fn ready(&self) -> Result<(), PluginCallError> {
        self.current_connection(&mut lock(&self.state)).map(|_| ())
    }

    /// 还能用的连接；没有连接但可以拉起时为空。空闲时自己退出的进程在这里发现并记一次失败。
    fn current_connection(
        &self,
        state: &mut SupervisorState,
    ) -> Result<Option<Arc<ProcessConnection>>, PluginCallError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(PluginCallError::new(
                PLUGIN_UNAVAILABLE,
                format!("插件正在重新加载：{}", self.launch.plugin_id),
            ));
        }
        if let Some(connection) = state.connection.clone() {
            let Some(status) = connection.exit_status() else {
                return Ok(Some(connection));
            };
            state.connection = None;
            self.record_failure(&mut state.tracker, &format!("进程在空闲时退出（{status}）"));
        }
        state.tracker.check(Instant::now())?;
        Ok(None)
    }

    /// 取可用的连接，需要时按退避规则重新拉起。
    fn live_connection(&self) -> Result<Arc<ProcessConnection>, PluginCallError> {
        let mut state = lock(&self.state);
        if let Some(connection) = self.current_connection(&mut state)? {
            return Ok(connection);
        }
        let connection =
            match ProcessConnection::spawn(&self.launch, self.policy.max_response_bytes) {
                Ok(connection) => Arc::new(connection),
                Err(error) => {
                    self.record_failure(&mut state.tracker, &error);
                    return Err(PluginCallError::new(PROCESS_UNAVAILABLE, error));
                }
            };
        if state.tracker.failure_count() > 0 {
            crate::app_log!(
                "info",
                "plugin.runtime",
                "processRestarted",
                "插件进程已重新启动。",
                serde_json::json!({
                    "pluginId": self.launch.plugin_id,
                    "lane": self.launch.lane,
                    "failures": state.tracker.failure_count(),
                    "lastReason": state.tracker.last_reason(),
                })
            );
        }
        state.connection = Some(connection.clone());
        Ok(connection)
    }

    /// 调用途中进程失效：结束进程、记一次失败，并让已经在排队的调用全部返回。
    fn fail(&self, connection: &ProcessConnection, code: &str, reason: String) -> PluginCallError {
        self.epoch.fetch_add(1, Ordering::AcqRel);
        connection.kill();
        let mut state = lock(&self.state);
        state.connection = None;
        // 重载时宿主主动结束的不算插件失败。
        if !self.closed.load(Ordering::Acquire) {
            self.record_failure(&mut state.tracker, &reason);
        }
        PluginCallError::new(code, reason)
    }

    fn record_failure(&self, tracker: &mut RestartTracker, reason: &str) {
        let gave_up = tracker.record_failure(reason, Instant::now());
        let context = serde_json::json!({
            "pluginId": self.launch.plugin_id,
            "lane": self.launch.lane,
            "failures": tracker.failure_count(),
            "reason": reason,
        });
        crate::app_log!(
            "error",
            "plugin.runtime",
            "processExited",
            "插件进程失效。",
            context.clone()
        );
        if gave_up {
            crate::app_log!(
                "error",
                "plugin.runtime",
                "processRestartLimit",
                "插件进程失败次数过多，不再重启，插件标为不可用。",
                context
            );
        }
    }
}

impl Drop for ProcessSupervisor {
    fn drop(&mut self) {
        self.terminate();
    }
}

impl ProcessConnection {
    fn spawn(launch: &ProcessLaunch, max_line: Option<usize>) -> Result<Self, String> {
        let plugin_id = &launch.plugin_id;
        ensure_executable(launch)?;
        let mut child = child_process::command(&launch.executable)
            .current_dir(&launch.runtime_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| format!("插件进程启动失败：{plugin_id}：{error}"))?;
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("插件进程没有标准输入输出：{plugin_id}"));
        };
        let (requests, request_rx) = mpsc::channel::<Vec<u8>>();
        let (response_tx, responses) = mpsc::channel();
        let connection = Self {
            requests,
            responses: Mutex::new(responses),
            child: Mutex::new(child),
        };
        // 线程起不来时 `connection` 随返回一起释放，进程由 Drop 结束。
        thread::Builder::new()
            .name(format!("momo-plugin-in-{plugin_id}"))
            .spawn(move || {
                for line in request_rx {
                    if stdin.write_all(&line).and_then(|()| stdin.flush()).is_err() {
                        break;
                    }
                }
            })
            .map_err(|error| format!("插件写线程启动失败：{plugin_id}：{error}"))?;
        thread::Builder::new()
            .name(format!("momo-plugin-out-{plugin_id}"))
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                while let Some(line) = read_response_line(&mut reader, max_line) {
                    if response_tx.send(line).is_err() {
                        break;
                    }
                }
            })
            .map_err(|error| format!("插件读线程启动失败：{plugin_id}：{error}"))?;
        Ok(connection)
    }

    /// 进程已经退出时返回退出状态。
    fn exit_status(&self) -> Option<String> {
        match lock(&self.child).try_wait() {
            Ok(status) => status.map(|status| status.to_string()),
            Err(error) => Some(format!("状态读不出来：{error}")),
        }
    }

    /// 输出已经断开时确认进程结束，返回退出状态。只关了输出、还活着的进程没法再用，一并结束。
    fn finish(&self) -> String {
        for _ in 0..20 {
            if let Some(status) = self.exit_status() {
                return status;
            }
            thread::sleep(Duration::from_millis(5));
        }
        self.kill();
        "关闭了标准输出".to_string()
    }

    fn kill(&self) {
        let mut child = lock(&self.child);
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Drop for ProcessConnection {
    fn drop(&mut self) {
        self.kill();
    }
}

/// 读一行响应。超过上限的部分边读边丢，不进内存；读到行尾后这条连接还能继续用。
fn read_response_line(reader: &mut impl BufRead, limit: Option<usize>) -> Option<ResponseLine> {
    let limit = limit.unwrap_or(usize::MAX);
    let mut line = Vec::new();
    let mut length = 0_usize;
    loop {
        let chunk = match reader.fill_buf() {
            Ok(chunk) => chunk,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        let end = chunk.iter().position(|byte| *byte == b'\n');
        let taken = end.unwrap_or(chunk.len());
        if chunk.is_empty() && length == 0 {
            return None;
        }
        length = length.saturating_add(taken);
        if length <= limit {
            line.extend_from_slice(&chunk[..taken]);
        } else {
            line = Vec::new();
        }
        let finished = end.is_some() || chunk.is_empty();
        reader.consume(taken + usize::from(end.is_some()));
        if finished {
            break;
        }
    }
    if length > limit {
        return Some(ResponseLine::TooLarge);
    }
    Some(match String::from_utf8(line) {
        Ok(text) => ResponseLine::Text(text),
        Err(error) => ResponseLine::Unreadable(error.to_string()),
    })
}

/// 从包里解出来的文件没有执行位，类 Unix 系统上启动前补上。
#[cfg(unix)]
fn ensure_executable(launch: &ProcessLaunch) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let failed = |error| format!("插件进程文件不可执行：{}：{error}", launch.plugin_id);
    let mut permissions = std::fs::metadata(&launch.executable)
        .map_err(failed)?
        .permissions();
    if permissions.mode() & 0o100 == 0 {
        permissions.set_mode(permissions.mode() | 0o700);
        std::fs::set_permissions(&launch.executable, permissions).map_err(failed)?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn ensure_executable(_launch: &ProcessLaunch) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
#[path = "process_tests.rs"]
mod tests;
