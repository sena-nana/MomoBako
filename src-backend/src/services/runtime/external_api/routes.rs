//! 路由表：名字、路径、要什么范围、参数样例，和交给哪个函数。
//!
//! 文档和测试都从这张表来（`default_api_definitions`），加一条接口只改这里和合同文档。

use super::clients::{Scope, StoredClient};
use super::{Shared, API_VERSION};
use crate::services::repository::{
    backend_summary_supports_local_write_access, ExternalAddAssetRequest, ExternalGate,
    ExternalRequestError, RepositorySummary,
};
use serde::Serialize;
use std::fs::File;
use std::path::Path;
use std::sync::MutexGuard;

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
    pub(super) shared: &'a Shared,
    /// 内置调试页没有对应的程序。
    pub(super) client: Option<&'a StoredClient>,
    pub(super) scopes: &'a [Scope],
    pub(super) body: &'a [u8],
}

/// 要发回去的状态和正文，以及这次收进来几件。
pub(super) struct Answer {
    pub(super) status: u16,
    pub(super) body: Vec<u8>,
    pub(super) collected: usize,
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
            Ok(body) => Self {
                status,
                body,
                collected: 0,
            },
            Err(error) => Self::error(500, "internalError", &error.to_string(), false),
        }
    }

    pub(super) fn error(status: u16, code: &str, message: &str, retryable: bool) -> Self {
        let body = ErrorBody {
            code,
            message,
            retryable,
        };
        if status >= 500 {
            super::log(
                "requestFailed",
                "外部程序的请求处理失败。",
                serde_json::json!({ "status": status, "code": code, "message": message }),
            );
        }
        Self {
            status,
            body: serde_json::to_vec(&body).unwrap_or_default(),
            collected: 0,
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
        summary: "从远程 URL 添加素材到仓库。",
        template: Some(add_assets_template),
        run: add_assets,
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
        "client": {
            "id": "momobako.api-playground",
            "name": "API Playground",
            "version": "0.1.0"
        },
        "items": [{
            "kind": "remoteUrl",
            "url": "https://example.com/image.png",
            "filename": "image.png",
            "metadata": { "sourceUrl": "https://example.com/image.png" }
        }]
    })
}

/// 收东西的一次请求：发起的程序断开、服务停了就不再下载，也不入库。
impl<'a> ExternalGate for Call<'a> {
    type Permit = (MutexGuard<'a, ()>, File);

    fn wanted(&self) -> Result<(), ExternalRequestError> {
        if self.shared.stopped() {
            return Err(ExternalRequestError {
                code: "notReady",
                message: "MomoBako is closing".to_string(),
                retryable: true,
            });
        }
        let Some(client) = self.client else {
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
        let writing = self
            .shared
            .write_lock
            .lock()
            .map_err(|_| not_ready("repository write lock poisoned".to_string()))?;
        let importing = self.shared.importing().map_err(not_ready)?;
        self.wanted()?;
        Ok((writing, importing))
    }
}

fn not_ready(message: String) -> ExternalRequestError {
    ExternalRequestError {
        code: "notReady",
        message,
        retryable: true,
    }
}

fn add_assets(call: &Call<'_>) -> Answer {
    let payload = match serde_json::from_slice::<ExternalAddAssetRequest>(call.body) {
        Ok(payload) => payload,
        Err(error) => {
            return Answer::error(
                400,
                "invalidInput",
                &format!("invalid JSON: {error}"),
                false,
            )
        }
    };
    // 下载可能很久，不能让它们把连接名额占满。
    let Ok(_collecting) = call.shared.collecting.try_acquire() else {
        super::log(
            "assetsAddBusy",
            "同时在收的太多，这一次没有接。",
            serde_json::json!({ "limit": super::MAX_COLLECTING }),
        );
        return Answer::error(503, "busy", "too many downloads are under way", true);
    };
    let request_id = match super::signing::nonce() {
        Ok(nonce) => format!("external-{}-{}", super::now_unix_millis(), &nonce[..16]),
        Err(error) => return Answer::error(503, "notReady", &error, true),
    };
    let response = call
        .shared
        .repository_state
        .add_external_assets(request_id, payload, call);
    if !response.failed.is_empty() {
        super::log(
            "assetsAddFailed",
            "外部程序添加资源存在失败项。",
            serde_json::json!({
                "requestId": response.request_id,
                "clientId": call.client.map(|client| client.client_id.as_str()),
                "status": response.status,
                "total": response.summary.total,
                "imported": response.imported.len(),
                "failed": response.failed.len(),
            }),
        );
    }
    let status = if response.status == "failed" {
        422
    } else {
        200
    };
    Answer {
        collected: response.imported.len(),
        ..Answer::json(status, &response)
    }
}
