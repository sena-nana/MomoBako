//! 按元数据浏览的契约：范围、分面、分组，以及播放和阅读进度。
//!
//! 字段都写成一个字符串：元数据键，或内置的 `extension`、`tags`；日期字段可以加 `:year`、`:month`
//! 按年、按月归并，例如 `shotAt:month`。

use super::*;

/// 一次统计或列出的范围：连同子文件夹里的文件，不含文件夹和回收站。
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EntryScope {
    pub repo_id: String,
    /// 筛选条件。最外层写 `asset.folder within` 就是只看那个文件夹。
    #[serde(default, rename = "where")]
    pub condition: Condition,
    /// 只看这个合集里的。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FacetRequest {
    pub scope: EntryScope,
    pub fields: Vec<String>,
    /// 每个字段最多给几个取值，空着时全给。
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FacetValue {
    pub value: String,
    pub count: usize,
}

/// 一个字段的取值。统计时不算这个字段自己的条件，所以还能改选别的值。
#[derive(Debug, Serialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Facet {
    pub key: String,
    pub values: Vec<FacetValue>,
    /// 一共有几种取值，可能多于 `values`。
    pub distinct: usize,
    /// 范围里没有这个字段的文件数。
    pub missing: usize,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FacetResponse {
    pub repo_id: String,
    /// 满足全部条件的文件数。
    pub total: usize,
    pub facets: Vec<Facet>,
}

/// 看一个字段：条件编辑时列取值、画分布。`scope` 里不带正在编辑的那一条。
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FieldProfileRequest {
    pub scope: EntryScope,
    /// 条件里写的字段名，保留字段和元数据键都行。
    pub field: String,
    /// 最多给几个取值，空着时全给。
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FieldProfile {
    pub repo_id: String,
    pub field: String,
    /// 范围里的文件数。
    pub total: usize,
    /// 取值从多到少；数值和时间的保留字段没有。
    pub values: Vec<FacetValue>,
    pub distinct: usize,
    /// 没有这个字段的文件数。
    pub missing: usize,
    /// 数值的分布；不是数值、或只有一种数时没有。
    pub spread: Option<NumberSpread>,
}

/// 数值分成几段，`counts[i]` 是 `bounds[i]` 到 `bounds[i + 1]` 之间的文件数。
#[derive(Debug, Serialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NumberSpread {
    pub bounds: Vec<f64>,
    pub counts: Vec<usize>,
    /// 一段只装一个整数，`bounds[i]` 就是那个数。
    pub one_by_one: bool,
    pub min: f64,
    pub max: f64,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct GroupRequest {
    pub scope: EntryScope,
    /// 第一个字段决定分组，没有值的文件算进 `missing`；后面的字段只用来分开同名的组。
    pub group_by: Vec<String>,
    /// 组名取哪个字段里最常见的值；空着或组里都没有时用第一个分组字段。
    #[serde(default)]
    pub title: Option<String>,
    /// 每组还要带上哪些字段。
    #[serde(default)]
    pub subtitle: Vec<String>,
    /// `name`、`count` 或 `subtitle` 里的一个字段。空着时按名称。
    #[serde(default)]
    pub sort: Option<SearchSort>,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// 组里一个字段的取值：最常见的那个，和一共有几种。
#[derive(Debug, Serialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GroupFieldValue {
    pub value: String,
    pub distinct: usize,
}

#[derive(Debug, Serialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EntryGroup {
    /// 组的标识，原样交回 `GroupSelection` 就能列出组里的文件。
    pub group_id: String,
    pub label: String,
    pub count: usize,
    /// 组里各文件 `durationMs` 的和，都没有时长时为 0。
    pub total_duration_ms: u64,
    pub fields: BTreeMap<String, GroupFieldValue>,
    /// 组里有哪些扩展名，小写、不重复。
    pub extensions: Vec<String>,
    /// 代表文件：有缩略图的排在前面。
    pub cover_path: String,
    pub cover_thumbnail_path: Option<String>,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GroupResponse {
    pub repo_id: String,
    pub groups: Vec<EntryGroup>,
    pub total_groups: usize,
    /// 范围里的文件数。
    pub total: usize,
    /// 没有分组字段的文件数。
    pub missing: usize,
}

/// 选中的几组，只说是哪几组：成员用到的时候现查，和点进组看到的一样。
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChosenGroups {
    /// 组是在哪个范围里分出来的，和 `GroupRequest` 的一样。
    #[serde(default, rename = "where")]
    pub condition: Condition,
    pub group_by: Vec<String>,
    /// 组名取哪个字段，空着时是第一个分组字段。
    #[serde(default)]
    pub title: Option<String>,
    /// 按用户看到的次序。
    pub group_ids: Vec<String>,
    /// 组里文件的次序，和 `ScopeEntriesRequest` 的一样。
    #[serde(default)]
    pub sort: Vec<SearchSort>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GroupsSummaryRequest {
    pub repo_id: String,
    #[serde(default)]
    pub groups: ChosenGroups,
    /// 单独选的素材，和组里的合在一起数，重复的只数一次。
    #[serde(default)]
    pub asset_ids: Vec<String>,
    /// 正在看的文件夹，见 `EntryList::folder`。
    #[serde(default)]
    pub folder: String,
}

/// 选中的合起来有多少，同时在几组里的只数一次。
#[derive(Debug, Serialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GroupsSummary {
    /// 文件数；代表整个文件夹的按里面的文件数。
    pub files: usize,
    pub bytes: u64,
    pub shapes: Vec<GroupShape>,
}

/// 扩展名和尺寸都一样的合成一条，估导出以后的大小用。
#[derive(Debug, Serialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GroupShape {
    /// 小写。代表整个文件夹的为空。
    pub extension: String,
    pub folder: bool,
    /// 没有尺寸时为 0。
    pub width: u32,
    pub height: u32,
    pub files: usize,
    pub bytes: u64,
}

/// 选中的一组。`group_id` 为空时是没有分组字段的那些文件。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GroupSelection {
    pub group_by: Vec<String>,
    pub group_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScopeEntriesRequest {
    pub scope: EntryScope,
    #[serde(default)]
    pub group: Option<GroupSelection>,
    /// 和目录列表同一套字段，依次比较。都空着时按路径。
    #[serde(default)]
    pub sort: Vec<SearchSort>,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// 播放或阅读到哪里了。不进修改历史，也不增加素材版本。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AssetProgress {
    /// `inProgress` 或 `finished`。
    pub status: String,
    pub percent: f64,
    pub position_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    /// 不按时间走的位置，例如书的章节。
    pub position_label: Option<String>,
    pub last_opened_at: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ProgressRecordRequest {
    pub repo_id: String,
    pub asset_id: String,
    pub percent: f64,
    #[serde(default)]
    pub position_ms: Option<u64>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub position_label: Option<String>,
    #[serde(default)]
    pub finished: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ProgressMarkRequest {
    pub repo_id: String,
    pub asset_ids: Vec<String>,
    /// `finished` 标为已完成；`restart` 清掉进度，下次从头开始。
    pub action: String,
}

/// 读「继续」列表。
#[derive(Debug, Deserialize, Clone, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ContinueListRequest {
    pub repo_id: String,
    /// 最多给几个，不写或写 0 是 200 个。
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ContinueEntry {
    pub entry: FileBrowserEntry,
    pub progress: AssetProgress,
}
