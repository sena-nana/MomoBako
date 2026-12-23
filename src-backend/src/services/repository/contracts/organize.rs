//! 按模板整理的契约：预览每个文件的新位置、执行计划、继续或退回。

use super::*;

#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OrganizePreviewRequest {
    pub repo_id: String,
    /// 要整理的文件，资源库里的相对路径。
    pub paths: Vec<String>,
    /// 新位置的模板，占位符写字段的键，例如 `音乐/{artist}/{title}`。
    pub template: String,
}

/// 预览里一个文件的去向。
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum OrganizePreviewStatus {
    /// 会移动。
    Move,
    /// 目标被占、和别的文件撞名或者不能移动，留在原处。
    Conflict,
    /// 模板要的字段没有值，留在原处。
    Missing,
    /// 已经在目标位置。
    Unchanged,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OrganizePreviewItem {
    pub path: String,
    pub status: OrganizePreviewStatus,
    /// 按模板算出的新位置，算不出时没有。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_path: Option<String>,
    /// 缺的字段的键，按模板里的先后。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_fields: Vec<String>,
    /// 冲突的原因，给人看的一句话。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// 预览时文件的大小和修改时间，执行时交回来核对文件没有变。
    pub size_bytes: i64,
    pub modified_at: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OrganizePreviewResponse {
    pub repo_id: String,
    /// 和请求里的 `paths` 同一次序，重复的只留一个。
    pub items: Vec<OrganizePreviewItem>,
}

/// 用户在预览里确认要移动的一个文件。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeConfirmedItem {
    pub path: String,
    pub to_path: String,
    pub size_bytes: i64,
    pub modified_at: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeRunRequest {
    pub repo_id: String,
    pub template: String,
    pub items: Vec<OrganizeConfirmedItem>,
}

/// 对一份已经存库的计划做什么。
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum OrganizePlanAction {
    /// 接着做完；停在退回中的计划接着退回。
    Continue,
    /// 整批退回原处。
    Undo,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OrganizePlanRequest {
    pub repo_id: String,
    pub plan_id: String,
    pub action: OrganizePlanAction,
}

/// 计划的状态。
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum OrganizePlanStatus {
    /// 正在移动，或者移到一半停下了。
    Running,
    /// 做完了，还可以整批退回。
    Done,
    /// 正在退回，或者退到一半停下了。
    Undoing,
    /// 全部退回了。
    Undone,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OrganizePlanSummary {
    pub repo_id: String,
    pub plan_id: String,
    pub template: String,
    pub status: OrganizePlanStatus,
    /// 计划里一共几个文件。
    pub total: usize,
    /// 现在已经在新位置的有几个。
    pub moved: usize,
    pub created_at: String,
    pub updated_at: String,
}

/// 执行、继续或退回的结果。`moved` 是这份计划里这一次方向上做成了的全部文件。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeResult {
    pub repo_id: String,
    pub plan_id: String,
    pub status: OrganizePlanStatus,
    pub moved: Vec<FileRenamed>,
    pub failures: Vec<FileRenameFailure>,
}

/// 整理进行中报的进度。
#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeProgress {
    pub phase: String,
    pub label: String,
    pub current: usize,
    pub total: usize,
    pub percent: f32,
}
