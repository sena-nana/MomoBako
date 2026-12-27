//! 后台一直盯着的那个线程：听系统通知，决定什么时候看、看哪里。
//!
//! 刚打开时、规则改了、系统说通知丢了时整个看一遍；平时只看通知提到的地方，没有通知就睡到最近一件要做的事。
//! 程序退出时停下线程并等它走完，之后不会再碰服务目录和资源库。

use super::worker::{Look, Watching};
use super::*;
use notify::{event::AccessKind, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::BTreeSet,
    sync::{
        atomic::Ordering,
        mpsc::{channel, Receiver, RecvTimeoutError, Sender},
        PoisonError, Weak,
    },
    thread::JoinHandle,
    time::Instant,
};

/// 一口气来的一串通知等它们到齐，只看一遍。
const GATHER_NOTICES: Duration = Duration::from_millis(200);
/// 规则一条也没有时多久醒一次。有了会叫醒，这只是兜底。
const IDLE: Duration = Duration::from_secs(10 * 60);
/// 提到的地方太多时，整个看一遍更省事。
const PLACES_AT_MOST: usize = 4096;

/// 叫醒后台线程。
enum Wake {
    Everything,
    Places(Vec<PathBuf>),
    Stop,
}

/// 后台线程的把手。
pub(super) struct Listener {
    wake: Sender<Wake>,
    thread: JoinHandle<()>,
}

impl Watching {
    /// 规则或资源库变了，马上从头看一遍。
    pub(super) fn look_again(&self) {
        let listener = self.listener.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(listener) = listener.as_ref() {
            // 收的那头没了是程序正在退出。
            let _ = listener.wake.send(Wake::Everything);
        }
    }

