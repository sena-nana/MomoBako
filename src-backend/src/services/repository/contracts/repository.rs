//! 播放会话、任务进度、仓库与资源摘要、播放列表、搜索结果、仓库概览与仓库动作的契约。

use super::*;

/// Core-owned playlist playback state shared by the services and the Nana host.
#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackSessionState {
    pub session_id: String,
    pub repo_id: String,
    pub playlist_id: String,
    pub playlist_item_id: Option<String>,
    pub status: String,
    pub current_time_ms: u64,
    pub duration_ms: Option<u64>,
    pub volume: f32,
    pub can_seek: bool,
    pub can_volume: bool,
    pub error: Option<String>,
    pub updated_at: String,
}

/// Stable projection of a long-running task progress event.
#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TaskProgressSnapshot {
    pub task_id: String,
    pub protocol_id: String,
    pub status: String,
    pub phase: Option<String>,
    pub label: Option<String>,
    pub current: Option<u64>,
    pub total: Option<u64>,
    pub percent: Option<f32>,
    pub error: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryBackendSummary {
    pub plugin_id: String,
    pub kind: String,
    pub name: String,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RepositorySummary {
    pub repo_id: String,
    pub name: String,
    pub path: String,
    pub backend: RepositoryBackendSummary,
    pub status: String,
    pub asset_count: i64,
    pub updated_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_cache: Option<RepositoryLocalCacheStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authentication: Option<RepositoryAuthenticationStatus>,
    /// 是哪一个资源库，删除时原样带回来核对。文件夹里从来没有写过创建时间时为空。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<LibraryStamp>,
    /// 整库同步完整做完过一次，可以先显示上次的内容。没接上的、打不开的都算没有。
    #[serde(default)]
    pub synced: bool,
}

/// 是哪一个资源库：文件夹里写着的编号和创建时间。只用来核对，请求里认资源库还是用 `repoId`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryStamp {
    pub library_id: String,
    pub created_at: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryLocalCacheStatus {
    pub required: bool,
    pub path: Option<String>,
    pub status: String,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AssetSummary {
    pub asset_id: String,
    pub repo_id: String,
    pub path: String,
    pub filename: String,
    pub extension: String,
    pub size_bytes: i64,
    pub size_label: String,
    pub status: String,
    pub modified_at: String,
    pub last_accessed_at: Option<String>,
    /// 收集进资源库的时间，元数据 `addedToLibraryAt`。
    #[serde(default)]
    pub added_to_library_at: Option<String>,
    pub version: i64,
    pub tags: Vec<String>,
    pub thumbnail_path: Option<String>,
    pub hardlink_group_id: Option<String>,
    pub hardlink_state: Option<String>,
    pub is_virtual: bool,
    pub provider_id: Option<String>,
    pub provider_item_id: Option<String>,
    pub source_payload: Option<serde_json::Value>,
    pub local_absolute_path: Option<String>,
    /// 这个文件代表的整个文件夹；普通文件没有。
    #[serde(default)]
    pub work_folder: Option<WorkFolder>,
    /// 藏在当成一件的文件夹里，看整个库时不单独列出来。
    #[serde(default)]
    pub within_work: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryAuthenticationStatus {
    pub required: bool,
    pub logged_in: bool,
    pub login_expired: bool,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FolderSummary {
    pub path: String,
    pub label: String,
    pub asset_count: i64,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryShortcut {
    pub shortcut_id: String,
    pub label: String,
    pub target_kind: String,
    pub target_path: Option<String>,
    pub target_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryTagGroup {
    pub tag_group_id: String,
    pub name: String,
    pub tags: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SourceTrashEntry {
    pub trash_path: String,
    pub original_path: String,
    pub kind: String,
    pub deleted_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_asset_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistPlayerContribution {
    pub player_type_id: String,
    pub label: String,
    pub file_class: String,
    pub supported_extensions: Vec<String>,
    pub supports_seek: bool,
    pub supports_volume: bool,
    pub supports_preview_navigation: bool,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistSummary {
    pub playlist_id: String,
    pub repo_id: String,
    pub name: String,
    pub player_type_id: String,
    pub player_plugin_id: String,
    pub player_label: String,
    pub file_class: String,
    pub item_count: i64,
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistItem {
    pub playlist_item_id: String,
    pub playlist_id: String,
    pub asset_id: String,
    pub path: String,
    pub filename: String,
    pub extension: String,
    pub thumbnail_path: Option<String>,
    pub status: String,
    pub status_reason: Option<String>,
    pub sort_order: i64,
    pub added_at: String,
    pub is_virtual: bool,
    pub provider_id: Option<String>,
    pub provider_item_id: Option<String>,
    pub source_payload: Option<serde_json::Value>,
    pub metadata: Option<serde_json::Value>,
    pub local_absolute_path: Option<String>,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistDetail {
    pub playlist: PlaylistSummary,
    pub items: Vec<PlaylistItem>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FolderMetadata {
    pub protected: bool,
    pub password_tip: Option<String>,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MetadataEntry {
    pub key: String,
    pub value_type: String,
    pub value: serde_json::Value,
    pub version: i64,
    pub updated_at: String,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RevisionEntry {
    pub revision_id: String,
    pub asset_id: String,
    pub timestamp: String,
    pub operation: String,
    pub before: serde_json::Value,
    pub after: serde_json::Value,
    pub source: String,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AssetDetail {
    pub summary: AssetSummary,
    /// 主类型，规则和文件列表里的 `assetKind` 一样。
    pub asset_kind: Option<String>,
    pub metadata: Vec<MetadataEntry>,
    pub revisions: Vec<RevisionEntry>,
    /// 这个窗口的上一件能撤销的事动过这个素材。
    pub can_undo: bool,
    /// 下一件能重做的事动过这个素材。
    pub can_redo: bool,
    /// 播放或阅读到哪里了，没打开过时没有。
    pub progress: Option<AssetProgress>,
}

/// 一个素材所在的组和它在整个资源库里的全部成员，按组内次序排。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AssetGroupMembers {
    /// `count` 和 `position` 按整个资源库算，`position` 是问的那个素材的次序。
    pub group: AssetGroup,
    pub members: Vec<AssetGroupMember>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AssetGroupMember {
    pub asset_id: String,
    pub path: String,
    pub extension: String,
    /// 在线条目，仓库里没有实体文件。
    pub is_virtual: bool,
    pub size_bytes: u64,
    /// 组规则的 `memberTitle` 字段，没有时是去掉扩展名的文件名。
    pub title: String,
    /// 组规则的 `memberNote` 各字段原来的值，没有值的不列。
    pub note: Vec<(String, serde_json::Value)>,
    /// 修改时间，代表整个文件夹时是里面最近改过的那个。
    pub modified_at: String,
    /// 连续编号的组里这个成员的编号，不是整数时没有。
    pub number: Option<i64>,
    /// 这个编号的量词：同一组里可能有的是「卷」有的是「话」。没有编号时没有。
    pub unit: Option<String>,
    pub duration_ms: Option<u64>,
    /// 缩略图的绝对路径，自定义的优先，没有时为空。
    pub thumbnail_path: Option<String>,
    /// 播放或阅读到哪里了，没打开过时没有。
    pub progress: Option<AssetProgress>,
}

/// 素材所在的组。组内每个文件仍是独立素材，界面按 `key` 折成一张卡。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub struct AssetGroup {
    /// 不透明的标识，同一范围内相同即同组。
    pub key: String,
    /// 组的叫法，例如「专辑」。
    pub label: String,
    pub title: String,
    pub subtitle: Option<String>,
    /// 整个范围里的成员数，不受分页影响。
    pub count: usize,
    /// 组内次序，从 1 开始。
    pub position: usize,
    /// 连续编号的组用的量词，例如「集」。
    pub unit: Option<String>,
    /// 说有几个成员时用的词，例如「个版本」；没有声明时用 `unit`。
    #[serde(default)]
    pub noun: Option<String>,
    /// 最小和最大编号之间缺的号，按整个资源库算，最多 [`Self::MAX_MISSING`] 个。
    pub missing: Vec<i64>,
}

impl AssetGroup {
    /// `missing` 最多列出几个缺号。
    pub const MAX_MISSING: usize = 100;
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub repo_id: String,
    pub repo_name: String,
    pub asset_id: String,
    /// 素材的主类型，含义同 `FileBrowserEntry.asset_kind`。
    pub asset_kind: Option<String>,
    pub asset_group: Option<AssetGroup>,
    /// 这个文件代表的整个文件夹；普通文件没有。
    #[serde(default)]
    pub work_folder: Option<WorkFolder>,
    pub path: String,
    pub filename: String,
    pub status: String,
    pub tags: Vec<String>,
    pub metadata: BTreeMap<String, serde_json::Value>,
    pub is_virtual: bool,
    pub provider_id: Option<String>,
    pub provider_item_id: Option<String>,
    pub source_payload: Option<serde_json::Value>,
    pub local_absolute_path: Option<String>,
    /// 结果行左侧的封面：自定义缩略图优先，其次是生成好的。
    pub thumbnail_path: Option<String>,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SearchResponse {
    /// 认不出来的条件，写给用户看。
    pub unread: Vec<String>,
    /// 一共有几个，`results` 是其中的一段。
    pub total: usize,
    /// 全部结果都是同一种类型时是哪种。
    pub kind: Option<String>,
    /// 随机排用的种子，别的排法没有。
    pub seed: Option<u64>,
    pub results: Vec<SearchHit>,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RepositorySnapshot {
    pub repository: RepositorySummary,
    pub folder_label: String,
    pub folders: Vec<FolderSummary>,
    pub assets: Vec<AssetSummary>,
    pub playlists: Vec<PlaylistSummary>,
    pub quick_access: Vec<RepositoryShortcut>,
    pub tag_groups: Vec<RepositoryTagGroup>,
    pub metadata_fields: Vec<String>,
    pub recent_revision_count: i64,
    pub overview: RepositoryOverview,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryOverview {
    pub total_size_bytes: i64,
    pub total_size_label: String,
    pub file_count: i64,
    pub folder_count: i64,
    pub trash_count: i64,
    pub readme_content: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryActionStep {
    pub step_id: String,
    pub action_id: String,
    pub repo_id: String,
    pub step_kind: String,
    pub label: String,
    pub status: String,
    pub config: serde_json::Value,
    pub raw: serde_json::Value,
    pub unsupported_reason: Option<String>,
    pub sort_order: i64,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryAction {
    pub action_id: String,
    pub repo_id: String,
    pub source: String,
    pub source_action_id: Option<String>,
    pub name: String,
    pub status: String,
    pub enabled: bool,
    pub raw: serde_json::Value,
    pub unsupported_reason: Option<String>,
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
    pub steps: Vec<RepositoryActionStep>,
    pub last_run: Option<RepositoryActionRun>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryActionRun {
    pub run_id: String,
    pub action_id: String,
    pub repo_id: String,
    pub status: String,
    pub target: serde_json::Value,
    pub message: Option<String>,
    pub started_at: String,
    pub finished_at: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryActionRunRequest {
    pub repo_id: String,
    pub action_id: String,
    pub target_paths: Option<Vec<String>>,
    pub asset_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expected: Vec<ExpectedEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryActionRunResponse {
    pub action: RepositoryAction,
    pub run: RepositoryActionRun,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryActionEnabledRequest {
    pub repo_id: String,
    pub action_id: String,
    pub enabled: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryActionMutationResponse {
    pub action: RepositoryAction,
}
