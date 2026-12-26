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
/// 码多久没用上就作废。
pub(super) const CODE_LIFETIME_MS: i64 = 10 * 60 * 1000;
/// 码开着时试错几次就作废。
pub(super) const CODE_ATTEMPTS: u32 = 5;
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
    pub clients: Vec<ExternalClient>,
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
    app: String,
    /// 配对时扩展的来源，本机程序没有。
    pub(super) origin: Option<String>,
    pub(super) scopes: Vec<Scope>,
    paired_at: String,
    last_used_at: Option<String>,
    #[serde(default)]
    recent_collections: Vec<ExternalCollection>,
}

impl StoredClient {
    pub(super) fn key(&self) -> Option<Key> {
        Key::from_hex(&self.key)
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredCode {
    key: String,
    expires_at_ms: i64,
    failures: u32,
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
    /// 还开着的码。
    pub(super) fn open_code(&self) -> Option<Key> {
        Key::from_hex(&self.code.as_ref()?.key)
    }

    fn drop_stale_code(&mut self, now: i64) {
        self.code
            .take_if(|code| now >= code.expires_at_ms || code.failures >= CODE_ATTEMPTS);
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

    /// 解不开的文件挪到旁边，从空的开始：钥匙没了只需要重新配对，不能让整个接口停摆。
    fn load(&self) -> Result<Book, String> {
        let parsed = protect::read(&self.path).and_then(|bytes| {
            serde_json::from_slice::<Book>(&bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
        });
        let mut book = match parsed {
            Ok(book) => book,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Book::default(),
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                let aside = self.path.with_extension("unreadable");
                log(
                    "clientBookUnreadable",
                    "外部程序的名单解不开，已挪到旁边；要用的程序得重新配对。",
                    serde_json::json!({ "movedTo": aside.to_string_lossy(), "error": error.to_string() }),
                );
                fs::rename(&self.path, &aside)
                    .map_err(|error| format!("外部程序名单挪不走：{error}"))?;
                Book::default()
            }
            Err(error) => return Err(format!("外部程序名单读不出来：{error}")),
        };
        book.drop_stale_code(now_unix_millis());
        Ok(book)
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

    pub(super) fn snapshot(&self) -> Result<ExternalClientsSnapshot, String> {
        let book = self.read()?;
        let code = book.open_code().zip(book.code.as_ref());
        Ok(ExternalClientsSnapshot {
            code: code.map(|(key, code)| PairingCode {
                code: key.code(),
                expires_at: rfc3339(code.expires_at_ms),
            }),
            extension_outdated: book.extension_outdated,
            clients: book
                .clients
                .into_iter()
                .map(|client| ExternalClient {
                    client_id: client.client_id,
                    app: client.app,
                    browser_extension: client.origin.is_some(),
                    scopes: client.scopes,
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
                failures: 0,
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

    /// 有人拿错的码来配对。没有码开着时不写盘，返回名单有没有变。
    pub(super) fn note_wrong_code(&self) -> Result<bool, String> {
        if self.read()?.code.is_none() {
            return Ok(false);
        }
        self.update(|book| {
            if let Some(code) = &mut book.code {
                code.failures += 1;
            }
            book.drop_stale_code(now_unix_millis());
            book.code.is_none()
        })
    }

    /// 用掉码，记下新程序。码已经被别处用掉或换掉时返回 `None`。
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
            scopes: vec![Scope::Collect],
            paired_at: rfc3339(now_unix_millis()),
            last_used_at: None,
            recent_collections: Vec::new(),
        };
        self.update(|book| {
            book.code.take_if(|open| open.key == code.to_hex())?;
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
