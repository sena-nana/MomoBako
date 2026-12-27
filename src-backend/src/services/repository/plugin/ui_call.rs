//! 插件界面调用的入口检查：来源、声明、素材归属、敏感字段、大小和响应格式。
//!
//! 合同见 `docs/api-design.md` 的「插件界面调用」。执行、时限和取消在 `services/mutsuki_host/ui_lane.rs`。

use super::*;
use crate::services::mutsuki_host::PluginUiCancellation;
use crate::services::plugin_error::*;
use crate::services::plugin_permissions::{
    check_ui_action, check_ui_asset, find_key, is_credential_key, normalized_method,
};
use crate::services::repository::progress::overlay_asset_progress;

use super::ui_repository::{ensure_registered, read_repository, UiCallLimit};

/// 一次界面调用的总时限，从进入后端算起。
pub const PLUGIN_UI_CALL_TIMEOUT: Duration = Duration::from_secs(3);
/// 请求载荷的上限（JSON 字节数）。
pub const PLUGIN_UI_REQUEST_LIMIT: usize = 256 * 1024;

/// 由宿主自己处理、不经过插件后端的内置事件。
const HOST_EVENTS: [&str; 5] = ["open", "play", "select", "filter", "refresh"];
/// 来源配置和资源库位置的键名，界面请求里任何一层都不能出现。
const SOURCE_KEYS: [&str; 4] = ["config", "backendconfig", "sourceconfig", "reporoot"];

/// 执行一次界面调用。先做全部检查，任何一项不过都不会发给插件。
pub(in super::super) fn call_plugin_ui(
    state: &RepositoryState,
    request: PluginUiCallRequest,
    cancellation: &PluginUiCancellation,
) -> Result<PluginUiCallResponse, PluginCallError> {
    let limit = UiCallLimit {
        deadline: std::time::Instant::now() + PLUGIN_UI_CALL_TIMEOUT,
        cancellation,
    };
    let context = serde_json::json!({
        "pluginId": request.plugin_id,
        "repoId": request.repo_id,
        "uiId": request.ui_id,
        "kind": request.kind,
        "event": request.event.as_ref().map(|event| event.name.clone()),
    });
    let result = run(state, request, &limit);
    match &result {
        // 取消是宿主自己要的，不算问题。
        Err(error) if error.code != UI_CANCELLED => {
            let mut context = context;
            context["code"] = serde_json::json!(error.code);
            context["error"] = serde_json::json!(error.message);
            crate::app_log!(
                "warn",
                "plugin.runtime",
                "uiCallFailed",
                "插件界面调用失败。",
                context
            );
        }
        _ => {}
    }
    result
}

fn run(
    state: &RepositoryState,
    mut request: PluginUiCallRequest,
    limit: &UiCallLimit<'_>,
) -> Result<PluginUiCallResponse, PluginCallError> {
    // 设置界面的草稿和配置字段同名，字段可以叫 token、password。这些值不交给界面调用，其余照常。
    if let Some(state) = request.state.as_object_mut() {
        state.retain(|key, _| !is_credential_key(key));
    }
    validate_request(&request)?;
    limit.check()?;
    let catalog = plugin_catalog(&state.root);
    let manifest = catalog
        .resolved_manifest(&request.plugin_id)
        .ok_or_else(|| {
            PluginCallError::new(
                PLUGIN_UNAVAILABLE,
                format!("插件未注册：{}", request.plugin_id),
            )
        })?;
    let method = ensure_ui_backend(&manifest, request.kind)?;
    if let Some(error) = manifest_call_block_error(&manifest) {
        return Err(error);
    }

    let asset = match request.asset_id.as_deref() {
        Some(asset_id) => {
            check_ui_asset(&manifest, method)?;
            Some(asset_snapshot(
                state,
                &catalog,
                &request.repo_id,
                asset_id,
                limit,
            )?)
        }
        None => {
            // 没有带素材的调用也要确认资源库存在，插件会按 repoId 组织自己的数据。
            ensure_registered(state, &request.repo_id, limit)?;
            None
        }
    };
    let payload = request_payload(&request, asset);
    let size = payload.to_string().len();
    if size > PLUGIN_UI_REQUEST_LIMIT {
        return Err(PluginCallError::new(
            UI_INVALID_REQUEST,
            format!("界面请求 {size} 字节，上限 {PLUGIN_UI_REQUEST_LIMIT} 字节"),
        ));
    }
    let output = mutsuki_host::call_plugin_ui(
        &manifest.plugin_id,
        method,
        payload,
        limit.deadline,
        limit.cancellation,
    )?;
    parse_response(state, &manifest, &request, output, limit)
}

