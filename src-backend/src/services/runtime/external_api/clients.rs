//! 配过对的程序和正开着的配对码，存在服务目录里，不进资源库的 `.momo`。
//!
//! 几个 MomoBako 可能共用一个服务目录：改动都在文件锁里「读、改、写」，每个请求也现读一遍，
//! 所以在哪个窗口断开都立刻算数。

use super::signing::{self, Key};
use super::{log, now_unix_millis, protect};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

const BOOK_FILE: &str = "external-clients.dat";
const LOCK_FILE: &str = "external-clients.lock";
/// 程序报的名字最多几个字。
pub(super) const MAX_APP_NAME: usize = 40;
/// 码多久没用上就作废。
pub(super) const CODE_LIFETIME_MS: i64 = 10 * 60 * 1000;
/// 「上次使用」最多隔这么久记一次，免得每个请求都写盘。
const USE_RECORD_GAP_MS: i64 = 60_000;
/// 收进来的件数留多久，够界面算「今天收了几项」。
const COLLECTION_KEEP_MS: i64 = 24 * 60 * 60 * 1000;

/// 钥匙能做什么。
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Scope {
    /// 往库里收东西。
    Collect,
    Read,
    Modify,
    Delete,
}

/// 收进来的一批。
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalCollection {
    pub at: String,
    pub count: usize,
}

/// 这个进程的服务在不在。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ExternalService {
    #[default]
    Listening,
    /// 同一个服务目录由另一个 MomoBako 在管。
    OtherInstance,
    /// 端口都用不了，会接着试。
    Unavailable,
}

/// 给界面看的一个程序，没有钥匙。
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalClient {
    pub client_id: String,
    /// 在什么里面跑，例如 `Chrome`。
    pub app: String,
    pub browser_extension: bool,
    pub scopes: Vec<Scope>,
    pub paired_at: String,
    pub last_used_at: Option<String>,
    /// 最近一天收进来的。
    pub recent_collections: Vec<ExternalCollection>,
}

