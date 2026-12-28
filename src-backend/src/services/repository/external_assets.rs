//! 外部程序和浏览器扩展收东西：核对请求，写成收集口的 [`Job`]，结果写成外部接口的样子。
//!
//! 下载、起名、查重、来历和别的入口一样，都在 [`gather`]。

use super::gather::{
    clean_origin, common_site, AskedFrom, Collector, Job, Sentence, Source, Wanted, PAGE_URL,
};
use super::*;
use std::time::Instant;

/// 一次最多收几件。
pub(super) const MAX_EXTERNAL_ITEMS: usize = 100;
/// 旧版本下载在服务目录的这个文件夹里。
const OLD_STAGING_DIR: &str = "external-imports";
/// 下载途中隔多久问一次还要不要。问一次要读名单，不能每块都问。
const ASK_EVERY: Duration = Duration::from_secs(1);

/// 是谁收的，由 `gate` 说。按核对过的钥匙说，请求里自己报的不算。
#[derive(Clone, Debug)]
pub(crate) struct ExternalCollector {
    /// 配对时报的程序名，记操作和来历时写它。
    pub(crate) app: String,
    pub(crate) browser_extension: bool,
}

/// 整批或一件做不了的原因。
#[derive(Clone, Debug)]
pub(crate) struct ExternalRequestError {
    pub(crate) code: &'static str,
    pub(crate) message: String,
    pub(crate) retryable: bool,
}

/// 收不收由来请求的那一头说了算。
pub(crate) trait ExternalGate: Sync {
    /// 入库的凭据，留到入库结束。
    type Permit;
    fn collector(&self) -> ExternalCollector;
    /// 下载途中问的：还要不要接着下。
    fn wanted(&self) -> Result<(), ExternalRequestError>;
    /// 下载完问一次：拿到写锁、确认还能收才放行。
    fn admit(&self) -> Result<Self::Permit, ExternalRequestError>;
}

/// 把 `gate` 的话说成取消：它一说不要，下载就停，原因留着写进结果。
struct Asking<'g, Gate> {
    gate: &'g Gate,
    asked: Mutex<Asked>,
}

#[derive(Default)]
struct Asked {
    at: Option<Instant>,
    refused: Option<ExternalRequestError>,
}

impl<'g, Gate: ExternalGate> Asking<'g, Gate> {
    fn new(gate: &'g Gate) -> Self {
        Self {
            gate,
            asked: Mutex::default(),
        }
    }

    fn asked(&self) -> std::sync::MutexGuard<'_, Asked> {
        self.asked.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// 拿着凭据放进库里，放完才还。
    fn locked(&self, work: &mut dyn FnMut() -> Result<(), String>) -> Result<(), String> {
        let _permit = self.gate.admit().map_err(|error| {
            let message = error.message.clone();
            self.asked().refused = Some(error);
            message
        })?;
        work()
    }
}

impl<Gate: ExternalGate> CancellationCheck for Asking<'_, Gate> {
    fn is_cancelled(&self) -> bool {
        let mut asked = self.asked();
        if asked.refused.is_none() && asked.at.is_none_or(|at| at.elapsed() >= ASK_EVERY) {
            asked.refused = self.gate.wanted().err();
            asked.at = Some(Instant::now());
        }
        asked.refused.is_some()
    }
}

/// 清掉旧版本留下的下载：程序在下载途中被结束时没有机会删。
pub(super) fn clear_external_staging(root: &Path) -> Result<(), String> {
    match fs::remove_dir_all(root.join(OLD_STAGING_DIR)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
        _ => Ok(()),
    }
}

