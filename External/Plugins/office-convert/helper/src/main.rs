//! Office 转换的辅助进程：托管后台的 LibreOffice，一行请求一行回答。
//!
//! 由插件启动，请求从标准输入来，回答写到标准输出，不监听端口。下面几种情况它自己退出，后台的 LibreOffice 随它
//! 一起结束：插件关掉管道（包括插件所在的程序崩溃）、另一个辅助进程接手（`lease` 文件换了内容）、十分钟没有请求。

use std::env;
use std::fs::{self, File, TryLockError};
use std::io::{self, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use office_convert_helper::{paths, read_line, run, HelperReply, HelperRequest, Line};

mod office;

use office::{Job, Office};

/// 没有请求时每隔这么久看一眼要不要退出。
const WATCH_INTERVAL: Duration = Duration::from_secs(1);
/// 这么久没有请求就退出。
const IDLE_LIMIT: Duration = Duration::from_secs(10 * 60);
/// 等上一个辅助进程让出来的最长时间。
const LOCK_LIMIT: Duration = Duration::from_secs(5);

/// 一行请求和它到达的时刻。转换的时限从到达算起，等上一个辅助进程让位也算在里面。
type Request = (Instant, Line);

struct Args {
    soffice: PathBuf,
    /// 插件给辅助进程的目录：锁、接手记录、脚本和 LibreOffice 的用户配置。
    data_dir: PathBuf,
    /// PDF 只能写在它的子目录里。
    output_root: PathBuf,
    /// 这次启动的编号，和 `data_dir/lease` 里的一致才继续服务。
    lease: String,
}

fn main() -> Result<(), String> {
    let args = parse_args(env::args().skip(1))?;
    let cancel = Arc::new(AtomicBool::new(false));
    let requests = watch_input(cancel.clone())?;
    let _lock = match prepare(&args) {
        Ok(lock) => lock,
        Err(error) => {
            // 插件在等第一条请求的回答，把原因告诉它再退出。
            if requests.recv().is_ok() {
                reply(&HelperReply::failed(&error))?;
            }
            return Err(error);
        }
    };
    let office = Office::new(
        args.soffice.clone(),
        args.data_dir.clone(),
        &args.lease,
        cancel,
    );
    serve(&args, office, &requests)
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let (mut soffice, mut data_dir, mut output_root, mut lease) = (None, None, None, None);
    while let Some(name) = args.next() {
        let slot = match name.as_str() {
            "--soffice-path" => &mut soffice,
            "--data-dir" => &mut data_dir,
            "--output-root" => &mut output_root,
            "--lease" => &mut lease,
            other => return Err(format!("不认识的参数：{other}")),
        };
        *slot = args.next();
    }
    let need = |value: Option<String>, name: &str| value.ok_or(format!("缺少参数：{name}"));
    Ok(Args {
        soffice: need(soffice, "--soffice-path")?.into(),
        data_dir: need(data_dir, "--data-dir")?.into(),
        output_root: need(output_root, "--output-root")?.into(),
        lease: need(lease, "--lease")?,
    })
}

/// 读标准输入的线程。插件关掉管道时让正在跑的转换停下，主循环随之结束。
fn watch_input(cancel: Arc<AtomicBool>) -> Result<Receiver<Request>, String> {
    let (sender, receiver) = mpsc::channel();
    thread::Builder::new()
        .name("office-helper-input".into())
        .spawn(move || {
            let mut input = BufReader::new(io::stdin());
            loop {
                match read_line(&mut input) {
                    Ok(Some(line)) => {
                        if sender.send((Instant::now(), line)).is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(error) => {
                        eprintln!("读不到请求：{error}");
                        break;
                    }
                }
            }
            cancel.store(true, Ordering::Relaxed);
        })
        .map_err(|error| format!("辅助进程的读线程起不来：{error}"))?;
    Ok(receiver)
}

/// 收住以后起的进程，再等上一个辅助进程退出：两个 LibreOffice 不能共用一份用户配置。
fn prepare(args: &Args) -> Result<File, String> {
    run::contain_self().map_err(|error| format!("辅助进程收不住 LibreOffice：{error}"))?;
    let path = args.data_dir.join("helper.lock");
    // 不清空：上一个还占着锁时，Windows 可能不让截短。
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|error| format!("辅助进程的锁打不开：{error}"))?;
    let deadline = Instant::now() + LOCK_LIMIT;
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(100));
            }
            Err(TryLockError::WouldBlock) => {
                return Err("上一个辅助进程还没有退出".into());
            }
            Err(TryLockError::Error(error)) => {
                return Err(format!("辅助进程的锁拿不到：{error}"));
            }
        }
    }
}

/// 一次处理一条请求，直到该退出。
fn serve(args: &Args, mut office: Office, requests: &Receiver<Request>) -> Result<(), String> {
    let mut last_request = Instant::now();
    loop {
        let (arrived, line) = match requests.recv_timeout(WATCH_INTERVAL) {
            Ok(request) => request,
            Err(RecvTimeoutError::Timeout) => {
                if last_request.elapsed() >= IDLE_LIMIT || !holds_lease(args) {
                    return Ok(());
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        let request = match line {
            Line::Text(text) => serde_json::from_str::<HelperRequest>(&text)
                .map_err(|error| format!("请求看不懂：{error}")),
            Line::TooLong => Err("请求太长".to_string()),
        };
        let stop = matches!(request, Ok(HelperRequest::Shutdown));
        reply(&match request {
            Ok(HelperRequest::Health) => office.health(),
            Ok(HelperRequest::Shutdown) => HelperReply {
                ok: true,
                ..HelperReply::default()
            },
            Ok(HelperRequest::Convert {
                source_path,
                source_root,
                output_dir,
                limit_ms,
            }) => convert(
                args,
                &mut office,
                &source_path,
                &source_root,
                &output_dir,
                Duration::from_millis(limit_ms).saturating_sub(arrived.elapsed()),
            )
            .unwrap_or_else(HelperReply::failed),
            Err(error) => HelperReply::failed(error),
        })?;
        if stop {
            return Ok(());
        }
        last_request = Instant::now();
    }
}

fn convert(
    args: &Args,
    office: &mut Office,
    source: &Path,
    source_root: &Path,
    output_dir: &Path,
    limit: Duration,
) -> Result<HelperReply, String> {
    if limit.is_zero() {
        return Err("上一个辅助进程让位太慢，这次转换没有时间了，过一会儿再试".into());
    }
    paths::check_source(source, source_root)?;
    let target = paths::check_output(output_dir, &args.output_root, source)?;
    let mode = office.convert(&Job {
        source,
        output_dir,
        target: &target,
        limit,
    })?;
    Ok(HelperReply {
        ok: true,
        conversion_mode: Some(mode.into()),
        ..HelperReply::default()
    })
}

/// 接手记录还是自己的编号。读不到时当作还是自己的，下次再看。
fn holds_lease(args: &Args) -> bool {
    fs::read_to_string(args.data_dir.join("lease"))
        .map_or(true, |current| current.trim() == args.lease)
}

fn reply(reply: &HelperReply) -> Result<(), String> {
    let mut line = serde_json::to_vec(reply).map_err(|error| error.to_string())?;
    line.push(b'\n');
    let mut output = io::stdout().lock();
    output
        .write_all(&line)
        .and_then(|()| output.flush())
        .map_err(|error| format!("回答写不出去：{error}"))
}
