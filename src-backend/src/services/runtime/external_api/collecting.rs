//! 收东西：登记一次、在自己的线程上下载入库，结果留一会儿给发起的程序来问。
//!
//! 下载可能要很久，浏览器不许扩展等那么久，所以 `assets:add` 只登记，`assets:result` 来问。同一个编号只收一次：
//! 回答丢了再发一遍，拿到的还是头一次的状态。

use super::clients::{StoredClient, MAX_APP_NAME};
use super::{log, Shared};
use crate::services::repository::{
    ExternalAddAssetFailure, ExternalAddAssetRequest, ExternalAddAssetResponse,
    ExternalAddAssetSummary, ExternalCollector, ExternalGate, ExternalRequestError,
};
use std::collections::HashMap;
use std::fs::File;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::OwnedSemaphorePermit;

/// 结果留多久，每个程序最多留几份。
const KEEP: Duration = Duration::from_secs(60 * 60);
const MOST_KEPT: usize = 256;
/// 内置调试页没有对应的程序，用它记账。
const PLAYGROUND: &str = "";

/// 一次收集现在怎样。
#[derive(Clone)]
pub(super) enum Collection {
    Running,
    Done(Arc<ExternalAddAssetResponse>),
}

/// 哪个程序的哪个编号。各程序的编号互不相干，也看不到别人的结果。
type Name = (String, String);

/// 登记过的收集，只在内存里。
#[derive(Default)]
pub(super) struct Collections(Mutex<HashMap<Name, (Instant, Collection)>>);

impl Collections {
    fn all(&self) -> MutexGuard<'_, HashMap<Name, (Instant, Collection)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn find(&self, client: Option<&StoredClient>, id: &str) -> Option<Collection> {
        let all = self.all();
        let (_, found) = all.get(&name(client, id))?;
        Some(found.clone())
    }

    /// 登记并交给 `start` 开始。已经有了就交回它现在怎样，不再收第二次。
    ///
    /// 整个过程占着锁：同一个编号一前一后到，后到的一定看得见先到的，没开始成的也不会留下记录。
    fn begin(
        &self,
        name: &Name,
        start: impl FnOnce() -> Result<(), NotStarted>,
    ) -> Result<Collection, NotStarted> {
        let mut all = self.all();
        if let Some((_, found)) = all.get(name) {
            return Ok(found.clone());
        }
        start()?;
        let done = |one: &Collection| matches!(one, Collection::Done(_));
        all.retain(|_, (at, one)| !done(one) || at.elapsed() < KEEP);
        // 各程序分开数：一个收得多，不会把别的程序还没来问的结果挤掉。
        let own = |other: &Name| other.0 == name.0;
        while all.keys().filter(|other| own(other)).count() >= MOST_KEPT {
            // 只清收完的：同时在收的有上限，远远占不满。
            let finished = all
                .iter()
                .filter(|(other, (_, one))| own(other) && done(one));
            let oldest = finished.min_by_key(|(_, (at, _))| *at);
            let Some(oldest) = oldest.map(|(name, _)| name.clone()) else {
                break;
            };
            all.remove(&oldest);
        }
        all.insert(name.clone(), (Instant::now(), Collection::Running));
        Ok(Collection::Running)
    }

    /// 测试里不管是谁的，按编号看收完的结果。
    #[cfg(test)]
    pub(super) fn outcome(&self, id: &str) -> Option<serde_json::Value> {
        let all = self.all();
        let (_, (_, found)) = all.iter().find(|((_, one), _)| one == id)?;
        match found {
            Collection::Running => None,
            Collection::Done(response) => serde_json::to_value(response.as_ref()).ok(),
        }
    }

    fn finish(&self, name: Name, response: ExternalAddAssetResponse) {
        let done = Collection::Done(Arc::new(response));
        self.all().insert(name, (Instant::now(), done));
    }
}

fn name(client: Option<&StoredClient>, id: &str) -> Name {
    let client = client.map_or(PLAYGROUND, |client| client.client_id.as_str());
    (client.to_string(), id.to_string())
}