/// 收一批网址，一件不成不影响别的；整批做不了时每一件都写着为什么。
///
/// 下载可能很久，写锁由 `gate` 在下载完以后才拿；它不放行时下载好的全部作废。
pub(super) fn add_external_assets<Gate: ExternalGate>(
    state: &RepositoryState,
    request_id: String,
    request: ExternalAddAssetRequest,
    gate: &Gate,
) -> ExternalAddAssetResponse {
    let total = request.items.len();
    let mut failed = Vec::new();
    let collected = collect(state, &request, gate, &mut failed);
    let response = collected.unwrap_or_else(|error| {
        // 一件都没有的请求也要说出原因。
        for index in 0..total.max(1) {
            if !failed.iter().any(|one| one.item_index == index) {
                failed.push(failure(&request, index, error.clone()));
            }
        }
        GatherResponse::default()
    });
    failed.extend(
        response
            .failed
            .into_iter()
            .map(|one| ExternalAddAssetFailure {
                item_index: one.index,
                code: one.code,
                message: one.reason,
                retryable: one.retryable,
                details: details(&request, one.index),
            }),
    );
    let new = response.collected.into_iter();
    let new = new.map(|one| (one.index, one.asset_id, one.path, false));
    let known = response.duplicates.into_iter();
    let known = known.map(|one| (one.index, one.asset_id, one.path, true));
    let mut imported = new
        .chain(known)
        .map(
            |(item_index, asset_id, path, duplicate)| ExternalImportedAsset {
                item_index,
                asset_id,
                path,
                duplicate,
            },
        )
        .collect::<Vec<_>>();
    imported.sort_by_key(|one| one.item_index);
    failed.sort_by_key(|one| one.item_index);
    let status = match (imported.is_empty(), failed.is_empty()) {
        (true, _) => "failed",
        (false, true) => "success",
        (false, false) => "partial",
    };
    let codes = failed.iter().map(|one| one.code.as_str());
    crate::app_log!(
        if failed.is_empty() { "info" } else { "warn" },
        "repository.externalAssets",
        "importCompleted",
        "外部程序的一次收集做完了。",
        serde_json::json!({
            "requestId": request_id,
            "repoId": request.repo_id,
            "status": status,
            "total": total,
            "imported": imported.len(),
            "failed": codes.collect::<Vec<_>>(),
        })
    );
    ExternalAddAssetResponse {
        request_id,
        status: status.to_string(),
        summary: ExternalAddAssetSummary {
            total,
            imported: imported.len(),
            failed: failed.len(),
        },
        imported,
        failed,
    }
}

/// 核对整批，再把能收的几件交给收集口。写得不对的那几件记进 `failed`。
fn collect<Gate: ExternalGate>(
    state: &RepositoryState,
    request: &ExternalAddAssetRequest,
    gate: &Gate,
    failed: &mut Vec<ExternalAddAssetFailure>,
) -> Result<GatherResponse, ExternalRequestError> {
    let total = request.items.len();
    if total == 0 {
        return Err(invalid("items cannot be empty"));
    }
    if total > MAX_EXTERNAL_ITEMS {
        return Err(ExternalRequestError {
            code: "tooManyItems",
            ..invalid(format!("at most {MAX_EXTERNAL_ITEMS} items per request"))
        });
    }
    let parent = check_target(state, request)?;
    let who = gate.collector();
    let mut wanted = Vec::with_capacity(total);
    for (index, item) in request.items.iter().enumerate() {
        match wanted_item(index, item, &parent, who.browser_extension) {
            Ok(one) => wanted.push(one),
            Err(error) => failed.push(failure(request, index, error)),
        }
    }
    if wanted.is_empty() {
        return Ok(GatherResponse::default());
    }
    let addresses = request.items.iter().map(|item| item.url.as_deref());
    let note = match wanted.len() == total {
        true => common_site(wanted.iter().map(|one| &one.metadata).zip(addresses)),
        false => None,
    };
    let (origin, code, name) = match who.browser_extension {
        true => (Origin::extension(), "extension".to_string(), "浏览器扩展"),
        false => (
            Origin::app(&who.app),
            format!("app:{}", who.app),
            who.app.as_str(),
        ),
    };
    let collector = Collector {
        origin,
        kind: OperationKind::Import,
        code,
        sentence: Sentence::counted(format!("{name}收进来")),
        note,
    };
    let asking = Asking::new(gate);
    let gather = Gather {
        state,
        cancellation: &asking,
        report: &|_| {},
        locked: &|work| asking.locked(work),
    };
    let done = gather.run_job(Job::new(&request.repo_id, &parent, wanted, collector));
    done.map_err(|message| {
        let refused = asking.asked().refused.take();
        refused.unwrap_or(ExternalRequestError {
            code: "internalError",
            message,
            retryable: true,
        })
    })
}