    /// 停下后台线程，等它走完手上这一步。手上正在取的不收了，下次打开再收。
    pub(in super::super::super) fn stop(&self) {
        self.stopping.store(true, Ordering::Relaxed);
        let mut listener = self.listener.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(Listener { wake, thread }) = listener.take() else {
            return;
        };
        drop(listener);
        // 已经自己结束了的收不到，不要紧。
        let _ = wake.send(Wake::Stop);
        // 最后一个放下资源库运行时的可能就是它自己，不能等自己。
        if thread.thread().id() != std::thread::current().id() && thread.join().is_err() {
            log(
                "error",
                "watchThreadPanicked",
                "盯着文件夹的线程中途出错停了。",
                serde_json::json!({}),
            );
        }
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 在后台一直盯着，直到 [`Watching::stop`] 或者资源库运行时没了。
pub(crate) fn start_worker(
    state: &Arc<RepositoryState>,
    write_lock: Arc<Mutex<()>>,
) -> Result<(), String> {
    let (wake, woken) = channel();
    let notices = wake.clone();
    let watcher = notify::recommended_watcher(move |event| {
        if let Some(wake) = heard(event) {
            // 收的那头没了是程序正在退出。
            let _ = notices.send(wake);
        }
    })
    .map_err(|error| error.to_string())?;
    let weak = Arc::downgrade(state);
    let mut listener = state
        .watching
        .listener
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let thread = std::thread::Builder::new()
        .name("momobako-watch".to_string())
        .spawn(move || Ears::new(weak, write_lock, watcher).listen(&woken))
        .map_err(io_error)?;
    *listener = Some(Listener { wake, thread });
    Ok(())
}

/// 一条系统通知要不要醒。自己读文件也会引来「打开」「读过」这类通知，听了就停不下来。
fn heard(event: notify::Result<notify::Event>) -> Option<Wake> {
    let event = match event {
        Ok(event) if !event.need_rescan() => event,
        _ => return Some(Wake::Everything),
    };
    let matters = match event.kind {
        EventKind::Access(AccessKind::Close(mode)) => mode == notify::event::AccessMode::Write,
        EventKind::Access(_) => false,
        _ => true,
    };
    matters.then_some(Wake::Places(event.paths))
}

struct Ears {
    state: Weak<RepositoryState>,
    write_lock: Arc<Mutex<()>>,
    watcher: RecommendedWatcher,
    look: Look,
}

impl Ears {
    fn new(
        state: Weak<RepositoryState>,
        write_lock: Arc<Mutex<()>>,
        watcher: RecommendedWatcher,
    ) -> Self {
        let look = Look {
            everything: true,
            ..Look::default()
        };
        Self {
            state,
            write_lock,
            watcher,
            look,
        }
    }

    fn listen(mut self, woken: &Receiver<Wake>) {
        if let Some(state) = self.state.upgrade() {
            // 上次断在半路的，不管属于哪条规则、是不是 Eagle 那边的，先改回来。
            take_away::settle_left(&state, None);
        }
        while let Some(next) = self.look_once() {
            self.look.everything = false;
            self.look.paths.clear();
            let pause = next.map_or(IDLE, |next| next.saturating_duration_since(Instant::now()));
            let mut wake = match woken.recv_timeout(pause) {
                Ok(wake) => wake,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            if matches!(wake, Wake::Places(_)) {
                std::thread::sleep(GATHER_NOTICES);
            }
            loop {
                match wake {
                    Wake::Stop => return,
                    Wake::Everything => self.look.everything = true,
                    Wake::Places(paths) => self.look.paths.extend(paths),
                }
                match woken.try_recv() {
                    Ok(more) => wake = more,
                    Err(_) => break,
                }
            }
            if self.look.paths.len() > PLACES_AT_MOST {
                self.look.everything = true;
            }
        }
    }

    /// 看一遍，顺便让系统通知跟上规则里的文件夹。交回最晚什么时候再看；运行时没了时是空的。
    fn look_once(&mut self) -> Option<Option<Instant>> {
        let state = self.state.upgrade()?;
        let write_lock = &self.write_lock;
        let locked = |work: &mut dyn FnMut() -> Result<(), String>| {
            let _guard = write_lock
                .lock()
                .map_err(|_| "repository write lock poisoned".to_string())?;
            work()
        };
        let watching = &state.watching;
        match watching.pass(&state, &locked, Instant::now(), &self.look) {
            Ok(passed) => {
                self.follow(&passed.folders);
                Some(passed.next)
            }
            Err(error) => {
                log(
                    "error",
                    "watchPassFailed",
                    "盯着的文件夹这一轮没能看。",
                    serde_json::json!({ "error": error }),
                );
                Some(Some(Instant::now() + Duration::from_secs(60)))
            }
        }
    }

    /// 让系统通知正好盯着这些文件夹。
    fn follow(&mut self, folders: &BTreeSet<PathBuf>) {
        for gone in self.look.heard.difference(folders) {
            // 文件夹自己没了的，系统已经不盯了。
            let _ = self.watcher.unwatch(gone);
        }
        self.look
            .heard
            .retain(|folder| folders.contains(folder) && folder.is_dir());
        for folder in folders {
            if self.look.heard.contains(folder) || !folder.is_dir() || is_on_network(folder) {
                continue;
            }
            match self.watcher.watch(folder, RecursiveMode::Recursive) {
                Ok(()) => {
                    self.look.heard.insert(folder.clone());
                }
                Err(error) => log(
                    "warn",
                    "watchNoticeFailed",
                    "这个文件夹收不到系统通知，改成每分钟看一遍。",
                    serde_json::json!({ "error": error.to_string() }),
                ),
            }
        }
    }
}

/// 在网络盘上。Linux 对它也说能盯着，可是别的电脑放进来的一声不响，只能自己定时看。
#[cfg(target_os = "linux")]
fn is_on_network(folder: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    /// 依次是 NFS、SMB、SMB2、CIFS、FUSE（sshfs 之类）、9P、Ceph、AFS、Coda、VirtualBox 共享。
    const NETWORK: [u32; 10] = [
        0x6969,
        0x517b,
        0xfe53_4d42,
        0xff53_4d42,
        0x6573_5546,
        0x0102_1997,
        0x00c3_6400,
        0x5346_414f,
        0x7375_7245,
        0x786f_4256,
    ];
    let Ok(folder) = std::ffi::CString::new(folder.as_os_str().as_bytes()) else {
        return false;
    };
    let mut found = std::mem::MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: 路径以零结尾，`found` 够大，成功以后才读它。
    let kind = unsafe {
        if libc::statfs(folder.as_ptr(), found.as_mut_ptr()) != 0 {
            return false;
        }
        found.assume_init().f_type
    };
    NETWORK.contains(&(kind as u32))
}

/// 别的系统说能盯着就是能。
#[cfg(not(target_os = "linux"))]
fn is_on_network(_folder: &Path) -> bool {
    false
}
