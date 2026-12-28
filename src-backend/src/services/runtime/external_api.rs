//! 外部程序接口：本机回环上的一个小 HTTP 服务，浏览器扩展等配过对的程序从这里往库里收东西。
//!
//! 配对一次以后不用再管：端口固定在一小段里，钥匙存在服务目录（`clients.rs`），每个请求和回答都带签名
//! （`signing.rs`），能调什么由一张路由表说了算（`routes.rs`），下载和入库另起线程做
//! （`collecting.rs`）。抢端口和接连接在 `listen.rs`，HTTP 的收发和各种上限在 `http.rs`，核对来源、钥匙和签名在 `server.rs`。
//! 合同见 `docs/api-design.md` 的 External Asset API。

mod clients;
mod collecting;
mod http;
mod listen;
mod protect;
mod quiet;
pub(crate) mod routes;
mod server;
mod signing;
#[cfg(test)]
mod tests;

use self::clients::{ClientBook, StoredClient};
use self::collecting::Collections;
use self::quiet::{excerpt, Quiet};
use self::signing::{Key, SignedParts};
use crate::services::host_events::HostEvent;
use crate::services::repository::RepositoryState;
use serde::Serialize;
use std::fs::File;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Instant, SystemTime};
use tokio::sync::{watch, Semaphore};

pub use self::clients::{
    ExternalClient, ExternalClientsSnapshot, ExternalCollection, ExternalService, PairingCode,
    Scope,
};

pub(crate) const LOOPBACK_HOST: &str = "127.0.0.1";
/// 依次试的端口。被别的程序占了就顺延，扩展按同样的顺序找。
pub(crate) const EXTERNAL_PORTS: RangeInclusive<u16> = 47630..=47639;
const API_VERSION: &str = "1";
const BASE_PATH: &str = "/external/v1";
/// 入库和断开互相等的锁。共用一个服务目录的 MomoBako 可以在别的窗口里断开，所以要跨进程。
const IMPORT_LOCK_FILE: &str = "external-import.lock";
/// 同时最多有几个请求在收东西。连接名额比它多，配对和别的请求总还接得进来。
const MAX_COLLECTING: usize = 16;
/// 以前每次启动写的连接文件，里面有令牌。现在不用了，见到就删。
const LEGACY_CONNECTION_FILE: &str = "external-api.json";

/// 给设置页看的服务状态。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalApiConnectionStatus {
    /// 这个进程没有在提供服务时是空的：端口全被占了，或者另一个 MomoBako 在管。
    pub base_url: String,
    pub version: String,
    pub ready: bool,
}

/// 接口的门面：配对、断开、状态，和内置调试页用的签名。最后一份放掉时服务停止，端口和锁让给别的进程。
pub(crate) struct ExternalApi {
    shared: Arc<Shared>,
    /// 放掉它，服务线程就停下。
    _alive: watch::Sender<()>,
    /// 服务线程没起来时，上次试的时刻和要用的端口。
    not_started: Mutex<Option<(Instant, RangeInclusive<u16>)>>,
    /// 界面已经知道名单读不出来了。知道以后再出码，才从空名单开始。
    told_unreadable: AtomicBool,
}

/// 这个进程在不在听端口。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Serving {
    On {
        port: u16,
        since: Instant,
    },
    /// 同一个服务目录由另一个进程在管。
    OtherInstance,
    /// 端口都用不了，或者服务刚出了错，过几秒会再试。
    Unavailable,
}

/// 服务线程和门面共用的东西。
struct Shared {
    root: PathBuf,
    repository_state: Arc<RepositoryState>,
    write_lock: Arc<Mutex<()>>,
    book: ClientBook,
    serving: Mutex<Serving>,
    collecting: Arc<Semaphore>,
    collections: Collections,
    quiet: Quiet,
    /// 门面放掉以后收得到。
    gone: watch::Receiver<()>,
    /// 这个进程出的码还开着。
    code_open: AtomicBool,
    /// 内置调试页的钥匙，只在这个进程的内存里。
    playground: Key,
    nonces: Mutex<signing::NonceLog>,
    /// 测试里让接下来这么多次起线程出错。
    #[cfg(test)]
    thread_faults: std::sync::atomic::AtomicUsize,
    /// 测试里让接下来这么多次接连接出错。
    #[cfg(test)]
    accept_faults: std::sync::atomic::AtomicUsize,
    /// 测试里把钟拨快或拨慢几毫秒。
    #[cfg(test)]
    clock_shift: std::sync::atomic::AtomicI64,
}

