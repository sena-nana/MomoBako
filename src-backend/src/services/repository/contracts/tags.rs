//! 标签管理的契约：标签一览、一个标签用在哪、改名合并删除、颜色和分组。

use super::*;

/// 标签页要的全部。
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TagList {
    /// 按用户排的顺序。
    pub groups: Vec<TagGroupEntry>,
    /// 有素材在用的，和还在组里的；按名字排。
    pub tags: Vec<TagEntry>,
    /// 改到一半的：取消了、断电了，或者有几件没写回来源。正在改的也在里面。
    #[serde(default)]
    pub unfinished: Vec<UnfinishedTagChange>,
}

/// 没做完的一次改名、合并或删除。拿 `change_id` 再跑一次只做剩下的，拿 `operation_id` 撤掉已经改了的。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UnfinishedTagChange {
    pub change_id: String,
    pub operation_id: String,
    pub from: Vec<String>,
    /// 空的是删除。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub into: Option<String>,
    pub failures: Vec<TagChangeFailure>,
}

/// 没改成的一处。素材以外的（标签组、条件、动作写不回来源，监视规则改不了）没有素材编号。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TagChangeFailure {
    pub asset_id: String,
    pub path: String,
    pub error: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TagGroupEntry {
    pub group_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    pub tags: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TagEntry {
    pub name: String,
    /// 几件素材在用，不算回收站里的。
    pub count: usize,
    /// 在哪个组。Eagle 那边一个标签可能在好几个组里，取最前的。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
    /// 自己的颜色，没有时是组的。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// 一个或几个标签用在哪些地方。
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TagUse {
    /// 几件素材在用，不算回收站里的。
    pub count: usize,
    pub trashed_count: usize,
    /// 最近收进来的几件。
    pub samples: Vec<TagSample>,
    /// 条件里有它的智能文件夹。
    pub smart_folders: Vec<NamedItem>,
    /// 收进来就加它的文件夹，写的是路径，最外层是空的。
    pub folders: Vec<String>,
    /// 收进来时加它的监视规则，只有这台电脑上的。
    pub watch_rules: Vec<TagWatchRule>,
    /// 有一步会写它的仓库动作。
    pub actions: Vec<NamedItem>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TagSample {
    pub asset_id: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_path: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NamedItem {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TagWatchRule {
    pub rule_id: String,
    pub source_path: String,
    /// 收进哪个文件夹。
    pub parent_path: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TagDescription {
    pub name: String,
    /// 并进它、改名成它的旧名字。
    #[serde(default)]
    pub old_names: Vec<String>,
    #[serde(flatten)]
    pub used: TagUse,
}

/// 改名、合并或删除，动手以前看会改掉什么。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TagChangePreviewRequest {
    pub repo_id: String,
    pub from: Vec<String>,
    /// 改成哪个；没有就是删掉。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub into: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TagChangePreview {
    /// `from` 用在哪些地方。
    #[serde(flatten)]
    pub used: TagUse,
    /// `from` 和 `into` 都有的，不算回收站里的。
    pub overlap: usize,
    /// 改完以后有 `into` 的，不算回收站里的。
    pub result: usize,
}

/// 用户打的一个名字。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedTag {
    pub name: String,
    /// 它是旧名字，现在叫这个。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_into: Option<String>,
}

/// 改名、合并或删除，长任务 `momobako.tag.change`。
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TagChangeRequest {
    pub repo_id: String,
    #[serde(default)]
    pub from: Vec<String>,
    /// 改成哪个；没有就是删掉。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub into: Option<String>,
    /// `into` 已经有了也要，就是并过去。没说时碰到已经有的不动手。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub merge: bool,
    /// 接着做没做完的一次，名字以那次的为准。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TagChangeResponse {
    pub repo_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    /// 还没做完时才有。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_id: Option<String>,
    /// 这一次改了几件素材。
    pub changed: usize,
    pub failures: Vec<TagChangeFailure>,
}

/// 改一个标签的颜色或分组。没给的不改，给空字符串是去掉。
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TagSaveRequest {
    pub repo_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
}

/// 新建（没有 `group_id`）或改一个标签组。没给的不改，颜色给空字符串是去掉。
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TagGroupSaveRequest {
    pub repo_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// 排第几，从 0 起。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<usize>,
}

/// 改颜色、分组和指向的结果。什么都没变时没有操作编号。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TagEditResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    /// 新建或改的是哪个标签组。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
}
