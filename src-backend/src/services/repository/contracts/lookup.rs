//! 联网查信息的请求、结果和进度契约（`docs/api-design.md` 的 `assets:lookupMetadata`）。

use super::*;

/// 请一个联网候选源查一批素材。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MetadataLookupRequest {
    pub repo_id: String,
    pub plugin_id: String,
    pub asset_ids: Vec<String>,
    /// 不用缓存里的答复，重新问一次。
    #[serde(default)]
    pub refresh: bool,
}

/// 一个素材查完的结局。
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum LookupOutcome {
    /// 查到了，候选已经存下。
    Found,
    /// 服务答复了，没有匹配的。
    NotFound,
    /// 缺要用来查的字段，什么都没发。
    MissingFields,
    /// 不是这个源管的库类型，什么都没发。
    Unsupported,
    /// 连不上服务。
    NetworkFailed,
    /// 退避重试以后服务仍不让查。
    Throttled,
    /// 插件没有给出能用的答复，或者结果没存下来。
    Failed,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MetadataLookupItem {
    pub asset_id: String,
    pub outcome: LookupOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// 一次查询的结果。取消时照样有结果，没问到的素材不在 `items` 里。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MetadataLookupResponse {
    pub repo_id: String,
    pub plugin_id: String,
    pub items: Vec<MetadataLookupItem>,
    pub cancelled: bool,
}

/// 查询中的进度。`phase` 是 `lookup`，或者被限流等待时的 `waiting`；`label` 是给用户看的一句话。
#[derive(Debug, Serialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LookupProgress {
    pub phase: &'static str,
    pub label: String,
    pub current: u64,
    pub total: u64,
    /// 只查一个文件时没有。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percent: Option<f64>,
}
