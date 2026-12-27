//! 路由表：名字、路径、要什么范围、参数样例，和交给哪个函数。
//!
//! 文档和测试都从这张表来（`default_api_definitions`），加一条接口只改这里和合同文档。

use super::clients::{Scope, StoredClient};
use super::collecting::{self, Collection, NotStarted};
use super::{Shared, API_VERSION};
use crate::services::repository::{
    backend_summary_supports_local_write_access, ExternalAddAssetRequest, RepositorySummary,
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;

/// 所有接口都用这个方法：浏览器不给扩展发的 GET 带来源，用 GET 就没法核对钥匙是不是原来那个扩展在用。
pub(crate) const METHOD: &str = "POST";

/// 接口的一条。
pub(crate) struct Route {
    /// 能力的名字，写进健康检查的回答。
    pub(crate) name: &'static str,
    pub(crate) path: &'static str,
    /// 要哪个范围；没有的话配过对就能调。
    pub(crate) scope: Option<Scope>,
    pub(crate) summary: &'static str,
    pub(crate) template: Option<fn() -> serde_json::Value>,
    pub(super) run: fn(&Call<'_>) -> Answer,
}

/// 一次核对过的调用。
pub(super) struct Call<'a> {
    pub(super) shared: &'a Arc<Shared>,
    /// 内置调试页没有对应的程序。
    pub(super) client: Option<&'a StoredClient>,
    pub(super) scopes: &'a [Scope],
    pub(super) body: &'a [u8],
}

/// 要发回去的状态和正文。
pub(super) struct Answer {
    pub(super) status: u16,
    pub(super) body: Vec<u8>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ErrorBody<'a> {
    code: &'a str,
    message: &'a str,
    retryable: bool,
}

impl Answer {
    pub(super) fn json(status: u16, payload: &impl Serialize) -> Self {
        match serde_json::to_vec(payload) {
            Ok(body) => Self { status, body },
            Err(error) => Self::error(500, "internalError", &error.to_string(), false),
        }
    }

    pub(super) fn error(status: u16, code: &str, message: &str, retryable: bool) -> Self {
        if status >= 500 {
            super::log(
                "requestFailed",
                "外部程序的请求处理失败。",
                serde_json::json!({ "status": status, "code": code, "message": message }),
            );
        }
        Self::refusal(status, code, message, retryable)
    }

    /// 只回答，不记日志。没核对过的人也能引出来的回答用它，日志由调用处限着记。
    pub(super) fn refusal(status: u16, code: &str, message: &str, retryable: bool) -> Self {
        let body = ErrorBody {
            code,
            message,
            retryable,
        };
        Self {
            status,
            body: serde_json::to_vec(&body).unwrap_or_default(),
        }
    }
}

pub(crate) const ROUTES: &[Route] = &[
    Route {
        name: "health",
        path: "/external/v1/health",
        scope: None,
        summary: "核对对方就是配过对的 MomoBako，看这把钥匙能做什么。",
        template: None,
        run: health,
    },
    Route {
        name: "repositories.list",
        path: "/external/v1/repositories:list",
        scope: Some(Scope::Collect),
        summary: "列出可接收外部素材的本地仓库，只有编号和名字。",
        template: None,
        run: repositories,
    },
    Route {
        name: "assets.add",
        path: "/external/v1/assets:add",
        scope: Some(Scope::Collect),
        summary: "开始从远程 URL 添加素材到仓库，马上返回编号。",
        template: Some(add_assets_template),
        run: add_assets,
    },
    Route {
        name: "assets.result",
        path: "/external/v1/assets:result",
        scope: Some(Scope::Collect),
        summary: "问一次添加收完没有、收成了什么。",
        template: Some(result_template),
        run: collection_result,
    },
];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Health<'a> {
    version: &'a str,
    ready: bool,
    scopes: &'a [Scope],
    capabilities: Vec<&'a str>,
}

pub(super) fn allowed(route: &Route, scopes: &[Scope]) -> bool {
    route.scope.is_none_or(|scope| scopes.contains(&scope))
}

