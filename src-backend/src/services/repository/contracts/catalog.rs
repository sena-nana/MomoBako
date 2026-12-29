//! 同步、缩略图、修订、搜索筛选、智能文件夹、缓存、插件清单与 API 设计快照的契约。

use super::*;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncRequest {
    pub repo_id: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThumbnailRequest {
    pub repo_id: String,
    pub path: String,
    pub action: Option<String>,
    pub source_path: Option<String>,
    pub source_url: Option<String>,
    pub image_bytes: Option<Vec<u8>>,
    pub media_type: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThumbnailResponse {
    pub repo_id: String,
    pub path: String,
    pub asset_id: String,
    pub kind: String,
    pub thumbnail_path: Option<String>,
    pub thumbnail_custom: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<BTreeMap<String, serde_json::Value>>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct SyncResult {
    pub repo_id: String,
    pub scanned_files: i64,
    pub created_assets: i64,
    /// 这次真的重写了的。
    pub updated_assets: i64,
    /// 扫到了、和上次一样、没有写的。
    #[serde(default)]
    pub unchanged_assets: i64,
    pub deleted_assets: i64,
    pub created_events: i64,
    pub hardlink_candidates: i64,
    /// 页面上看得见的有没有变：素材、文件夹，或者来源管理的那些。
    #[serde(default)]
    pub changed: bool,
}

/// 恢复到某一次修订之后的样子。
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevisionRestoreRequest {
    pub repo_id: String,
    pub asset_id: String,
    pub revision_id: String,
}

/// 给一批素材加减标签、设评分，或者各写各的字段。至少要改一样。
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataBatchRequest {
    pub repo_id: String,
    pub asset_ids: Vec<String>,
    /// 0 到 5；空着时不动评分。
    #[serde(default)]
    pub rating: Option<i64>,
    /// 用 `providerCandidates` 填空着的字段。
    #[serde(default)]
    pub adopt_candidates: bool,
    #[serde(default)]
    pub add_tags: Vec<String>,
    #[serde(default)]
    pub remove_tags: Vec<String>,
    /// 逐个素材写的字段，和 `assetIds` 那一批互不相干。只收候选能写的字段，和改过的候选列表 `providerCandidates`。
    #[serde(default)]
    pub patches: Vec<MetadataAssetPatch>,
    /// 手动合成、改名或拆开一组。
    #[serde(default)]
    pub group: Option<ManualGroupChange>,
    /// 改 `assetIds` 的来源网址。
    #[serde(default)]
    pub link: Option<LinkChange>,
    #[serde(default)]
    pub source: Option<String>,
}

/// 来源网址怎么改。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum LinkChange {
    /// 有这段的网址里换成另一段。
    Replace {
        from: String,
        to: String,
    },
    /// 都写成一个网址；没有来源的只在 `add_missing` 时写。
    Set {
        address: String,
        #[serde(default)]
        add_missing: bool,
    },
    Clear,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinkChangePreviewRequest {
    pub repo_id: String,
    pub asset_ids: Vec<String>,
    pub link: LinkChange,
}

/// 改来源会改成什么样：几件会改、几件不动、几件换出来的不是网址。
#[derive(Debug, Serialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinkChangePreview {
    pub changed: usize,
    pub unchanged: usize,
    pub refused: usize,
    pub samples: Vec<LinkChangeSample>,
}

#[derive(Debug, Serialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinkChangeSample {
    pub asset_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// 除了给出的这个，这一件还有几个网址要改。
    pub more: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// 手动合成的组怎么改。两个都没有时，`assetIds` 离开各自现在的手动组。
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ManualGroupChange {
    /// 已有的手动组：改它在整个资源库里的全部成员。空着时只改 `assetIds`。
    #[serde(default)]
    pub id: Option<String>,
    /// 组名。没有 `id` 时用它合成新的一组，有 `id` 时改名；空着就是拆开。
    #[serde(default)]
    pub title: Option<String>,
}

/// 给一个素材写的字段，值保留 JSON 类型。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MetadataAssetPatch {
    pub asset_id: String,
    pub metadata: BTreeMap<String, serde_json::Value>,
}

/// 请解析器插件从这些素材的本地文件里读元数据候选。
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MetadataCandidatesRequest {
    pub repo_id: String,
    pub asset_ids: Vec<String>,
}

/// 批量编辑改掉的一个素材，和这次改动写下的修订。撤销这一批时原样交回来。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MetadataBatchChange {
    pub asset_id: String,
    pub revision_id: String,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MetadataBatchFailure {
    pub asset_id: String,
    pub error: String,
}

/// 批量编辑的结果：改了的、本来就是这样的和失败的分开列。
#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MetadataBatchResponse {
    pub repo_id: String,
    pub updated: Vec<MetadataBatchChange>,
    pub unchanged_asset_ids: Vec<String>,
    pub failures: Vec<MetadataBatchFailure>,
    /// 这一批在操作记录里的编号，撤销用；一个也没改，或者只存了候选时没有。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RevisionActionResponse {
    pub outcome: String,
    pub asset: AssetDetail,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SearchSort {
    pub field: String,
    pub direction: String,
}

impl SearchSort {
    pub fn ascending(field: &str) -> Self {
        Self {
            field: field.to_string(),
            direction: "asc".to_string(),
        }
    }
}

/// 搜索一个或全部资源库。没有写任何条件、排序和条数时不搜，返回空的。
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SearchRequest {
    /// 空着时搜全部资源库。
    #[serde(default)]
    pub repo_id: Option<String>,
    #[serde(default)]
    pub query: EntryQuery,
    /// 从第几个开始给，几个资源库的结果接成一列数。
    #[serde(default)]
    pub offset: usize,
    /// 最多给几个，空着时全给。`query.limit` 是每个资源库最多算几个。
    #[serde(default)]
    pub limit: Option<usize>,
    /// 随机排接着往后翻时，传回上一段给的种子，次序才不变。
    #[serde(default)]
    pub seed: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SmartFolder {
    pub smart_folder_id: String,
    pub repo_id: String,
    pub parent_id: Option<String>,
    pub name: String,
    /// 自己这一层的条件；要列出什么还得看父级，见 `inherits`。
    pub query: EntryQuery,
    /// 先满足父级再满足自己；排序和条数自己没写时也用父级的。
    #[serde(default = "inherits_by_default")]
    pub inherits: bool,
    /// 升级旧库时为了结果不变写成不继承的，等用户决定要不要改成继承。
    #[serde(default)]
    pub detached_by_upgrade: bool,
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
}

fn inherits_by_default() -> bool {
    true
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SmartFolderTreeNode {
    #[serde(flatten)]
    pub folder: SmartFolder,
    pub children: Vec<SmartFolderTreeNode>,
}

/// 一个智能文件夹的结果清单。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartFolderListSnapshot {
    pub repo_id: String,
    pub smart_folder: SmartFolder,
    /// 连同父级一起的完整条件。
    pub query: EntryQuery,
    /// 认不出来的条件，写给用户看。
    pub unread: Vec<String>,
    pub list: EntryList,
}

/// 按没有保存的条件查出的结果清单。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FilteredListSnapshot {
    pub repo_id: String,
    pub query: EntryQuery,
    /// 认不出来的条件，写给用户看。
    pub unread: Vec<String>,
    pub list: EntryList,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SmartFolderMutationRequest {
    pub repo_id: String,
    pub smart_folder_id: Option<String>,
    pub parent_id: Option<String>,
    pub name: String,
    pub query: EntryQuery,
    #[serde(default = "inherits_by_default")]
    pub inherits: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SmartFolderUpdateRequest {
    pub repo_id: String,
    pub smart_folder_id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub query: EntryQuery,
    #[serde(default = "inherits_by_default")]
    pub inherits: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartFolderMutationResponse {
    pub smart_folders: Vec<SmartFolderTreeNode>,
    pub smart_folder: Option<SmartFolder>,
}

#[derive(Debug, Serialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CacheUsage {
    /// `thumbnails`、`cache/<子目录>` 或 `cache`（缓存根下的散文件）。
    pub kind: String,
    pub label: String,
    pub path: String,
    pub files: u64,
    pub bytes: u64,
    pub modified_at: Option<String>,
}

/// 一个资源库的缓存占用，见 `cache_usage.rs`。
#[derive(Debug, Serialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CacheSnapshot {
    pub repo_id: String,
    pub entries: Vec<CacheUsage>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginTypeDefinition {
    pub layer: String,
    pub kind: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct PluginCompat {
    pub sdk_version: String,
    #[serde(default)]
    pub legacy_plugin_ids: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub plugin_id: String,
    #[serde(default)]
    pub package_format_version: Option<u32>,
    #[serde(default)]
    pub package_hash: Option<String>,
    #[serde(default)]
    pub provenance: Option<String>,
    #[serde(default)]
    pub trust_level: Option<String>,
    #[serde(default)]
    pub deployment: Option<String>,
    #[serde(default)]
    pub target_triple: Option<String>,
    #[serde(default)]
    pub legacy_plugin_ids: Vec<String>,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub r#type: Option<PluginTypeDefinition>,
    pub kind: String,
    #[serde(default)]
    pub category: String,
    pub description: String,
    pub capabilities: Vec<String>,
    pub enabled: bool,
    pub sdk: String,
    pub entry: serde_json::Value,
    #[serde(default)]
    pub contributes: serde_json::Value,
    pub source: String,
    pub runtime: String,
    pub permissions: Vec<String>,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub optional: Vec<String>,
    pub compat: PluginCompat,
    pub status: String,
    #[serde(default)]
    pub dependency_status: PluginDependencyStatus,
    #[serde(default)]
    pub disable_reason: Option<String>,
    #[serde(default)]
    pub degraded: bool,
    #[serde(default)]
    pub degradation_reason: Option<String>,
    #[serde(default)]
    pub archive_path: Option<String>,
}

/// 插件界面放在哪里。
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum PluginUiSlot {
    Tile,
    Inspector,
    View,
    Preview,
    Settings,
    Tool,
}

/// `contributes.ui.items[]` 的一项。
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginUiItem {
    pub id: String,
    pub slot: PluginUiSlot,
    /// 用于哪些素材类型。`settings` 和 `tool` 不写。
    #[serde(default)]
    pub kinds: Vec<String>,
    /// `tile`、`preview` 按它决定由谁来画。
    #[serde(default)]
    pub capability_id: Option<String>,
    /// 包内的 `.vue` 路径。
    pub entry: String,
    /// `tile` 想要的宽高比，例如 `2:3`。
    #[serde(default)]
    pub aspect: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub order: i64,
    /// `tool` 对应的 `toolPages[]`。
    #[serde(default)]
    pub tool_page_id: Option<String>,
    /// 本地状态的名字和初值，模板里写 `state.名字`。`tile` 没有本地状态。
    #[serde(default)]
    pub state: serde_json::Map<String, serde_json::Value>,
    /// `view` 里的 `AssetGrid` 怎么排。
    #[serde(default)]
    pub grid: Option<PluginUiGrid>,
}

/// `view` 里素材网格的排法。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginUiGrid {
    /// 没写时用用户自己选的布局。
    #[serde(default)]
    pub layout: Option<PluginUiLayout>,
    /// 成组素材折成一张卡片。
    #[serde(default = "enabled")]
    pub fold: bool,
    #[serde(default)]
    pub only: Option<PluginUiGridScope>,
}

fn enabled() -> bool {
    true
}

impl Default for PluginUiGrid {
    fn default() -> Self {
        Self {
            layout: None,
            fold: true,
            only: None,
        }
    }
}

/// 内容布局，和文件页布局菜单里的六种一样。
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PluginUiLayout {
    Masonry,
    Timeline,
    Modular,
    Adaptive,
    Grid,
    List,
}

/// 素材网格只列哪些。
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PluginUiGridScope {
    /// 播过、还没播完。
    InProgress,
    /// 所在的组编号有缺。
    Incomplete,
}

impl PluginUiItem {
    /// `aspect` 里 `2:3` 这样的宽高比，换成宽除以高。没写、写错或超出 5:9 到 12:5 时为空（和缩略图卡片的范围一样）。
    pub fn aspect_ratio(&self) -> Option<f32> {
        let (width, height) = self.aspect.as_deref()?.split_once(':')?;
        let ratio = width.trim().parse::<f32>().ok()? / height.trim().parse::<f32>().ok()?;
        (ratio.is_finite() && (0.55..=2.4).contains(&ratio)).then_some(ratio)
    }
}

/// 一个插件的界面声明和已校验的文件内容。
#[derive(Debug, Clone, Default)]
pub struct PluginUiBundle {
    pub plugin_id: String,
    pub plugin_name: String,
    /// 包内容变了才需要重新解析模板。
    pub package_hash: String,
    pub official: bool,
    pub items: Vec<PluginUiItem>,
    pub templates: BTreeMap<String, String>,
    pub assets: BTreeMap<String, Vec<u8>>,
    /// 界面没有装载的原因。
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(in super::super) struct PlaylistPlayerRegistration {
    pub(in super::super) plugin_id: String,
    pub(in super::super) player_type_id: String,
    pub(in super::super) label: String,
    pub(in super::super) file_class: String,
    pub(in super::super) supported_extensions: Vec<String>,
    pub(in super::super) supports_seek: bool,
    pub(in super::super) supports_volume: bool,
    pub(in super::super) supports_preview_navigation: bool,
    pub(in super::super) description: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct PluginDependencyStatus {
    pub required: Vec<PluginDependencyState>,
    pub optional: Vec<PluginDependencyState>,
    pub missing_required: Vec<String>,
    pub missing_optional: Vec<String>,
    pub disabled_required: Vec<String>,
    pub disabled_optional: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginDependencyState {
    pub plugin_id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub status: String,
    pub enabled: bool,
    pub available: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginEnabledRequest {
    pub plugin_id: String,
    pub enabled: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginInstallRequest {
    pub package_path: String,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PluginMutationResponse {
    pub plugins: Vec<PluginManifest>,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ApiDefinition {
    pub group: String,
    pub transport: String,
    pub method: String,
    pub path: String,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requires_auth: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_template: Option<serde_json::Value>,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ApiDesignSnapshot {
    pub transport: String,
    pub endpoints: Vec<ApiDefinition>,
}