/// 正开着的配对码。
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingCode {
    pub code: String,
    pub expires_at: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalClientsSnapshot {
    pub service: ExternalService,
    pub clients: Vec<ExternalClient>,
    /// 名单在，但读不出来：换过电脑或账号，或者文件坏了。这时 `clients` 是空的，再配对会从空名单开始。
    pub unreadable: bool,
    pub code: Option<PairingCode>,
    /// 从旧版本升级上来，还没有扩展用新的方式连过。
    pub extension_outdated: bool,
}

/// 存着的一个程序。
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StoredClient {
    pub(super) client_id: String,
    key: String,
    pub(super) app: String,
    /// 配对时扩展的来源，本机程序没有。
    pub(super) origin: Option<String>,
    /// 照原样存着：更新的版本写的、这里还不认识的范围不算数，但也不丢。
    scopes: Vec<String>,
    paired_at: String,
    last_used_at: Option<String>,
    #[serde(default)]
    recent_collections: Vec<ExternalCollection>,
}

impl StoredClient {
    pub(super) fn key(&self) -> Option<Key> {
        Key::from_hex(&self.key)
    }

    /// 认识的范围。
    pub(super) fn scopes(&self) -> Vec<Scope> {
        self.scopes
            .iter()
            .filter_map(|name| Scope::known(name))
            .collect()
    }

    fn used(&self) -> bool {
        self.last_used_at.is_some()
    }
}

impl Scope {
    fn known(name: &str) -> Option<Self> {
        serde_json::from_value(serde_json::Value::from(name)).ok()
    }

    fn name(self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|name| name.as_str().map(str::to_string))
            .unwrap_or_default()
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredCode {
    key: String,
    expires_at_ms: i64,
    /// 已经用它配出来的程序。
    #[serde(default)]
    paired: Option<String>,
}

/// 文件里的全部内容。
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Book {
    pub(super) clients: Vec<StoredClient>,
    code: Option<StoredCode>,
    pub(super) extension_outdated: bool,
}

impl Book {
    /// 还没用过的码，给界面看。
    pub(super) fn open_code(&self) -> Option<Key> {
        let code = self.code.as_ref().filter(|code| code.paired.is_none())?;
        Key::from_hex(&code.key)
    }

    /// 能拿来配对的码。用过的也算，只要配出来的程序还一次没用过它的钥匙：
    /// 回答可能没送到，那边只能拿同一串码再来。
    pub(super) fn pairing_key(&self) -> Option<Key> {
        let code = self.code.as_ref()?;
        let retry = |id: &String| {
            let made = self.clients.iter().find(|client| &client.client_id == id);
            made.is_some_and(|client| !client.used())
        };
        code.paired
            .as_ref()
            .is_none_or(retry)
            .then(|| Key::from_hex(&code.key))?
    }

    /// 过期的码。时钟往回调过，剩的时间比有效期还长的也算。
    fn drop_stale_code(&mut self, now: i64) {
        let longest = CODE_LIFETIME_MS + signing::TIME_WINDOW_MS;
        self.code
            .take_if(|code| !(1..=longest).contains(&(code.expires_at_ms - now)));
    }
}

pub(super) struct ClientBook {
    path: PathBuf,
    lock: PathBuf,
}

impl ClientBook {
    pub(super) fn new(root: &Path) -> Self {
        Self {
            path: root.join(BOOK_FILE),
            lock: root.join(LOCK_FILE),
        }
    }

    /// 拿到文件锁，句柄放掉时松开。
    fn locked(&self) -> Result<File, String> {
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&self.lock)
            .and_then(|file| file.lock().map(|()| file));
        file.map_err(|error| format!("外部程序名单锁不上：{error}"))
    }

    /// 内容坏了的文件挪到旁边，从空的开始：钥匙没了只需要重新配对，不能让整个接口停摆。
    /// 读不到、解不开的不动它，报错：可能只是暂时的。一直这样时由用户决定从头开始（[`Self::start_over`]）。
    fn load(&self) -> Result<Book, String> {
        let parsed = protect::read(&self.path).and_then(|bytes| {
            serde_json::from_slice::<Book>(&bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
        });
        let mut book = match parsed {
            Ok(book) => book,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Book::default(),
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                self.set_aside(&error.to_string())?;
                Book::default()
            }
            Err(error) => {
                return Err(format!(
                    "连着的程序的名单读不出来（{}）：{error}",
                    self.path.display()
                ))
            }
        };
        book.drop_stale_code(now_unix_millis());
        Ok(book)
    }

    /// 把读不出来的名单挪到旁边留着，之后从空名单开始。
    fn set_aside(&self, reason: &str) -> Result<(), String> {
        let aside = self.aside();
        log(
            "clientBookUnreadable",
            "外部程序的名单解不开，已挪到旁边；要用的程序得重新配对。",
            serde_json::json!({ "movedTo": aside.to_string_lossy(), "error": reason }),
        );
        fs::rename(&self.path, &aside).map_err(|error| format!("外部程序名单挪不走：{error}"))
    }

    /// 名单还是读不出来就留底、从头开始；这会儿又读得出来了就什么都不做。
    pub(super) fn start_over(&self) -> Result<(), String> {
        let _lock = self.locked()?;
        match self.load() {
            Ok(_) => Ok(()),
            Err(error) => self.set_aside(&error),
        }
    }

    /// 坏名单挪去哪：带上时刻，不盖掉上一份。
    fn aside(&self) -> PathBuf {
        let now = now_unix_millis();
        (0..)
            .map(|step| {
                self.path
                    .with_extension(format!("{}.unreadable", now + step))
            })
            .find(|path| !path.exists())
            .unwrap_or_else(|| self.path.with_extension("unreadable"))
    }

    pub(super) fn read(&self) -> Result<Book, String> {
        let _lock = self.locked()?;
        self.load()
    }

    /// 在锁里读、改、写。
    pub(super) fn update<T>(&self, change: impl FnOnce(&mut Book) -> T) -> Result<T, String> {
        let _lock = self.locked()?;
        let mut book = self.load()?;
        let result = change(&mut book);
        let bytes = serde_json::to_vec(&book).map_err(|error| error.to_string())?;
        protect::write(&self.path, &bytes)
            .map_err(|error| format!("外部程序名单写不进去：{error}"))?;
        Ok(result)
    }

    /// 给界面看的名单。名单读不出来不算出错，由界面说清楚、给出路。
    pub(super) fn snapshot(&self) -> Result<ExternalClientsSnapshot, String> {
        let lock = self.locked()?;
        let loaded = self.load();
        drop(lock);
        let book = match loaded {
            Ok(book) => book,
            Err(error) => {
                log(
                    "clientBookNotRead",
                    "外部程序的名单读不出来。",
                    serde_json::json!({ "error": error }),
                );
                return Ok(ExternalClientsSnapshot {
                    unreadable: true,
                    ..ExternalClientsSnapshot::default()
                });
            }
        };
        let code = book.open_code().zip(book.code.as_ref());
        Ok(ExternalClientsSnapshot {
            service: ExternalService::default(),
            code: code.map(|(key, code)| PairingCode {
                code: key.code(),
                expires_at: rfc3339(code.expires_at_ms),
            }),
            unreadable: false,
            extension_outdated: book.extension_outdated,
            clients: book
                .clients
                .into_iter()
                .map(|client| ExternalClient {
                    scopes: client.scopes(),
                    client_id: client.client_id,
                    app: client.app,
                    browser_extension: client.origin.is_some(),
                    paired_at: client.paired_at,
                    last_used_at: client.last_used_at,
                    recent_collections: client.recent_collections,
                })
                .collect(),
        })
    }

    pub(super) fn open_code(&self) -> Result<(), String> {
        let key = Key::random()?.to_hex();
        self.update(|book| {
            book.code = Some(StoredCode {
                key,
                expires_at_ms: now_unix_millis() + CODE_LIFETIME_MS,
                paired: None,
            });
        })
    }

    pub(super) fn disconnect(&self, client_id: &str) -> Result<(), String> {
        let found = self.update(|book| {
            let before = book.clients.len();
            book.clients.retain(|client| client.client_id != client_id);
            book.clients.len() != before
        })?;
        found
            .then_some(())
            .ok_or_else(|| "这个程序已经断开了".to_string())
    }

    /// 用掉码，记下新程序。码已经用过或换掉时返回 `None`。
    ///
    /// 上次的回答没送到、同一处拿同一串码再来时，换掉上次配出来的那个，不多留一条。
    pub(super) fn pair(
        &self,
        code: &Key,
        nonce: &str,
        app: &str,
        origin: Option<&str>,
    ) -> Result<Option<(StoredClient, String)>, String> {
        let salt = signing::nonce()?;
        let key = code.lasting(nonce, &salt);
        let client = StoredClient {
            client_id: key.id(),
            key: key.to_hex(),
            app: app.to_string(),
            origin: origin.map(str::to_string),
            scopes: vec![Scope::Collect.name()],
            paired_at: rfc3339(now_unix_millis()),
            last_used_at: None,
            recent_collections: Vec::new(),
        };
        self.update(|book| {
            book.pairing_key().filter(|open| open.id() == code.id())?;
            let open = book.code.as_mut()?;
            if let Some(unheard) = &open.paired {
                let same =
                    |one: &StoredClient| &one.client_id == unheard && one.origin == client.origin;
                let index = book.clients.iter().position(same)?;
                book.clients.remove(index);
            }
            open.paired = Some(client.client_id.clone());
            book.clients.push(client.clone());
            book.extension_outdated &= client.origin.is_none();
            Some((client, salt))
        })
    }

    /// 记下用过一次；`collected` 是这次收进来几件。返回有没有写下新内容。
    pub(super) fn note_use(&self, client: &StoredClient, collected: usize) -> Result<bool, String> {
        let now = now_unix_millis();
        let recent = |at: &str, within: i64| {
            unix_millis(at).is_some_and(|at| (0..within).contains(&(now - at)))
        };
        let noted = client
            .last_used_at
            .as_deref()
            .is_some_and(|at| recent(at, USE_RECORD_GAP_MS));
        if noted && collected == 0 {
            return Ok(false);
        }
        self.update(|book| {
            let stored = book
                .clients
                .iter_mut()
                .find(|stored| stored.client_id == client.client_id);
            let Some(stored) = stored else { return false };
            stored.last_used_at = Some(rfc3339(now));
            let batches = &mut stored.recent_collections;
            batches.retain(|batch| recent(&batch.at, COLLECTION_KEEP_MS));
            if collected > 0 {
                match batches.last_mut() {
                    Some(last) if recent(&last.at, USE_RECORD_GAP_MS) => last.count += collected,
                    _ => batches.push(ExternalCollection {
                        at: rfc3339(now),
                        count: collected,
                    }),
                }
            }
            true
        })
    }

    /// 测试里让开着的码立刻过期。
    #[cfg(test)]
    pub(super) fn expire_code(&self) {
        self.update(|book| {
            if let Some(code) = &mut book.code {
                code.expires_at_ms = 0;
            }
        })
        .expect("expire code");
    }
}

fn rfc3339(millis: i64) -> String {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000)
        .ok()
        .and_then(|time| time.format(&Rfc3339).ok())
        .unwrap_or_default()
}

fn unix_millis(text: &str) -> Option<i64> {
    let nanos = OffsetDateTime::parse(text, &Rfc3339)
        .ok()?
        .unix_timestamp_nanos();
    i64::try_from(nanos / 1_000_000).ok()
}