impl Shared {
    fn new(
        root: &Path,
        repository_state: Arc<RepositoryState>,
        write_lock: Arc<Mutex<()>>,
        gone: watch::Receiver<()>,
    ) -> Result<Arc<Self>, String> {
        Ok(Arc::new(Self {
            root: root.to_path_buf(),
            repository_state,
            write_lock,
            book: ClientBook::new(root),
            serving: Mutex::new(Serving::Unavailable),
            collecting: Arc::new(Semaphore::new(MAX_COLLECTING)),
            collections: Collections::default(),
            quiet: Quiet::default(),
            gone,
            code_open: AtomicBool::default(),
            playground: Key::random()?,
            nonces: Mutex::default(),
            #[cfg(test)]
            thread_faults: Default::default(),
            #[cfg(test)]
            accept_faults: Default::default(),
            #[cfg(test)]
            clock_shift: Default::default(),
        }))
    }

    fn now(&self) -> i64 {
        #[cfg(test)]
        return now_unix_millis() + self.clock_shift.load(Ordering::Acquire);
        #[cfg(not(test))]
        now_unix_millis()
    }

    /// 门面放掉了，服务正在停下。
    fn stopped(&self) -> bool {
        self.gone.has_changed().is_err()
    }

    /// 入库期间占着，句柄放掉时松开。断开也要拿它，所以断开返回以后，那个程序的东西不会再进库。
    fn importing(&self) -> Result<File, String> {
        File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.root.join(IMPORT_LOCK_FILE))
            .and_then(|file| file.lock().map(|()| file))
            .map_err(|error| format!("入库的锁拿不到：{error}"))
    }

    fn serving(&self) -> Serving {
        *self.serving.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 换状态，和原来不同就告诉界面。
    fn set_serving(&self, next: Serving) {
        let mut serving = self.serving.lock().unwrap_or_else(PoisonError::into_inner);
        let before = std::mem::replace(&mut *serving, next);
        drop(serving);
        if before != next {
            self.announce();
        }
    }

    /// 记下一个程序用过一次、收进来几件，有新内容就告诉界面。
    fn note_use(&self, client: &StoredClient, collected: usize) {
        match self.book.note_use(client, collected) {
            Ok(true) => self.announce(),
            Ok(false) => {}
            Err(error) => log(
                "useNotRecorded",
                "外部程序的使用时间没有记下来。",
                serde_json::json!({ "clientId": client.client_id, "error": error }),
            ),
        }
    }

    /// 告诉界面名单、配对码或服务状态变了。
    fn announce(&self) {
        if let Err(error) = self
            .repository_state
            .emit_host_event(HostEvent::ExternalClientsChanged)
        {
            log(
                "clientsEventEmitFailed",
                "外部程序有变化，没有通知到界面。",
                serde_json::json!({ "error": error }),
            );
        }
    }
}

impl ExternalApi {
    /// 启动服务。端口拿不到、线程起不来都不拦着程序启动，状态里看得到，以后会再试。
    pub(crate) fn start(
        root: &Path,
        repository_state: Arc<RepositoryState>,
        write_lock: Arc<Mutex<()>>,
        ports: RangeInclusive<u16>,
    ) -> Result<Self, String> {
        let api = Self::idle(root, repository_state, write_lock)?;
        api.retire_legacy_file();
        api.launch(ports);
        Ok(api)
    }

    /// 起服务线程。起不来就记下，由 [`Self::tend`] 再试。
    fn launch(&self, ports: RangeInclusive<u16>) {
        if !listen::spawn(self.shared.clone(), ports.clone()) {
            *self
                .not_started
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some((Instant::now(), ports));
        }
    }

    /// 服务线程没起来、离上次又有一会儿了，就再起一次。由一直在的监听线程隔一会儿叫一次，不靠界面来看。
    pub(crate) fn tend(&self) {
        let due = self
            .not_started
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take_if(|(tried, _)| tried.elapsed() >= listen::RETRY);
        if let Some((_, ports)) = due {
            self.launch(ports);
        }
    }

    fn serving(&self) -> Serving {
        self.shared.serving()
    }

    /// 只有名单、不听端口的一份。
    pub(crate) fn idle(
        root: &Path,
        repository_state: Arc<RepositoryState>,
        write_lock: Arc<Mutex<()>>,
    ) -> Result<Self, String> {
        let (alive, gone) = watch::channel(());
        Ok(Self {
            shared: Shared::new(root, repository_state, write_lock, gone)?,
            _alive: alive,
            not_started: Mutex::default(),
            told_unreadable: AtomicBool::default(),
        })
    }