/// 只看请求本身就能判断的错误。
fn validate_request(request: &PluginUiCallRequest) -> Result<(), PluginCallError> {
    let invalid = |message: String| Err(PluginCallError::new(UI_INVALID_REQUEST, message));
    for (name, value) in [
        ("pluginId", &request.plugin_id),
        ("repoId", &request.repo_id),
        ("uiId", &request.ui_id),
        ("instanceId", &request.instance_id),
        ("requestId", &request.request_id),
    ] {
        if value.trim().is_empty() {
            return invalid(format!("{name} 不能为空"));
        }
    }
    match (request.kind, request.event.as_ref()) {
        (PluginUiCallKind::Data, Some(_)) => return invalid("取数据的请求不能带 event".into()),
        (PluginUiCallKind::Event, None) => return invalid("事件请求缺少 event".into()),
        (PluginUiCallKind::Event, Some(event)) => {
            if event.name.trim().is_empty() {
                return invalid("event.name 不能为空".into());
            }
            if HOST_EVENTS.contains(&event.name.trim()) {
                return invalid(format!("{} 由宿主处理，不经过插件后端", event.name.trim()));
            }
        }
        (PluginUiCallKind::Data, None) => {}
    }
    let parts = [
        ("query", request.query.as_ref()),
        ("state", Some(&request.state)),
        (
            "event.args",
            request.event.as_ref().map(|event| &event.args),
        ),
    ];
    for (name, value) in parts {
        if let Some(key) = value.and_then(forbidden_key) {
            return invalid(format!("{name} 里不能有来源配置或凭据字段：{key}"));
        }
    }
    Ok(())
}

/// 找出任意一层里的来源配置或凭据键。
pub(super) fn forbidden_key(value: &serde_json::Value) -> Option<&str> {
    find_key(value, &|key, _| is_forbidden_key(key))
}

pub(super) fn is_forbidden_key(key: &str) -> bool {
    SOURCE_KEYS.contains(&key.to_ascii_lowercase().as_str()) || is_credential_key(key)
}

/// 插件能不能接这种界面调用，能就返回方法名。
///
/// 来源只看宿主读包时写入的 `provenance` 和 `trustLevel`：官方包和经过包校验的用户包可以，
/// 没校验过的旧包和目录不行。
fn ensure_ui_backend(
    manifest: &PluginManifest,
    kind: PluginUiCallKind,
) -> Result<&'static str, PluginCallError> {
    let (section, method) = match kind {
        PluginUiCallKind::Data => ("data", "ui.data"),
        PluginUiCallKind::Event => ("event", "ui.event"),
    };
    if !matches!(manifest.runtime.as_str(), "native-dylib" | "process") {
        return Err(PluginCallError::new(
            UI_UNSUPPORTED,
            format!("{} 没有后端，不能响应界面调用", manifest.plugin_id),
        ));
    }
    let provenance = (
        manifest.provenance.as_deref(),
        manifest.trust_level.as_deref(),
    );
    let verified = matches!(
        provenance,
        (Some("bundled"), Some("trusted")) | (Some("user-installed"), Some("untrusted"))
    );
    if !verified {
        return Err(PluginCallError::new(
            UI_UNTRUSTED,
            format!("{} 没有经过包校验，不能响应界面调用", manifest.plugin_id),
        ));
    }
    let declared = manifest
        .contributes
        .get("uiHandler")
        .and_then(|handler| handler.get(section)?.get("action")?.as_str())
        .is_some_and(|action| normalized_method(action) == method);
    if !declared {
        return Err(PluginCallError::new(
            UI_UNSUPPORTED,
            format!(
                "{} 没有在 contributes.uiHandler.{section} 声明 {method}",
                manifest.plugin_id
            ),
        ));
    }
    Ok(method)
}

/// 从资源库现查素材并做成快照。只给合同列出的字段，来源载荷、绝对路径和未声明的元数据都不带；
/// 字段任何一层带着来源配置或凭据键时整个字段不给。
fn asset_snapshot(
    state: &RepositoryState,
    catalog: &PluginCatalog,
    repo_id: &str,
    asset_id: &str,
    limit: &UiCallLimit<'_>,
) -> Result<serde_json::Value, PluginCallError> {
    let found = read_repository(state, repo_id, limit, |tx, library| {
        let Some(summary) = active_asset(tx, library, asset_id)? else {
            return Ok(None);
        };
        let mut metadata = load_metadata_map_from_transaction(tx, asset_id)?;
        overlay_asset_progress(tx, asset_id, &mut metadata)?;
        Ok(Some((summary, metadata)))
    })?;
    let (summary, metadata) = found.ok_or_else(|| asset_not_found(repo_id, asset_id))?;
    let kind = catalog.asset_kinds.resolve(&summary.extension, &metadata);
    let fields = declared_fields(catalog, kind.as_deref())
        .into_iter()
        .filter(|key| !is_forbidden_key(key))
        .filter_map(|key| {
            let value = metadata
                .get(&key)
                .filter(|value| !value.is_null() && forbidden_key(value).is_none())?;
            Some((key, value.clone()))
        })
        .collect::<serde_json::Map<_, _>>();
    Ok(serde_json::json!({
        "id": summary.asset_id,
        "kind": kind,
        "name": display_name(&summary.filename, &summary.extension),
        "extension": summary.extension,
        "size": summary.size_bytes,
        "modifiedAt": summary.modified_at,
        "rating": metadata.get("rating"),
        "tags": summary.tags,
        "progress": metadata.get("progressPercent"),
        "fields": fields,
    }))
}