/// 请求里的一件写成收集口的说法。写明了的名字不合规就拒绝，没写的由收集口按网址起。
fn wanted_item(
    index: usize,
    item: &ExternalAddAssetItem,
    parent: &str,
    browser: bool,
) -> Result<Wanted, ExternalRequestError> {
    if item.kind != "remoteUrl" {
        return Err(invalid(format!("unsupported item kind: {}", item.kind)));
    }
    fn written(value: &Option<String>) -> Option<&str> {
        value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }
    let url = written(&item.url).ok_or_else(|| invalid("remoteUrl item requires url"))?;
    let name = written(&item.filename).map(validate_listed_entry_name);
    let mut metadata = item.metadata.clone().unwrap_or_default();
    if let Some(page) = &item.page_url {
        metadata
            .entry(PAGE_URL.to_string())
            .or_insert_with(|| serde_json::json!(page));
    }
    clean_origin(&mut metadata);
    let source = Source::Url {
        url: url.to_string(),
        headers: item.headers.clone().unwrap_or_default(),
        from: AskedFrom {
            browser,
            page: item.page_url.clone(),
            frame: item.frame_url.clone(),
        },
        refuse_pages: false,
    };
    Ok(Wanted {
        name: name.transpose().map_err(invalid)?,
        metadata,
        ..Wanted::new(index, source, parent)
    })
}

fn invalid(message: impl Into<String>) -> ExternalRequestError {
    ExternalRequestError {
        code: "invalidInput",
        message: message.into(),
        retryable: false,
    }
}

/// 失败的是哪个网址。
fn details(request: &ExternalAddAssetRequest, index: usize) -> Option<serde_json::Value> {
    let url = request.items.get(index)?.url.as_deref()?;
    Some(serde_json::json!({ "url": url }))
}

fn failure(
    request: &ExternalAddAssetRequest,
    index: usize,
    error: ExternalRequestError,
) -> ExternalAddAssetFailure {
    ExternalAddAssetFailure {
        item_index: index,
        code: error.code.to_string(),
        message: error.message,
        retryable: error.retryable,
        details: details(request, index),
    }
}

/// 资源库能不能收、文件夹在不在。交回整理过的文件夹路径。
fn check_target(
    state: &RepositoryState,
    request: &ExternalAddAssetRequest,
) -> Result<String, ExternalRequestError> {
    if let Err(error) = state.ensure_initialized() {
        return Err(ExternalRequestError {
            code: "notReady",
            message: error,
            retryable: true,
        });
    }

    let repo = state
        .load_repository_record(&request.repo_id)
        .map_err(|error| {
            let code = if error.contains("repository not found") {
                "repoNotFound"
            } else {
                "internalError"
            };
            ExternalRequestError {
                code,
                message: error,
                retryable: false,
            }
        })?;
    if repo.summary.status != "ready" {
        return Err(ExternalRequestError {
            code: "repoUnavailable",
            message: format!("repository is not ready: {}", repo.summary.status),
            retryable: true,
        });
    }
    if let Err(error) =
        ensure_repository_supports_local_write_access(&repo, "adding external assets")
    {
        return Err(ExternalRequestError {
            code: "unsupportedRepositoryBackend",
            message: error,
            retryable: false,
        });
    }

    let repo_root = PathBuf::from(&repo.summary.path);
    let parent_path = normalize_directory_path(request.parent_path.as_deref().unwrap_or_default())
        .map_err(|error| ExternalRequestError {
            code: "invalidTargetPath",
            message: error,
            retryable: false,
        })?;
    let target_dir = match resolve_repository_relative_path(&repo_root, &parent_path) {
        Ok(value) if value.exists() && value.is_dir() => value,
        Ok(_) => {
            return Err(ExternalRequestError {
                code: "invalidTargetPath",
                message: format!("directory not found: {parent_path}"),
                retryable: false,
            });
        }
        Err(error) => {
            return Err(ExternalRequestError {
                code: "invalidTargetPath",
                message: error,
                retryable: false,
            });
        }
    };

    if reaches_internal_dir(&repo_root, &target_dir) {
        return Err(ExternalRequestError {
            code: "invalidTargetPath",
            message: "internal repository directory is reserved".to_string(),
            retryable: false,
        });
    }

    Ok(parent_path)
}
