//! 抢服务权和端口、接连接。哪一步坏了都放掉端口和服务锁，隔几秒重新来，直到门面放掉。

use super::{http, log, Serving, Shared, LOOPBACK_HOST};
use std::fs::File;
use std::io;
use std::net::TcpListener;
use std::ops::RangeInclusive;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::sync::{watch, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio::time::{interval, sleep, sleep_until};

const SERVE_LOCK_FILE: &str = "external-api.lock";
/// 没抢到服务权或端口时隔多久再试。
pub(super) const RETRY: Duration = Duration::from_secs(3);
/// 多久看一次码有没有过期。
const TICK: Duration = Duration::from_millis(500);
/// 同时最多伺候几条连接。满了以后新的排队，不丢。
pub(super) const MAX_CONNECTIONS: usize = 64;
/// 接连接出错以后歇多久，连着出错就翻倍。
const ACCEPT_REST: Duration = Duration::from_millis(if cfg!(test) { 5 } else { 50 });
/// 连着出错这么多次就当监听坏了，前后大约六秒。
pub(super) const ACCEPT_FAULTS: u32 = 8;

/// 听着的端口。服务锁跟着它，放掉时松开。
struct Listening {
    listener: TcpListener,
    port: u16,
    _claim: File,
}

/// 先抢一次服务权和端口，再起服务线程：正常启动时，返回以后端口就已经定了。线程起不来时放掉它们，返回 `false`。
pub(super) fn spawn(shared: Arc<Shared>, ports: RangeInclusive<u16>) -> bool {
    let mut claimer = Claimer {
        shared: shared.clone(),
        ports,
        reported: None,
        cleared: false,
    };
    let first = claimer.claim();
    let gone = shared.gone.clone();
    let started = start_thread(&shared, move || run(claimer, first, gone));
    if let Err(error) = &started {
        shared.set_serving(Serving::Unavailable);
        log(
            "threadNotStarted",
            "外部接口的线程起不来，外部程序暂时连不上，过一会儿再试。",
            serde_json::json!({ "error": error.to_string() }),
        );
    }
    started.is_ok()
}

fn start_thread(shared: &Shared, work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    #[cfg(test)]
    if shared
        .thread_faults
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |left| {
            left.checked_sub(1)
        })
        .is_ok()
    {
        return Err(io::Error::other("injected"));
    }
    #[cfg(not(test))]
    let _ = shared;
    thread::Builder::new()
        .name("external-api".to_string())
        .spawn(work)
        .map(drop)
}

/// 服务线程。异步环境起不来或者里面崩了，歇一会儿整个重来。
fn run(mut claimer: Claimer, mut first: Option<Listening>, mut gone: watch::Receiver<()>) {
    loop {
        let listening = first.take();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .thread_name("external-api-work")
            // 每条连接最多占一个，另留一个看配对码。
            .max_blocking_threads(MAX_CONNECTIONS + 1)
            .build();
        let error = match runtime {
            Ok(runtime) => {
                let served = catch_unwind(AssertUnwindSafe(|| {
                    runtime.block_on(supervise(&mut claimer, listening, &mut gone));
                }));
                // 不等还在下载的，不然退出和重来都会被它拖住。
                runtime.shutdown_background();
                if served.is_ok() {
                    return;
                }
                "panicked".to_string()
            }
            Err(error) => {
                drop(listening);
                error.to_string()
            }
        };
        claimer.shared.set_serving(Serving::Unavailable);
        log(
            "serviceRestarting",
            "外部接口的服务出错停下了，马上重新开始。",
            serde_json::json!({ "error": error }),
        );
        thread::sleep(RETRY);
        if gone.has_changed().is_err() {
            return;
        }
    }
}

/// 听上了就服务，没听上或者监听坏了就隔一会儿再抢。门面放掉时返回。
///
/// 同一个服务目录只有一个进程听端口，文件锁随进程退出自动松开，别的进程接着上。
async fn supervise(
    claimer: &mut Claimer,
    mut listening: Option<Listening>,
    gone: &mut watch::Receiver<()>,
) {
    let shared = claimer.shared.clone();
    loop {
        if let Some(on) = listening.take() {
            tokio::select! {
                _ = gone.changed() => return,
                error = serve(&shared, on) => log(
                    "listenerBroken",
                    "外部接口接不了连接，放掉端口重新来。",
                    serde_json::json!({ "error": error.to_string() }),
                ),
            }
            shared.set_serving(Serving::Unavailable);
        }
        tokio::select! {
            _ = gone.changed() => return,
            () = rest(&shared) => {}
        }
        listening = claimer.claim();
    }
}

async fn rest(shared: &Arc<Shared>) {
    let started = Instant::now();
    while started.elapsed() < RETRY {
        sleep(TICK).await;
        watch_code(shared).await;
    }
}

/// 抢服务权和端口，记着上次为什么没抢到，同一个原因只记一次日志。
struct Claimer {
    shared: Arc<Shared>,
    ports: RangeInclusive<u16>,
    reported: Option<String>,
    /// 旧版本留下的下载清过了。
    cleared: bool,
}

