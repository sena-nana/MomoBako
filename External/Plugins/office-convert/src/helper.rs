//! 辅助进程：启动、问答、关闭。
//!
//! 插件在宿主进程里常驻，辅助进程也跟着常驻，省掉每次转换都启动 LibreOffice 的时间。两边只用标准输入输出说话，
//! 不经过端口。插件被重新加载时旧的那份来不及收尾，所以每次启动都在 `lease` 文件里换一个编号，旧的辅助进程看到
//! 编号变了就自己退出。

use std::io::{self, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout};
use std::sync::{mpsc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Instant;

use office_convert_helper::{read_line, HelperReply, HelperRequest, Line};

use super::*;

/// 查状态、关闭这类请求的时限。
const HELPER_SHORT_LIMIT: Duration = Duration::from_secs(8);
/// 辅助进程自己到时间会停下并说明原因，比它多等一会儿。
const HELPER_ANSWER_MARGIN: Duration = Duration::from_millis(1500);

/// 正在用的辅助进程，同一时刻最多一个。
static HELPER: Mutex<Option<HelperProcess>> = Mutex::new(None);

pub(super) struct HelperProcess {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    /// 用哪份 LibreOffice、数据放在哪；换了就重新启动。
    executable_path: PathBuf,
    data_dir: PathBuf,
}

/// 辅助进程的现状。
#[derive(Debug, Default)]
pub(super) struct HelperRuntimeStatus {
    /// 正在转换别的文档，这时没有别的现状可问。
    pub(super) busy: bool,
    pub(super) pid: Option<u32>,
    /// 没有启动，或者没有回答时为空。
    pub(super) health: Option<HelperReply>,
}

fn current_helper() -> MutexGuard<'static, Option<HelperProcess>> {
    HELPER.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 等到 `deadline` 为止。前一次转换还没完时返回空。
fn helper_before(deadline: Instant) -> Option<MutexGuard<'static, Option<HelperProcess>>> {
    loop {
        match HELPER.try_lock() {
            Ok(current) => return Some(current),
            Err(TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) if Instant::now() >= deadline => return None,
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

impl HelperProcess {
    fn start(
        runtime: &RuntimeContext,
        helper_binary: &Path,
        executable_path: &Path,
    ) -> Result<Self, String> {
        let data_dir = libreoffice_helper_dir(runtime);
        let output_root = office_temp_dir(runtime);
        fs::create_dir_all(&data_dir).map_err(io_error)?;
        fs::create_dir_all(&output_root).map_err(io_error)?;
        let lease = format!(
            "{}-{}",
            std::process::id(),
            OffsetDateTime::now_utc().unix_timestamp_nanos()
        );
        fs::write(data_dir.join("lease"), &lease).map_err(io_error)?;
        let mut child = with_no_window(
            Command::new(helper_binary)
                .arg("--soffice-path")
                .arg(executable_path)
                .arg("--data-dir")
                .arg(&data_dir)
                .arg("--output-root")
                .arg(&output_root)
                .arg("--lease")
                .arg(&lease)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null()),
        )
        .spawn()
        .map_err(|error| format!("Office 转换辅助进程启动失败：{error}"))?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Office 转换辅助进程没有标准输入输出。".to_string());
        };
        Ok(Self {
            child,
            input,
            output: BufReader::new(output),
            executable_path: executable_path.to_path_buf(),
            data_dir,
        })
    }

    fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// 发一条请求并等回答。出错以后这个进程不能再用：可能有一半的回答还在路上。
    ///
    /// 读写放在另一个线程，到时间就结束辅助进程，管道随之断开，线程一定会回来；返回前等它完全退出，因为插件的库
    /// 可能随后被卸载。
    fn ask(&mut self, request: &HelperRequest, limit: Duration) -> Result<HelperReply, String> {
        let mut line = serde_json::to_vec(request).map_err(|error| error.to_string())?;
        line.push(b'\n');
        let Self {
            child,
            input,
            output,
            ..
        } = self;
        thread::scope(|scope| {
            let (sender, receiver) = mpsc::channel();
            let exchange = thread::Builder::new()
                .name("office-helper-call".to_string())
                .spawn_scoped(scope, move || {
                    let _ = sender.send(exchange(input, output, &line));
                })
                .map_err(|error| format!("Office 转换辅助进程的线程起不来：{error}"))?;
            let answer = receiver.recv_timeout(limit).unwrap_or_else(|_| {
                let _ = child.kill();
                Err(format!(
                    "Office 转换辅助进程超过 {} 秒没有回答。",
                    limit.as_secs()
                ))
            });
            let _ = exchange.join();
            answer
        })
    }
}

impl Drop for HelperProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn exchange(
    input: &mut ChildStdin,
    output: &mut BufReader<ChildStdout>,
    line: &[u8],
) -> Result<HelperReply, String> {
    let broken = |error: io::Error| format!("Office 转换辅助进程断开了：{error}");
    input.write_all(line).map_err(broken)?;
    input.flush().map_err(broken)?;
    match read_line(output).map_err(broken)? {
        Some(Line::Text(text)) => serde_json::from_str(&text)
            .map_err(|error| format!("Office 转换辅助进程的回答看不懂：{error}")),
        Some(Line::TooLong) => Err("Office 转换辅助进程的回答太长。".to_string()),
        None => Err("Office 转换辅助进程自己退出了。".to_string()),
    }
}

/// 让辅助进程转换一份文档，返回走的是哪条路。没有启动就先启动。
pub(super) fn helper_convert(
    runtime: &RuntimeContext,
    helper_binary: &Path,
    executable_path: &Path,
    source: &SourceFile,
    output_dir: &Path,
    limit: Duration,
) -> Result<(u32, Option<String>), String> {
    let deadline = Instant::now() + limit;
    // 轮到自己时总要剩下一段够用的时间，不然会把好好的辅助进程当成没回答结束掉。
    let mut current = helper_before(deadline.checked_sub(HELPER_SHORT_LIMIT).unwrap_or(deadline))
        .ok_or("前面的文档还在转换，过一会儿再试。")?;
    let data_dir = libreoffice_helper_dir(runtime);
    let usable = current.as_mut().is_some_and(|helper| {
        helper.executable_path == executable_path
            && helper.data_dir == data_dir
            && helper.is_running()
    });
    if !usable {
        *current = None;
        *current = Some(HelperProcess::start(
            runtime,
            helper_binary,
            executable_path,
        )?);
    }
    let helper = current.as_mut().ok_or("Office 转换辅助进程没有启动。")?;
    // 辅助进程可能要先等上一个退出，给转换留的时间里要扣掉两边的余量。
    let left = deadline.saturating_duration_since(Instant::now());
    let limit_ms = left.saturating_sub(HELPER_ANSWER_MARGIN).as_millis();
    let pid = helper.child.id();
    let answer = helper.ask(
        &HelperRequest::Convert {
            source_path: source.path.clone(),
            source_root: source.root.clone(),
            output_dir: output_dir.to_path_buf(),
            limit_ms: u64::try_from(limit_ms).unwrap_or(u64::MAX),
        },
        left,
    );
    match answer {
        Ok(reply) if reply.ok => Ok((pid, reply.conversion_mode)),
        Ok(reply) => Err(reply
            .error
            .unwrap_or_else(|| "Office 转换辅助进程没有写明原因。".to_string())),
        Err(error) => {
            *current = None;
            Err(error)
        }
    }
}

/// 看一眼现状，不启动辅助进程，也不等正在转换的。没有回答的结束掉，下次转换重新启动。
pub(super) fn helper_runtime_status(runtime: &RuntimeContext) -> HelperRuntimeStatus {
    let Some(mut current) = helper_before(Instant::now()) else {
        return HelperRuntimeStatus {
            busy: true,
            ..HelperRuntimeStatus::default()
        };
    };
    if !current.as_mut().is_some_and(HelperProcess::is_running) {
        *current = None;
    }
    let Some(helper) = current.as_mut() else {
        return HelperRuntimeStatus::default();
    };
    let pid = helper.child.id();
    match helper.ask(&HelperRequest::Health, HELPER_SHORT_LIMIT) {
        Ok(reply) => HelperRuntimeStatus {
            busy: false,
            pid: Some(pid),
            health: Some(reply),
        },
        Err(error) => {
            *current = None;
            write_runtime_warning(
                runtime,
                "daemonHealthFailed",
                "Office 转换辅助进程没有回答，已经结束。",
                serde_json::json!({ "pid": pid, "error": error }),
            );
            HelperRuntimeStatus::default()
        }
    }
}

/// 关闭辅助进程，后台的 LibreOffice 随它结束。返回它的进程号；本来就没有时为空。
pub(super) fn helper_shutdown(runtime: &RuntimeContext) -> Option<u32> {
    let mut helper = current_helper().take()?;
    if !helper.is_running() {
        return None;
    }
    let pid = helper.child.id();
    if let Err(error) = helper.ask(&HelperRequest::Shutdown, HELPER_SHORT_LIMIT) {
        write_runtime_warning(
            runtime,
            "daemonShutdownRequestFailed",
            "Office 转换辅助进程没有正常关闭，已经直接结束。",
            serde_json::json!({ "pid": pid, "error": error }),
        );
    }
    Some(pid)
}