fn health(call: &Call<'_>) -> Answer {
    Answer::json(
        200,
        &Health {
            version: API_VERSION,
            ready: call.shared.repository_state.ensure_initialized().is_ok(),
            scopes: call.scopes,
            capabilities: ROUTES
                .iter()
                .filter(|route| allowed(route, call.scopes))
                .map(|route| route.name)
                .collect(),
        },
    )
}

/// 只收东西的程序也要知道收到哪个库，但别的都不告诉它。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RepositoryName {
    repo_id: String,
    name: String,
}

fn accepts_additions(summary: &RepositorySummary) -> bool {
    summary.status == "ready"
        && backend_summary_supports_local_write_access(&summary.backend)
        && Path::new(&summary.path).is_absolute()
}

fn repositories(call: &Call<'_>) -> Answer {
    match call.shared.repository_state.list_repositories() {
        Ok(repositories) => {
            let names = repositories
                .into_iter()
                .filter(accepts_additions)
                .map(|summary| RepositoryName {
                    repo_id: summary.repo_id,
                    name: summary.name,
                })
                .collect::<Vec<_>>();
            Answer::json(200, &names)
        }
        Err(error) => Answer::error(503, "notReady", &error, true),
    }
}

fn add_assets_template() -> serde_json::Value {
    serde_json::json!({
        "repoId": "",
        "parentPath": "",
        "items": [{
            "kind": "remoteUrl",
            "url": "https://example.com/image.png",
            "filename": "image.png",
            "pageUrl": "https://example.com/",
            "metadata": { "sourceUrl": "https://example.com/image.png" }
        }]
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Running<'a> {
    request_id: &'a str,
    status: &'static str,
}

/// 一次收集现在怎样，两个接口回得一样。
fn progress(id: &str, collection: &Collection) -> Answer {
    match collection {
        Collection::Running => Answer::json(
            202,
            &Running {
                request_id: id,
                status: "running",
            },
        ),
        Collection::Done(response) => Answer::json(200, response.as_ref()),
    }
}

fn invalid(message: &str) -> Answer {
    Answer::error(400, "invalidInput", message, false)
}

/// 登记一次收集，不等下载。
fn add_assets(call: &Call<'_>) -> Answer {
    let mut payload = match serde_json::from_slice::<ExternalAddAssetRequest>(call.body) {
        Ok(payload) => payload,
        Err(error) => return invalid(&format!("invalid JSON: {error}")),
    };
    let id = match payload.request_id.take() {
        Some(id) if collecting::is_request_id(&id) => id,
        Some(_) => return invalid("requestId needs 8 to 64 letters, digits or hyphens"),
        None => match super::signing::nonce() {
            Ok(nonce) => format!("external-{}-{}", super::now_unix_millis(), &nonce[..16]),
            Err(error) => return Answer::error(503, "notReady", &error, true),
        },
    };
    match collecting::start(call.shared, call.client, id.clone(), payload) {
        Ok(collection) => progress(&id, &collection),
        Err(NotStarted::Busy) => {
            super::log(
                "assetsAddBusy",
                "同时在收的太多，这一次没有接。",
                serde_json::json!({ "limit": super::MAX_COLLECTING }),
            );
            Answer::error(503, "busy", "too many downloads are under way", true)
        }
        Err(NotStarted::Thread(error)) => Answer::error(503, "notReady", &error, true),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResultRequest {
    request_id: String,
}

fn result_template() -> serde_json::Value {
    serde_json::json!({ "requestId": "" })
}

/// 问一次收集怎样了。
fn collection_result(call: &Call<'_>) -> Answer {
    let request = match serde_json::from_slice::<ResultRequest>(call.body) {
        Ok(request) => request,
        Err(error) => return invalid(&format!("invalid JSON: {error}")),
    };
    let id = request.request_id;
    match call.shared.collections.find(call.client, &id) {
        Some(collection) => progress(&id, &collection),
        None => Answer::error(
            404,
            "requestNotFound",
            "no such collection, or its result is no longer kept",
            false,
        ),
    }
}