/// 外部程序自己起的编号：字母、数字和连字符。
pub(super) fn is_request_id(id: &str) -> bool {
    (8..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// 没有接下的原因。
pub(super) enum NotStarted {
    /// 同时在收的太多。
    Busy,
    Thread(String),
}

/// 开始收，马上返回。同一个编号已经收过、正在收时交回它现在怎样。
pub(super) fn start(
    shared: &Arc<Shared>,
    client: Option<&StoredClient>,
    id: String,
    request: ExternalAddAssetRequest,
) -> Result<Collection, NotStarted> {
    let name = name(client, &id);
    shared.collections.begin(&name, || {
        let work = Collecting::new(shared, client).ok_or(NotStarted::Busy)?;
        let name = name.clone();
        std::thread::Builder::new()
            .name("external-collect".to_string())
            .spawn(move || work.run(name, request))
            .map(drop)
            .map_err(|error| NotStarted::Thread(error.to_string()))
    })
}

/// 一次正在做的收集。发起的程序断开、服务停了就不再下载，也不入库。
pub(super) struct Collecting {
    shared: Arc<Shared>,
    client: Option<StoredClient>,
    /// 做完才还，同时在收的有上限。
    _permit: OwnedSemaphorePermit,
}

impl Collecting {
    /// 占一个名额，满了为空。
    pub(super) fn new(shared: &Arc<Shared>, client: Option<&StoredClient>) -> Option<Self> {
        Some(Self {
            _permit: shared.collecting.clone().try_acquire_owned().ok()?,
            shared: shared.clone(),
            client: client.cloned(),
        })
    }

    fn run(self, name: Name, request: ExternalAddAssetRequest) {
        let total = request.items.len();
        let id = name.1.clone();
        let state = &self.shared.repository_state;
        // 凭据借着这次收集，所以关卡是它的引用。
        let gate = &self;
        let done = catch_unwind(AssertUnwindSafe(|| {
            state.add_external_assets(id.clone(), request, &gate)
        }));
        let response = done.unwrap_or_else(|_| {
            log(
                "collectingPanicked",
                "收集的时候崩了，这一次没收成。",
                serde_json::json!({ "requestId": id }),
            );
            broken(id, total)
        });
        // 库里本来就有的不算收进来的。
        let new = response.imported.iter().filter(|one| !one.duplicate);
        let imported = new.count();
        if !response.failed.is_empty() {
            log(
                "assetsAddFailed",
                "外部程序添加资源存在失败项。",
                serde_json::json!({
                    "requestId": response.request_id,
                    "clientId": self.client.as_ref().map(|client| client.client_id.as_str()),
                    "status": response.status,
                    "total": response.summary.total,
                    "imported": imported,
                    "failed": response.failed.len(),
                }),
            );
        }
        if let Some(client) = self.client.as_ref().filter(|_| imported > 0) {
            self.shared.note_use(client, imported);
        }
        self.shared.collections.finish(name, response);
    }
}

/// 半路崩了的那次怎么说：一件都不算成，能再试。
fn broken(request_id: String, total: usize) -> ExternalAddAssetResponse {
    let failure = |item_index| ExternalAddAssetFailure {
        item_index,
        code: "internalError".to_string(),
        message: "collecting stopped unexpectedly".to_string(),
        retryable: true,
        details: None,
    };
    ExternalAddAssetResponse {
        request_id,
        status: "failed".to_string(),
        imported: Vec::new(),
        failed: (0..total).map(failure).collect(),
        summary: ExternalAddAssetSummary {
            total,
            imported: 0,
            failed: total,
        },
    }
}

fn not_ready(message: String) -> ExternalRequestError {
    ExternalRequestError {
        code: "notReady",
        message,
        retryable: true,
    }
}

/// 名单上的程序是谁。名字写进操作记录，太长的截短。
fn collector(client: Option<&StoredClient>) -> ExternalCollector {
    match client {
        Some(client) => ExternalCollector {
            app: client.app.chars().take(MAX_APP_NAME).collect(),
            browser_extension: client.origin.is_some(),
        },
        None => ExternalCollector {
            app: "接口调试页".to_string(),
            browser_extension: false,
        },
    }
}

impl<'a> ExternalGate for &'a Collecting {
    /// 同进程的写锁和跨进程的入库锁，一起放。
    type Permit = (MutexGuard<'a, ()>, File);

    fn collector(&self) -> ExternalCollector {
        collector(self.client.as_ref())
    }

    fn wanted(&self) -> Result<(), ExternalRequestError> {
        if self.shared.stopped() {
            return Err(not_ready("MomoBako is closing".to_string()));
        }
        let Some(client) = &self.client else {
            return Ok(());
        };
        let book = self.shared.book.read().map_err(not_ready)?;
        let connected = |one: &StoredClient| one.client_id == client.client_id;
        if book.clients.iter().any(connected) {
            return Ok(());
        }
        Err(ExternalRequestError {
            code: "clientDisconnected",
            message: "disconnected while downloading".to_string(),
            retryable: false,
        })
    }

    /// 下载可能很久，中间可能断开了。断开要拿入库锁，所以凭据还在时断不开，断开以后也拿不到凭据。
    fn admit(&self) -> Result<Self::Permit, ExternalRequestError> {
        let this: &'a Collecting = self;
        let writing = this
            .shared
            .write_lock
            .lock()
            .map_err(|_| not_ready("repository write lock poisoned".to_string()))?;
        let importing = this.shared.importing().map_err(not_ready)?;
        self.wanted()?;
        Ok((writing, importing))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_client_does_not_push_out_the_results_of_another() {
        let collections = Collections::default();
        let of = |client: &str, id: usize| (client.to_string(), format!("collection-{id}"));
        let collect = |name: Name| {
            let begun = collections.begin(&name, || Ok(()));
            assert!(begun.is_ok_and(|one| matches!(one, Collection::Running)));
            collections.finish(name, broken(String::new(), 0));
        };
        collect(of("quiet", 0));
        for id in 0..MOST_KEPT + 3 {
            collect(of("busy", id));
        }
        let all = collections.all();
        assert_eq!(all.len(), MOST_KEPT + 1);
        assert!(all.contains_key(&of("quiet", 0)));
        assert!(all.contains_key(&of("busy", MOST_KEPT + 2)));
        assert!(!all.contains_key(&of("busy", 0)));
    }
}
