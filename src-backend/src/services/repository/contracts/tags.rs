//! 标签管理的契约：标签一览、一个标签用在哪、改名合并删除之前先看清楚。

use super::*;

/// 标签页要的全部。
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TagList {
    /// 按用户排的顺序。
    pub groups: Vec<TagGroupEntry>,
    /// 有素材在用的，和还在组里的；按名字排。
    pub tags: Vec<TagEntry>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TagGroupEntry {
    pub group_id: String,
    pub name: String,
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