/// 显示名：文件名以素材的扩展名结尾时去掉这一段，和界面里的标题一样。
pub(super) fn display_name<'a>(filename: &'a str, extension: &str) -> &'a str {
    let name = filename.trim();
    let extension = extension.trim().trim_start_matches('.');
    name.rsplit_once('.')
        .filter(|(stem, tail)| !stem.is_empty() && tail.eq_ignore_ascii_case(extension))
        .map_or(name, |(stem, _)| stem)
}

/// 取属于这个资源库、没有删除的素材。
pub(super) fn active_asset(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    asset_id: &str,
) -> Result<Option<AssetSummary>, rusqlite::Error> {
    Ok(load_asset_summary_from_transaction(tx, repo_id, asset_id)?
        .filter(|summary| summary.status != "deleted"))
}

pub(super) fn asset_not_found(repo_id: &str, asset_id: &str) -> PluginCallError {
    PluginCallError::new(
        UI_ASSET_NOT_FOUND,
        format!("素材不在资源库 {repo_id} 里：{asset_id}"),
    )
}

/// 这个类型在 `libraryKind.fields` 里声明的字段。同名类型取第一个启用的插件，和类型判定一致。
fn declared_fields(catalog: &PluginCatalog, kind: Option<&str>) -> Vec<String> {
    let Some(kind) = kind else {
        return Vec::new();
    };
    catalog
        .registrations
        .values()
        .filter(|entry| entry.manifest.enabled)
        .filter_map(|entry| entry.manifest.contributes.get("libraryKind"))
        .find(|declared| {
            declared
                .get("id")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                == Some(kind)
        })
        .and_then(|declared| declared.get("fields")?.as_array())
        .into_iter()
        .flatten()
        .filter_map(|field| field.as_str().map(str::to_string))
        .collect()
}

fn request_payload(
    request: &PluginUiCallRequest,
    asset: Option<serde_json::Value>,
) -> serde_json::Value {
    let state = if request.state.is_null() {
        serde_json::json!({})
    } else {
        request.state.clone()
    };
    let mut payload = serde_json::json!({
        "repoId": request.repo_id,
        "uiId": request.ui_id,
        "instanceId": request.instance_id,
        "requestId": request.request_id,
        "state": state,
    });
    if let Some(asset) = asset {
        payload["asset"] = asset;
    }
    if let Some(query) = &request.query {
        payload["query"] = query.clone();
    }
    if let Some(event) = &request.event {
        payload["event"] = serde_json::json!({ "name": event.name.trim(), "args": event.args });
    }
    payload
}

/// 插件响应的外形，多出来的字段忽略。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawUiResponse {
    #[serde(default)]
    instance_id: Option<String>,
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    data: Option<serde_json::Value>,
    #[serde(default)]
    actions: Option<Vec<super::ui_actions::RawAction>>,
    #[serde(default)]
    error: Option<RawUiError>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawUiError {
    Text(String),
    Detail {
        #[serde(default)]
        code: Option<String>,
        message: String,
    },
}

/// 校验插件的响应：过期的丢弃，候选动作要有权限，素材必须属于当前资源库。
fn parse_response(
    state: &RepositoryState,
    manifest: &PluginManifest,
    request: &PluginUiCallRequest,
    output: serde_json::Value,
    limit: &UiCallLimit<'_>,
) -> Result<PluginUiCallResponse, PluginCallError> {
    let invalid = |message: String| PluginCallError::new(UI_INVALID_RESPONSE, message);
    let raw = serde_json::from_value::<RawUiResponse>(output)
        .map_err(|error| invalid(format!("插件的界面响应不合合同：{error}")))?;
    let stale = |echoed: &Option<String>, expected: &String| {
        echoed.as_ref().is_some_and(|echoed| echoed != expected)
    };
    if stale(&raw.instance_id, &request.instance_id) || stale(&raw.request_id, &request.request_id)
    {
        return Err(PluginCallError::new(
            UI_STALE_RESPONSE,
            "插件交回的是别的请求的响应，已丢弃",
        ));
    }
    let raw_actions = raw.actions.unwrap_or_default();
    // 取数据是宿主自己发起的，用户没有操作，不能借它弹确认框。
    if request.kind == PluginUiCallKind::Data && !raw_actions.is_empty() {
        return Err(invalid("取数据的响应不能带候选动作".into()));
    }
    for action in &raw_actions {
        check_ui_action(manifest, &action.kind)
            .ok_or_else(|| invalid(format!("不认识的候选动作：{}", action.kind)))??;
    }
    let actions = super::ui_actions::plan(state, &request.repo_id, raw_actions, limit)?;
    Ok(PluginUiCallResponse {
        instance_id: request.instance_id.clone(),
        request_id: request.request_id.clone(),
        data: raw.data,
        actions,
        error: raw.error.map(|error| match error {
            RawUiError::Text(message) => PluginCallError::new(PLUGIN_CALL_FAILED, message),
            RawUiError::Detail { code, message } => {
                PluginCallError::new(code.as_deref().unwrap_or(PLUGIN_CALL_FAILED), message)
            }
        }),
    })
}
