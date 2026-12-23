//! 插件界面调用的请求和响应，合同见 `docs/api-design.md` 的「插件界面调用」。

use serde::{Deserialize, Serialize};

use crate::services::plugin_error::PluginCallError;

/// 界面调用的种类：取数据对应 `ui.data`，事件对应 `ui.event`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PluginUiCallKind {
    Data,
    Event,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginUiEvent {
    pub name: String,
    #[serde(default)]
    pub args: serde_json::Value,
}

/// 宿主发起的界面调用。只给素材编号，快照由后端从资源库里取。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginUiCallRequest {
    pub plugin_id: String,
    pub kind: PluginUiCallKind,
    pub repo_id: String,
    pub ui_id: String,
    pub instance_id: String,
    pub request_id: String,
    #[serde(default)]
    pub asset_id: Option<String>,
    #[serde(default)]
    pub query: Option<serde_json::Value>,
    #[serde(default)]
    pub state: serde_json::Value,
    #[serde(default)]
    pub event: Option<PluginUiEvent>,
}

/// 插件交回的候选动作，由宿主走确认和撤销后执行。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginUiAction {
    pub kind: String,
    pub asset_id: String,
    #[serde(default)]
    pub args: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginUiCallResponse {
    pub instance_id: String,
    pub request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    pub actions: Vec<PluginUiAction>,
    /// 插件自己报告的业务错误；调用本身失败时走 `Err`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<PluginCallError>,
}
