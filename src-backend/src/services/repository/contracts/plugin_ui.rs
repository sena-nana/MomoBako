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

/// 候选动作的种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PluginUiActionKind {
    #[serde(rename = "metadata.update")]
    UpdateMetadata,
    #[serde(rename = "entry.rename")]
    Rename,
    #[serde(rename = "entry.move")]
    Move,
}

/// 一个候选动作要改的一处。重命名的 `field` 是 `name`（不带扩展名），移动的是 `directory`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginUiChange {
    pub field: String,
    pub before: serde_json::Value,
    pub after: serde_json::Value,
}

/// 校验过、还没执行的候选动作：已经查出现在的值，宿主拿它给用户确认，确认后原样交回来执行。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginUiAction {
    pub kind: PluginUiActionKind,
    pub asset_id: String,
    /// 素材的显示名和路径，确认时写给用户看。
    pub name: String,
    pub path: String,
    pub changes: Vec<PluginUiChange>,
}

/// 执行成功的一个动作。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginUiDone {
    pub action: PluginUiAction,
    /// 做完以后素材的编号和路径。非本地资源库改路径会换编号。
    pub asset_id: String,
    pub path: String,
}

/// 执行一批动作的结果。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginUiActionsResult {
    pub done: Vec<PluginUiDone>,
    /// 没做成的：素材名和原因。
    pub failures: Vec<String>,
    /// 这一批在操作记录里的编号，撤销用；一个也没做成时没有。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginUiCallResponse {
    pub instance_id: String,
    pub request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    /// 本来就是这样的动作已经去掉。
    pub actions: Vec<PluginUiAction>,
    /// 插件自己报告的业务错误；调用本身失败时走 `Err`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<PluginCallError>,
}