impl Claimer {
    fn claim(&mut self) -> Option<Listening> {
        let claimed = claim(&self.shared, &self.ports);
        if matches!(claimed, Ok(Some(_))) && !self.cleared {
            // 只在头一次抢到时清：以后重抢，自己可能还有下载没停。
            self.cleared = true;
            if let Err(error) = self.shared.repository_state.clear_external_staging() {
                log(
                    "stagingNotCleared",
                    "以前没收完的下载清不掉。",
                    serde_json::json!({ "error": error }),
                );
            }
        }
        self.shared.set_serving(match &claimed {
            Ok(Some(Listening { port, .. })) => Serving::On {
                port: *port,
                since: Instant::now(),
            },
            Ok(None) => Serving::OtherInstance,
            Err(_) => Serving::Unavailable,
        });
        match claimed {
            Ok(listening) => {
                self.reported = None;
                listening
            }
            Err(error) => {
                if self.reported.as_ref() != Some(&error) {
                    log(
                        "listenFailed",
                        "外部接口暂时听不了端口，会接着试。",
                        serde_json::json!({ "error": error }),
                    );
                    self.reported = Some(error);
                }
                None
            }
        }
    }
}

/// 拿到服务权并听上第一个空着的端口；服务权在别的进程手里时返回 `None`。
fn claim(shared: &Shared, ports: &RangeInclusive<u16>) -> Result<Option<Listening>, String> {
    let claim = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(shared.root.join(SERVE_LOCK_FILE))
        .map_err(|error| format!("服务锁打不开：{error}"))?;
    match claim.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
        Err(std::fs::TryLockError::Error(error)) => return Err(format!("服务锁拿不到：{error}")),
    }
    let mut last = String::new();
    for port in ports.clone() {
        let bound = TcpListener::bind((LOOPBACK_HOST, port)).and_then(|listener| {
            listener.set_nonblocking(true)?;
            let port = listener.local_addr()?.port();
            Ok((listener, port))
        });
        match bound {
            Ok((listener, port)) => {
                return Ok(Some(Listening {
                    listener,
                    port,
                    _claim: claim,
                }));
            }
            Err(error) => last = error.to_string(),
        }
    }
    Err(format!(
        "端口 {}–{} 都用不了：{last}",
        ports.start(),
        ports.end()
    ))
}

/// 接连接，一条一个任务。只有监听坏了才返回；返回时没答完的连接一起断开。
async fn serve(shared: &Arc<Shared>, on: Listening) -> io::Error {
    let Listening {
        listener,
        port,
        _claim,
    } = on;
    let listener = match tokio::net::TcpListener::from_std(listener) {
        Ok(listener) => listener,
        Err(error) => return error,
    };
    let room = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let mut connections = JoinSet::new();
    let mut tick = interval(TICK);
    let mut faults = 0;
    let mut resume = tokio::time::Instant::now();
    loop {
        tokio::select! {
            _ = tick.tick() => watch_code(shared).await,
            Some(ended) = connections.join_next() => {
                if let Err(error) = ended {
                    log(
                        "connectionPanicked",
                        "外部接口的一条连接崩了，别的不受影响。",
                        serde_json::json!({ "error": error.to_string() }),
                    );
                }
            }
            accepted = accept(shared, &listener, &room, resume) => match accepted {
                Ok((stream, permit)) => {
                    faults = 0;
                    connections.spawn(http::connection(shared.clone(), port, stream, permit));
                }
                Err(error) => {
                    faults += 1;
                    if faults == ACCEPT_FAULTS {
                        return error;
                    }
                    if faults == 1 {
                        log(
                            "acceptFailed",
                            "外部接口接一条连接时出错，歇一下继续。",
                            serde_json::json!({ "error": error.to_string() }),
                        );
                    }
                    resume = tokio::time::Instant::now() + ACCEPT_REST * 2_u32.pow(faults - 1);
                }
            },
        }
    }
}

/// 等到有名额了再接一条。中途取消不会丢连接。
async fn accept(
    shared: &Shared,
    listener: &tokio::net::TcpListener,
    room: &Arc<Semaphore>,
    resume: tokio::time::Instant,
) -> io::Result<(TcpStream, OwnedSemaphorePermit)> {
    sleep_until(resume).await;
    let permit = room
        .clone()
        .acquire_owned()
        .await
        .map_err(io::Error::other)?;
    #[cfg(test)]
    if shared
        .accept_faults
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |left| {
            left.checked_sub(1)
        })
        .is_ok()
    {
        return Err(io::Error::other("injected"));
    }
    #[cfg(not(test))]
    let _ = shared;
    let (stream, _) = listener.accept().await?;
    Ok((stream, permit))
}

/// 这个进程出的码没了（用掉、过期）要让界面收起来。
async fn watch_code(shared: &Arc<Shared>) {
    if !shared.code_open.load(Ordering::Acquire) {
        return;
    }
    let shared = shared.clone();
    let watched = tokio::task::spawn_blocking(move || match shared.book.read() {
        Ok(book) if book.open_code().is_none() => {
            shared.code_open.store(false, Ordering::Release);
            shared.announce();
        }
        Ok(_) => {}
        Err(error) => log(
            "pairingCodeNotRead",
            "配对码的状态读不出来。",
            serde_json::json!({ "error": error }),
        ),
    });
    if let Err(error) = watched.await {
        log(
            "pairingCodeNotWatched",
            "看配对码的时候崩了。",
            serde_json::json!({ "error": error.to_string() }),
        );
    }
}
