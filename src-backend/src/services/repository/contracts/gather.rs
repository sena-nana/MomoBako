//! 收集口的契约：各种入口都写成一个 [`GatherRequest`]，见 `docs/api-design.md` 的 Gather API。

use super::*;

/// 一次收集。几件东西一起进库，算一件事。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatherRequest {
    pub repo_id: String,
    pub parent_path: Option<String>,
    pub method: GatherMethod,
    #[serde(default)]
    pub on_duplicate: DuplicateChoice,
    pub items: Vec<GatherItem>,
}

/// 用户在界面里怎么收的，记进素材的 `collectedBy`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GatherMethod {
    Picker,
    Drop,
    WebDrop,
    Paste,
    Screenshot,
    Download,
    Archive,
}

impl GatherMethod {
    pub(in super::super) fn code(self) -> &'static str {
        match self {
            Self::Picker => "picker",
            Self::Drop => "drop",
            Self::WebDrop => "webDrop",
            Self::Paste => "paste",
            Self::Screenshot => "screenshot",
            Self::Download => "download",
            Self::Archive => "archive",
        }
    }
}

/// 库里已经有一样的了怎么办，整批一种做法。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DuplicateChoice {
    /// 不再收，标签和来历并到已有的那件上。
    #[default]
    Merge,
    /// 都留。
    KeepBoth,
    /// 换掉旧的：内容一样，所以是把旧的连同它的记录挪到新的位置，改成新的名字。
    Replace,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatherItem {
    pub source: GatherSource,
    /// 想叫什么，不写时用来源自己的名字。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// 来历和别的元数据，见文档里的字段。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub metadata: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

/// 东西从哪来。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum GatherSource {
    /// 资源库外面的文件或文件夹，绝对路径。
    Path { path: String },
    /// 先存好的一段字节，剪贴板图片和截屏用。
    Staged { token: String },
    Url {
        url: String,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        headers: BTreeMap<String, String>,
        /// 从网页的一段里认出来的，不是用户自己给的网址。这样的去内网要看在哪个网页上。
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        from_page: bool,
    },
    /// 压缩包里的几项，空的是整个包。
    Archive { path: String, entries: Vec<String> },
    /// 已经在这个资源库里的一项。
    Library { path: String },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatherResponse {
    pub repo_id: String,
    pub parent_path: String,
    pub collected: Vec<GatheredEntry>,
    pub duplicates: Vec<GatherDuplicate>,
    pub failed: Vec<GatherFailure>,
    /// 这件事在操作记录里的编号；什么都没做成时没有。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
}

/// 收进来的一项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatheredEntry {
    /// 是请求里的第几件。
    pub index: usize,
    pub path: String,
    pub asset_id: Option<String>,
    pub is_folder: bool,
}

/// 库里已经有的一项，`path` 是已有的那件在哪。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatherDuplicate {
    pub index: usize,
    pub name: String,
    pub path: String,
    pub asset_id: Option<String>,
    /// 已有那件的缩略图文件，还没生成时没有。
    pub thumbnail_path: Option<String>,
    pub is_folder: bool,
    /// 标签或来历真的并过去了一些。
    pub merged: bool,
    /// 有标签或来历要并，可是已有的是文件夹，没有地方放，没有并。
    #[serde(default)]
    pub unmerged: bool,
    /// 按「换掉旧的」挪过来了。
    pub replaced: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatherFailure {
    pub index: usize,
    pub name: String,
    pub code: String,
    pub reason: String,
    pub retryable: bool,
}

/// 收到哪了，任务弹层显示。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatherProgress {
    pub phase: String,
    pub label: String,
    pub current: u64,
    pub total: u64,
    pub percent: Option<f64>,
}

/// 从网页拖进来的一段里认出来的地址。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DroppedPage {
    pub images: Vec<String>,
    pub links: Vec<String>,
    pub title: Option<String>,
    /// 片段自己写着的网页地址。
    pub page_url: Option<String>,
}

/// 一个文件夹的「收进来就加这些标签」。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderTagsRequest {
    pub repo_id: String,
    pub path: String,
    pub tags: Vec<String>,
}

/// 盯着这台电脑上的一个文件夹，有新文件就收进来。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchRule {
    pub rule_id: String,
    pub repo_id: String,
    /// 收进哪个文件夹。
    pub parent_path: String,
    pub source_path: String,
    pub tags: Vec<String>,
    pub move_original: bool,
    pub paused: bool,
    pub collected_today: usize,
    /// 没能收的原因，好好的时候没有。
    pub problem: Option<String>,
    /// 另一个 MomoBako 正在收，这边等着。
    pub other_process: bool,
}

/// 新建或改一条规则，新建时不写 `ruleId`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchRuleRequest {
    pub rule_id: Option<String>,
    pub repo_id: String,
    pub parent_path: String,
    pub source_path: String,
    pub tags: Vec<String>,
    pub move_original: bool,
    pub paused: bool,
}