    /// 旧连接文件里有令牌，删掉；同时记下以前的扩展要更新，连上新的以后不再提。
    fn retire_legacy_file(&self) {
        let path = self.shared.root.join(LEGACY_CONNECTION_FILE);
        if !path.exists() {
            return;
        }
        let retired = std::fs::remove_file(&path)
            .map_err(|error| error.to_string())
            .and_then(|()| {
                self.shared
                    .book
                    .update(|book| book.extension_outdated = book.clients.is_empty())
            });
        match retired {
            Ok(()) => crate::app_log!(
                "warn",
                "runtime.externalApi",
                "legacyConnectionRetired",
                "外部程序的连接方式换了：浏览器扩展要更新，再配对一次。"
            ),
            Err(error) => log(
                "legacyConnectionRetireFailed",
                "旧的外部连接文件没有清理掉。",
                serde_json::json!({ "path": path.to_string_lossy(), "error": error }),
            ),
        }
    }

    pub(crate) fn port(&self) -> Option<u16> {
        match self.serving() {
            Serving::On { port, .. } => Some(port),
            Serving::OtherInstance | Serving::Unavailable => None,
        }
    }

    pub(crate) fn status(&self) -> ExternalApiConnectionStatus {
        let port = self.port();
        ExternalApiConnectionStatus {
            base_url: port
                .map(|port| format!("http://{LOOPBACK_HOST}:{port}{BASE_PATH}"))
                .unwrap_or_default(),
            version: API_VERSION.to_string(),
            ready: port.is_some() && self.shared.repository_state.ensure_initialized().is_ok(),
        }
    }

    /// 谁配过、正开着的码、服务在不在。这个进程没在听时不给码。
    pub(crate) fn clients(&self) -> Result<ExternalClientsSnapshot, String> {
        let service = match self.serving() {
            Serving::On { .. } => ExternalService::Listening,
            Serving::OtherInstance => ExternalService::OtherInstance,
            Serving::Unavailable => ExternalService::Unavailable,
        };
        let mut snapshot = self.shared.book.snapshot()?;
        self.told_unreadable
            .store(snapshot.unreadable, Ordering::Release);
        snapshot.service = service;
        if service != ExternalService::Listening {
            snapshot.code = None;
        }
        Ok(snapshot)
    }

    /// 出一串新码，原来没用掉的那串作废。
    ///
    /// 名单读不出来时要从空名单开始，以前连着的都得重连。界面还没说过这件事的，这一次只把它说出来，不出码。
    pub(crate) fn begin_pairing(&self) -> Result<ExternalClientsSnapshot, String> {
        match self.serving() {
            Serving::On { .. } => {}
            Serving::OtherInstance => return Err("另一个 MomoBako 在管，到那个窗口里连".into()),
            Serving::Unavailable => return Err("端口都用不了，现在连不上新的".into()),
        }
        if self.told_unreadable.load(Ordering::Acquire) {
            self.shared.book.start_over()?;
        } else {
            let now = self.clients()?;
            if now.unreadable {
                return Ok(now);
            }
        }
        self.shared.book.open_code()?;
        self.shared.code_open.store(true, Ordering::Release);
        self.clients()
    }

    /// 断开一个程序：它的钥匙从此不认。
    pub(crate) fn disconnect(&self, client_id: &str) -> Result<ExternalClientsSnapshot, String> {
        {
            let _importing = self.shared.importing()?;
            self.shared.book.disconnect(client_id)?;
        }
        self.clients()
    }

    /// 给内置调试页的一次请求签名。只签发给这个服务自己的地址。
    pub(crate) fn sign(
        &self,
        method: &str,
        url: &str,
        body: &[u8],
    ) -> Result<Vec<(String, String)>, String> {
        let port = self.port().ok_or("外部接口没有在运行")?;
        let target = url
            .strip_prefix(&format!("http://{LOOPBACK_HOST}:{port}"))
            .filter(|target| target.starts_with('/'))
            .ok_or("只能给本机的外部接口签名")?;
        let key = &self.shared.playground;
        let time = now_unix_millis().to_string();
        let nonce = signing::nonce()?;
        let signature = key.sign_request(&SignedParts {
            method,
            target,
            port,
            time: &time,
            nonce: &nonce,
            body,
        });
        Ok([
            (signing::KEY_HEADER, key.id()),
            (signing::TIME_HEADER, time),
            (signing::NONCE_HEADER, nonce),
            (signing::SIGNATURE_HEADER, signature),
        ]
        .map(|(name, value)| (name.to_string(), value))
        .into())
    }
}

fn now_unix_millis() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|value| i64::try_from(value.as_millis()).ok())
        .unwrap_or_default()
}

fn log(action: &str, message: &str, context: serde_json::Value) {
    crate::app_log!("warn", "runtime.externalApi", action, message, context);
}
