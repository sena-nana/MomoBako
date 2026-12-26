//! 搜索与筛选状态：查询、筛选条件、更多条件输入草稿、搜索结果和仓库摘要候选。
//!
//! 也管打开搜索命中。切换芯片、提交颜色形状、改评分、
//! 应用高级条件、库类型快捷方式和清除都会切到搜索面板并重新查询；仓库不可写时这些动作不生效。

use std::collections::BTreeMap;

use serde_json::Value;

use crate::backend::services::repository::{
    FacetFilter, FileBrowserSnapshot, RepositorySnapshot, RepositoryTagGroup, SearchHit,
};

use super::super::workspace::{LibraryCategory, WorkspacePanel};
use super::super::workspace_refresh::SilentMessage;
use super::super::{ShellMessage, ShellPage, ShellViewModel};
use super::{InspectEffect, InspectMessage, InspectState};

pub(in crate::shell) mod conditions;
pub(in crate::shell) mod facets;
pub(in crate::shell) mod finder;
mod request;
pub(in crate::shell) mod save;
pub(in crate::shell) mod suggest;
pub(crate) use facets::{FacetAsk, FacetState, FilterScope, load as load_facets};
pub use facets::{FacetBoard, FacetJob};
pub(crate) use request::{build_search_request, parse_limit, split_list, toggle_filter};

/// 排序方向，对应更多条件的「升序 / 降序」下拉。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SortDirection {
    #[default]
    Asc,
    Desc,
}

impl SortDirection {
    /// 下拉选项的值。
    pub fn value(self) -> &'static str {
        match self {
            Self::Asc => "asc",
            Self::Desc => "desc",
        }
    }

    /// 下拉里显示的文字。
    pub fn label(self) -> &'static str {
        match self {
            Self::Asc => "升序",
            Self::Desc => "降序",
        }
    }

    /// 只有 `desc` 是降序，其余都按升序。
    pub fn parse(value: &str) -> Self {
        if value == "desc" {
            Self::Desc
        } else {
            Self::Asc
        }
    }
}

/// 高级区的文本输入。
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AdvancedField {
    ExcludeQuery,
    ExcludePaths,
    ExcludeTags,
    ExcludeFormats,
    Metadata,
    ExcludeMetadata,
    Number,
    ExcludeNumber,
    Date,
    ExcludeDate,
    SortField,
    Limit,
}

/// 可以逐项切换的筛选列表。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FilterList {
    Kinds,
    Tags,
    Colors,
    Shapes,
    ExcludeTags,
    ExcludeFormats,
}

/// 带「添加」按钮的两个输入：颜色和形状。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MetadataInput {
    Colors,
    Shapes,
}

impl MetadataInput {
    /// 提交后切换的筛选列表。
    pub fn list(self) -> FilterList {
        match self {
            Self::Colors => FilterList::Colors,
            Self::Shapes => FilterList::Shapes,
        }
    }
}

/// 结果列表一批显示多少条。
pub(crate) const HIT_BATCH: usize = 200;

/// 已生效的筛选条件。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchFilters {
    /// 素材类型，任意一种都算。
    pub asset_kinds: Vec<String>,
    pub tags: Vec<String>,
    pub colors: Vec<String>,
    pub shapes: Vec<String>,
    pub exclude_tags: Vec<String>,
    pub exclude_formats: Vec<String>,
    pub exclude_query: String,
    pub exclude_path_prefixes: String,
    pub metadata_filters: String,
    pub exclude_metadata_filters: String,
    pub exclude_number_filters: String,
    pub exclude_date_filters: String,
    pub number_filters: String,
    pub date_filters: String,
    pub sort_field: String,
    pub sort_direction: SortDirection,
    pub limit: Option<usize>,
    pub min_rating: Option<f64>,
    /// 更多条件里按取值点选的条件，字段和值都原样匹配。
    pub facets: Vec<FacetFilter>,
}

/// 一条搜索命中。标签和元数据用于结果芯片、筛选候选和库类型快捷方式。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SearchRow {
    pub repo_id: String,
    pub asset_id: String,
    pub path: String,
    pub filename: String,
    pub repo_name: String,
    pub tags: Vec<String>,
    pub metadata: BTreeMap<String, Value>,
    /// 主类型，见 `FileRow::asset_kind`。
    pub asset_kind: Option<String>,
    /// 封面的缩略图文件。
    pub thumbnail_path: Option<String>,
}

impl SearchRow {
    /// 服务返回的命中转成结果行。
    pub fn from_hit(hit: SearchHit) -> Self {
        Self {
            repo_id: hit.repo_id,
            asset_id: hit.asset_id,
            path: hit.path,
            filename: hit.filename,
            repo_name: hit.repo_name,
            tags: hit.tags,
            metadata: hit.metadata,
            asset_kind: hit.asset_kind,
            thumbnail_path: hit
                .thumbnail_path
                .map(|path| path.trim().to_string())
                .filter(|path| !path.is_empty()),
        }
    }
}

/// 可克隆的搜索请求。派发时再转成领域服务的 `SearchRequest`。
#[derive(Clone, Debug, PartialEq)]
pub struct SearchRequestDraft {
    pub asset_kinds: Vec<String>,
    pub query: String,
    pub repo_id: Option<String>,
    pub exclude_query: Option<String>,
    pub tags: Vec<String>,
    pub metadata_filters: Vec<(String, String)>,
    pub exclude_tags: Vec<String>,
    pub exclude_formats: Vec<String>,
    pub exclude_metadata_filters: Vec<(String, String)>,
    pub exclude_path_prefixes: Vec<String>,
    pub exclude_number_filters: Vec<NumberBound>,
    pub exclude_date_filters: Vec<DateBound>,
    pub number_filters: Vec<NumberBound>,
    pub date_filters: Vec<DateBound>,
    pub sort_field: Option<String>,
    pub sort_direction: Option<String>,
    pub limit: Option<usize>,
    pub min_rating: Option<f64>,
    pub facet_filters: Vec<FacetFilter>,
    /// 只搜这个文件夹（连同子文件夹）。
    pub path_prefix: Option<String>,
}

/// 数值范围条件。两端都为空的条目在解析时丢掉。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NumberBound {
    pub key: String,
    pub min: Option<String>,
    pub max: Option<String>,
}

/// 日期范围条件。两端都为空的条目在解析时丢掉。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DateBound {
    pub key: String,
    pub from: Option<String>,
    pub to: Option<String>,
}

/// 更多条件输入框的草稿。
/// 只有「添加」「应用」或库类型快捷方式才把草稿写进条件。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SearchDraft {
    pub color: String,
    pub shape: String,
    pub exclude_query: String,
    pub exclude_paths: String,
    pub exclude_tags: String,
    pub exclude_formats: String,
    pub metadata: String,
    pub exclude_metadata: String,
    pub number: String,
    pub exclude_number: String,
    pub date: String,
    pub exclude_date: String,
    pub sort_field: String,
    pub sort_direction: SortDirection,
    pub limit: String,
}

impl SearchDraft {
    /// 高级区某个输入框的当前文字。
    pub fn advanced(&self, field: AdvancedField) -> &str {
        match field {
            AdvancedField::ExcludeQuery => &self.exclude_query,
            AdvancedField::ExcludePaths => &self.exclude_paths,
            AdvancedField::ExcludeTags => &self.exclude_tags,
            AdvancedField::ExcludeFormats => &self.exclude_formats,
            AdvancedField::Metadata => &self.metadata,
            AdvancedField::ExcludeMetadata => &self.exclude_metadata,
            AdvancedField::Number => &self.number,
            AdvancedField::ExcludeNumber => &self.exclude_number,
            AdvancedField::Date => &self.date,
            AdvancedField::ExcludeDate => &self.exclude_date,
            AdvancedField::SortField => &self.sort_field,
            AdvancedField::Limit => &self.limit,
        }
    }

    fn advanced_mut(&mut self, field: AdvancedField) -> &mut String {
        match field {
            AdvancedField::ExcludeQuery => &mut self.exclude_query,
            AdvancedField::ExcludePaths => &mut self.exclude_paths,
            AdvancedField::ExcludeTags => &mut self.exclude_tags,
            AdvancedField::ExcludeFormats => &mut self.exclude_formats,
            AdvancedField::Metadata => &mut self.metadata,
            AdvancedField::ExcludeMetadata => &mut self.exclude_metadata,
            AdvancedField::Number => &mut self.number,
            AdvancedField::ExcludeNumber => &mut self.exclude_number,
            AdvancedField::Date => &mut self.date,
            AdvancedField::ExcludeDate => &mut self.exclude_date,
            AdvancedField::SortField => &mut self.sort_field,
            AdvancedField::Limit => &mut self.limit,
        }
    }

    /// 颜色或形状输入框的当前文字。
    pub fn metadata_input(&self, key: MetadataInput) -> &str {
        match key {
            MetadataInput::Colors => &self.color,
            MetadataInput::Shapes => &self.shape,
        }
    }

    fn metadata_input_mut(&mut self, key: MetadataInput) -> &mut String {
        match key {
            MetadataInput::Colors => &mut self.color,
            MetadataInput::Shapes => &mut self.shape,
        }
    }
}

/// 仓库摘要里一项素材的标签，标签候选从这里取。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AssetFacet {
    pub path: String,
    pub tags: Vec<String>,
}

/// 搜索面板的附加状态：输入草稿、仓库摘要候选、要切到搜索面板的标记和等待目录的命中。
#[derive(Clone, Debug, Default)]
pub struct SearchUi {
    pub draft: SearchDraft,
    /// 按取值筛选。
    pub(crate) filter: FacetState,
    /// 标题栏的搜索框。
    pub(crate) finder: finder::FinderState,
    /// 在全部资源库里找，结果是命中列表。加了别的条件就回到当前资源库。
    pub(crate) everywhere: bool,
    /// 上次归约结束时，眼前是按条件找出来的结果。
    viewing: bool,
    /// 刚打开一条命中：离开结果时条件留着。
    opened_hit: bool,
    /// 眼前是从结果里打开的一条命中，条件还留着；去了别的页面就不留。
    at_hit: bool,
    /// 结果列表在第一批之外多显示了几批。
    extra_batches: usize,
    /// 摘要所属的仓库。和活动仓库不同时不参与候选。
    pub facets_repo: Option<String>,
    pub facets: Vec<AssetFacet>,
    /// 摘要里仓库级的标签分组（例如 Eagle 迁过来的分组），元数据标签菜单的「标签分组」用。和 `facets` 同属 `facets_repo`。
    pub tag_groups: Vec<RepositoryTagGroup>,
    pub(in crate::shell) reveal_panel: bool,
    reveal_hit: Option<HitReveal>,
    /// 命中在别的仓库：等换仓库走完再读它所在的目录。
    /// 换仓库清空搜索时留着它。
    after_switch: Option<SearchRow>,
    /// 目录快照里的命中是文件。这份快照写进文件列以后立刻打开预览页，不等素材详情。
    preview_after_browse: bool,
}

impl SearchUi {
    /// 这次命中是目录里的文件：快照落地后立刻打开预览，不等素材详情。
    pub(in crate::shell) fn arm_preview_after_browse(&mut self) {
        self.preview_after_browse = true;
    }

    /// 取走「快照落地后打开预览」。过期或对不上的目录结果也取走，免得下一份目录误开预览。
    pub(in crate::shell) fn take_preview_after_browse(&mut self) -> bool {
        std::mem::take(&mut self.preview_after_browse)
    }
}

/// 打开命中时先读所在目录，目录到达后再选中并读取详情。
#[derive(Clone, Debug)]
struct HitReveal {
    row: SearchRow,
    parent: String,
}

impl InspectState {
    /// 只归约搜索与筛选消息，不写资源库，只读的资源库也能用。其余消息由 `InspectState::reduce` 自己处理。
    pub(super) fn reduce_search(&mut self, active_repo: Option<&str>, message: InspectMessage) {
        match message {
            InspectMessage::SetQuery(value) => self.query = value,
            InspectMessage::RunSearch => self.run_search(active_repo),
            InspectMessage::ToggleFilterBar => self.filter_bar_open = !self.filter_bar_open,
            InspectMessage::ToggleFilter { key, value } => {
                self.toggle_search_filter(active_repo, key, &value)
            }
            InspectMessage::ToggleFacet { key, value } => {
                facets::toggle(&mut self.filters, &key, &value);
                self.search_ui.reveal_panel = true;
                self.run_filtered_search(active_repo);
            }
            InspectMessage::ToggleFacetValues(key) => {
                let expanded = &mut self.search_ui.filter.expanded;
                if !expanded.remove(&key) {
                    expanded.insert(key);
                }
            }
            InspectMessage::ToggleMoreFilters => {
                self.search_ui.filter.more_open = !self.search_ui.filter.more_open
            }
            InspectMessage::FacetsLoaded { generation, result } => {
                self.search_ui.filter.note_loaded(generation, result)
            }
            InspectMessage::RetryFacets => self.search_ui.filter.retry(),
            InspectMessage::ShowMoreHits => self.search_ui.extra_batches += 1,
            InspectMessage::SetMinimumRating(value) => {
                self.filters.min_rating = value.filter(|rating| *rating > 0.0);
                self.search_ui.reveal_panel = true;
                self.run_filtered_search(active_repo);
            }
            InspectMessage::SetMetadataInput { key, value } => {
                *self.search_ui.draft.metadata_input_mut(key) = value
            }
            InspectMessage::SubmitMetadataInput(key) => {
                self.submit_metadata_input(active_repo, key)
            }
            InspectMessage::SetAdvanced { field, value } => {
                *self.search_ui.draft.advanced_mut(field) = value
            }
            InspectMessage::SetSortDirection(direction) => {
                self.search_ui.draft.sort_direction = direction
            }
            InspectMessage::ApplyAdvanced => self.apply_advanced(active_repo),
            InspectMessage::ClearFilters => self.clear_filters(active_repo),
            InspectMessage::SearchColor(color) => {
                self.search_ui.everywhere = false;
                self.search_ui.draft = SearchDraft::default();
                self.filters = SearchFilters::default();
                self.query.clear();
                self.toggle_search_filter(active_repo, FilterList::Colors, &color);
            }
            InspectMessage::ApplyShortcut {
                metadata,
                sort_field,
                sort_direction,
            } => {
                self.apply_shortcut(active_repo, metadata, sort_field, sort_direction);
            }
            InspectMessage::SearchFinished { generation, result } => {
                self.note_search(generation, result)
            }
            InspectMessage::OpenHit { repo_id, asset_id } => self.request_hit(&repo_id, &asset_id),
            _ => eprintln!("Nana 搜索归约收到非搜索消息"),
        }
    }

    /// 切换芯片后切到搜索面板并重新查询。
    fn toggle_search_filter(&mut self, active_repo: Option<&str>, key: FilterList, value: &str) {
        toggle_filter(&mut self.filters, key, value);
        self.search_ui.reveal_panel = true;
        self.run_filtered_search(active_repo);
    }

    /// 提交元数据筛选输入：去空白后按芯片切换，再清空输入框。
    fn submit_metadata_input(&mut self, active_repo: Option<&str>, key: MetadataInput) {
        let value = self.search_ui.draft.metadata_input(key).trim().to_string();
        if value.is_empty() {
            return;
        }
        self.toggle_search_filter(active_repo, key.list(), &value);
        self.search_ui.draft.metadata_input_mut(key).clear();
    }

    /// 把高级区草稿写进条件。
    fn apply_advanced(&mut self, active_repo: Option<&str>) {
        let draft = &self.search_ui.draft;
        self.filters.exclude_query = draft.exclude_query.trim().to_string();
        self.filters.exclude_path_prefixes = draft.exclude_paths.trim().to_string();
        self.filters.metadata_filters = draft.metadata.trim().to_string();
        self.filters.exclude_tags = split_list(&draft.exclude_tags);
        self.filters.exclude_formats = split_list(&draft.exclude_formats);
        self.filters.exclude_metadata_filters = draft.exclude_metadata.trim().to_string();
        self.filters.exclude_number_filters = draft.exclude_number.trim().to_string();
        self.filters.exclude_date_filters = draft.exclude_date.trim().to_string();
        self.filters.number_filters = draft.number.trim().to_string();
        self.filters.date_filters = draft.date.trim().to_string();
        self.filters.sort_field = draft.sort_field.trim().to_string();
        self.filters.sort_direction = draft.sort_direction;
        self.filters.limit = parse_limit(&draft.limit);
        self.search_ui.reveal_panel = true;
        self.run_filtered_search(active_repo);
    }

    /// 清空全部条件和输入框，查询文字也是条件。
    fn clear_filters(&mut self, active_repo: Option<&str>) {
        self.query.clear();
        self.filters = SearchFilters::default();
        self.search_ui.draft = SearchDraft::default();
        self.search_ui.reveal_panel = true;
        self.run_filtered_search(active_repo);
    }

    /// 库类型快捷方式：改写元数据和排序，
    /// 清掉排除标签、排除格式和数量，其余高级输入按草稿生效。
    fn apply_shortcut(
        &mut self,
        active_repo: Option<&str>,
        metadata: String,
        sort_field: String,
        sort_direction: SortDirection,
    ) {
        let draft = &mut self.search_ui.draft;
        draft.metadata = metadata.clone();
        draft.exclude_tags.clear();
        draft.exclude_formats.clear();
        draft.limit.clear();
        draft.sort_field = sort_field.clone();
        draft.sort_direction = sort_direction;
        self.filters.metadata_filters = metadata;
        self.filters.exclude_query = draft.exclude_query.trim().to_string();
        self.filters.exclude_path_prefixes = draft.exclude_paths.trim().to_string();
        self.filters.exclude_tags.clear();
        self.filters.exclude_formats.clear();
        self.filters.exclude_metadata_filters = draft.exclude_metadata.trim().to_string();
        self.filters.exclude_number_filters = draft.exclude_number.trim().to_string();
        self.filters.exclude_date_filters = draft.exclude_date.trim().to_string();
        self.filters.number_filters = draft.number.trim().to_string();
        self.filters.date_filters = draft.date.trim().to_string();
        self.filters.sort_field = sort_field;
        self.filters.sort_direction = sort_direction;
        self.filters.limit = None;
        self.search_ui.reveal_panel = true;
        self.run_filtered_search(active_repo);
    }

    /// 按当前查询和筛选搜索。结果看文件网格时由网格自己查（`sidebar::reveal`），命中列表只用在全部
    /// 资源库里找的时候。没有任何条件时清空结果，不发请求，结果区回到等条件。
    fn run_search(&mut self, active_repo: Option<&str>) {
        self.search_generation += 1;
        let generation = self.search_generation;
        self.search_ui.filter.searched_query = self.query.clone();
        self.search_ui.extra_batches = 0;
        let request = self.search_request(active_repo);
        let in_grid = active_repo.is_some() && !self.search_ui.everywhere;
        if in_grid || !request.has_criteria() {
            self.results.clear();
            self.searching = false;
            self.searched = false;
            self.search_error.clear();
            return;
        }
        self.searching = true;
        self.search_error.clear();
        self.effects.push(InspectEffect::Search {
            generation,
            request,
        });
    }

    /// 现在的查询和条件拼成的请求。
    pub(crate) fn search_request(&self, active_repo: Option<&str>) -> SearchRequestDraft {
        if self.search_ui.everywhere {
            return build_search_request(&self.query, &self.filters, &FilterScope::default());
        }
        self.local_request(active_repo)
    }

    /// 同样的查询和条件，只在当前资源库的范围里找。
    fn local_request(&self, active_repo: Option<&str>) -> SearchRequestDraft {
        let scope = FilterScope {
            repo_id: active_repo.map(str::to_string),
            path: self.search_ui.filter.scope.path.clone(),
        };
        build_search_request(&self.query, &self.filters, &scope)
    }

    /// 有条件可存。
    pub(in crate::shell) fn can_save_search(&self) -> bool {
        self.search_request(None).has_criteria()
    }

    /// 结果列表画出来的几条。结果可能有几千条，分批显示。
    pub(in crate::shell) fn shown_hits(&self) -> &[SearchRow] {
        let shown = HIT_BATCH * (self.search_ui.extra_batches + 1);
        &self.results[..self.results.len().min(shown)]
    }

    /// 筛选生效却没有活动仓库时只清空结果。
    fn run_filtered_search(&mut self, active_repo: Option<&str>) {
        self.search_ui.everywhere &= !self.filters.has_active_filters();
        if active_repo.is_none() && self.filters.has_active_filters() {
            eprintln!("Nana 筛选需要活动仓库");
            self.search_generation += 1;
            self.results.clear();
            self.searching = false;
            self.searched = false;
            return;
        }
        self.run_search(active_repo);
    }

    /// 只接受最近一次请求的结果。成功时哪怕一条都没有也算跑完；失败时保留上一批结果并写出错误。
    fn note_search(&mut self, generation: u64, result: Result<Vec<SearchRow>, String>) {
        if generation != self.search_generation {
            eprintln!("Nana 忽略过期的搜索结果");
            return;
        }
        self.searching = false;
        match result {
            Ok(rows) => {
                self.results = rows;
                self.searched = true;
                self.search_error.clear();
            }
            Err(error) => {
                eprintln!("Nana 搜索失败：{error}");
                self.search_error = error;
            }
        }
    }

    /// 点中一条结果。素材 id 缺失时留在搜索面板并写明原因。
    fn request_hit(&mut self, repo_id: &str, asset_id: &str) {
        let Some(row) = self
            .results
            .iter()
            .find(|row| row.repo_id == repo_id && row.asset_id == asset_id)
            .cloned()
        else {
            eprintln!("Nana 搜索结果不存在：{repo_id} / {asset_id}");
            return;
        };
        if row.asset_id.is_empty() {
            eprintln!("Nana 搜索结果没有素材 id：{}", row.path);
            self.search_error = "搜索结果没有素材 id".into();
            return;
        }
        self.pending_open = Some(row);
    }

    /// 不再按条件看：查询、条件、草稿和结果都清掉。
    fn forget_conditions(&mut self) {
        self.search_generation += 1;
        self.query.clear();
        self.search_ui.filter.searched_query.clear();
        self.search_ui.everywhere = false;
        self.results.clear();
        self.filters = SearchFilters::default();
        self.search_ui.draft = SearchDraft::default();
        self.searching = false;
        self.searched = false;
        self.search_error.clear();
        self.search_ui.filter.follow_seen();
        self.search_ui.at_hit = false;
    }

    /// 切换资源库时清空查询、结果和条件，收起搜索框的面板。
    ///
    /// 为了打开别的资源库里的一条命中而切换时，查询、条件和命中列表都留着，返回还能接着看。
    pub(crate) fn reset_search(&mut self) {
        if self.search_ui.after_switch.is_none() {
            self.forget_conditions();
        }
        self.filter_bar_open = false;
        self.search_ui.finder = finder::FinderState::default();
        self.search_ui.reveal_hit = None;
        self.search_ui.preview_after_browse = false;
    }
}

/// 主归约之前看一眼和搜索有关的壳层消息：仓库摘要提供候选，切换仓库清空搜索，
/// 命中所在目录到达后再选中它并读取详情。
pub(in crate::shell) fn observe(model: &mut ShellViewModel, message: &ShellMessage) {
    // 等待的目录请求已经落地却不是命中所在目录：被文件列或侧栏的浏览顶掉了，放弃等待。
    // 文件列和侧栏的点击在本归约之前就被消费，只能从「不再加载」看出来。
    if model.inspect.search_ui.reveal_hit.is_some() && !model.files.loading {
        model.inspect.search_ui.reveal_hit = None;
        eprintln!("Nana 搜索结果所在目录的读取被别的浏览顶掉，放弃等待中的命中");
    }
    match message {
        ShellMessage::RepositorySnapshotLoaded {
            result: Ok(snapshot),
            ..
        } => note_snapshot(&mut model.inspect, snapshot),
        ShellMessage::SilentWorkspace(SilentMessage::Snapshot(Ok(snapshot))) => {
            note_snapshot(&mut model.inspect, snapshot)
        }
        ShellMessage::FileBrowserLoaded(result) => reveal_after_browse(model, result),
        // 用户已经去了别处：等待中的命中不再打开，免得以后读到同一目录时突然跳进预览。
        ShellMessage::OpenDirectory(_)
        | ShellMessage::SelectFile { .. }
        | ShellMessage::SetWorkspacePanel(_) => {
            if model.inspect.search_ui.reveal_hit.take().is_some() {
                eprintln!("Nana 打开搜索结果前已经切到别处，放弃等待中的命中");
            }
        }
        _ => {}
    }
}

/// 主归约之后：需要时切到搜索面板，并开始打开等待的命中。
pub(super) fn settle(model: &mut ShellViewModel) {
    if std::mem::take(&mut model.inspect.search_ui.reveal_panel) {
        crate::shell::sidebar::reveal(model);
        model.leave_settings_page();
    }
    if let Some(row) = model.inspect.pending_open.take() {
        open_hit(model, row);
    }
}

fn note_snapshot(inspect: &mut InspectState, snapshot: &RepositorySnapshot) {
    inspect.search_ui.filter.note_data_changed();
    inspect.search_ui.facets_repo = Some(snapshot.repository.repo_id.clone());
    inspect.search_ui.facets = snapshot
        .assets
        .iter()
        .map(|asset| AssetFacet {
            path: asset.path.clone(),
            tags: asset.tags.clone(),
        })
        .collect();
    inspect.search_ui.tag_groups = snapshot.tag_groups.clone();
}

/// 打开搜索命中：关掉预览、回到全部文件，必要时先切换资源库，再读命中所在目录。
/// 目录读不了时仍然选中命中、直接读详情。
pub(in crate::shell) fn open_hit(model: &mut ShellViewModel, row: SearchRow) {
    model.inspect.search_ui.opened_hit = true;
    model.workspace.library_category = LibraryCategory::All;
    model.workspace.panel = WorkspacePanel::Files;
    model.page = ShellPage::FileList;
    model.player.disarm_preview_audio();
    model.inspect.clear();
    model.detail_asks.void();
    if model.workspace.active_repo_id.as_deref() != Some(row.repo_id.as_str()) {
        if !model
            .workspace
            .repositories
            .iter()
            .any(|item| item.repo_id == row.repo_id)
        {
            eprintln!("Nana 搜索结果所在的资源库不在列表里：{}", row.repo_id);
            return;
        }
        let repo_id = row.repo_id.clone();
        model.inspect.search_ui.after_switch = Some(row);
        model.reduce(ShellMessage::SelectWorkspaceRepository(repo_id.clone()));
        if model.workspace.active_repo_id.as_deref() != Some(repo_id.as_str()) {
            eprintln!("Nana 没能切换到搜索结果所在的资源库：{repo_id}");
            model.inspect.search_ui.after_switch = None;
        }
        return;
    }
    reveal_in_current(model, row);
}

/// 从按条件找出来的结果里打开了一个压缩包：条件留着，回来接着看。`folder` 是包所在的文件夹。
pub(in crate::shell) fn keep_conditions(model: &mut ShellViewModel, folder: &str) {
    model.inspect.search_ui.opened_hit = true;
    model.inspect.search_ui.filter.hit_folder = Some(folder.to_string());
}

/// 从压缩包回到结果。
pub(in crate::shell) fn resume(model: &mut ShellViewModel) {
    crate::shell::sidebar::reveal(model);
}

/// 换仓库走完：命中还在这个仓库时接着读它所在的目录。目标缺失时目录读不了，命中不再打开。
pub(in crate::shell) fn resume_after_switch(model: &mut ShellViewModel) {
    let Some(row) = model.inspect.search_ui.after_switch.take() else {
        return;
    };
    if model.workspace.active_repo_id.as_deref() != Some(row.repo_id.as_str())
        || model.navigation_locked()
    {
        eprintln!("Nana 换仓库以后不再打开搜索结果：{}", row.path);
        return;
    }
    reveal_in_current(model, row);
}

/// 换仓库失败：等着的命中不再打开。
pub(in crate::shell) fn drop_after_switch(model: &mut ShellViewModel) {
    if model.inspect.search_ui.after_switch.take().is_some() {
        eprintln!("Nana 换仓库失败，放弃等待中的搜索结果");
    }
}

/// 命中就在当前仓库：读它所在的目录，到了再选中并读详情。
fn reveal_in_current(model: &mut ShellViewModel, row: SearchRow) {
    let parent = parent_path(&row.path);
    let context = super::super::files::FileContext::from_model(model);
    // 读命中所在目录时带上目录树（`includeTree: true`），任务弹层是「读取文件树」。
    if model.files.request_browse_reporting(
        &context,
        &parent,
        super::super::files::ReadProgress::Tree,
    ) {
        model.files.set_drag_selection(
            vec![row.path.clone()],
            Some(row.path.clone()),
            Some(row.path.clone()),
        );
        model.inspect.search_ui.filter.hit_folder = Some(parent.clone());
        model.inspect.search_ui.reveal_hit = Some(HitReveal { row, parent });
    } else {
        eprintln!("Nana 搜索结果所在目录没有发出读取：{parent}");
        load_hit(model, row, false);
    }
}

/// 命中所在目录的快照到达：选中命中并读取详情。快照里这条是文件时立刻打开预览，不等详情。
fn reveal_after_browse(model: &mut ShellViewModel, result: &Result<FileBrowserSnapshot, String>) {
    let Some(reveal) = model.inspect.search_ui.reveal_hit.as_ref() else {
        return;
    };
    if let Ok(snapshot) = result {
        let same = snapshot.repo_id == reveal.row.repo_id
            && normalize_directory(&snapshot.current_path) == reveal.parent
            && snapshot.special_location.as_deref() != Some("trash");
        if !same {
            return;
        }
    } else {
        model.inspect.search_ui.filter.hit_folder = None;
        eprintln!(
            "Nana 搜索结果所在目录读取失败，直接打开详情：{}",
            reveal.parent
        );
    }
    let Some(reveal) = model.inspect.search_ui.reveal_hit.take() else {
        return;
    };
    // 只在快照里找到文件时才开预览。目录、读失败或名单里没有这条都不在这里开预览。
    let open_preview = result.as_ref().ok().is_some_and(|snapshot| {
        snapshot
            .entries
            .iter()
            .any(|entry| entry.path == reveal.row.path && entry.kind == "file")
    });
    load_hit(model, reveal.row, open_preview);
}

/// 选中命中并读取详情。`open_preview` 时预览页在这份目录快照落地后就换上，不等详情回来。
fn load_hit(model: &mut ShellViewModel, row: SearchRow, open_preview: bool) {
    if open_preview {
        // 单击选中的同一条也要打开：清掉「只在右侧详情里看」。
        model.files.reveal_explicit_preview(&row.path);
        model.inspect.search_ui.arm_preview_after_browse();
    }
    model.inspect.begin_selection(&row.path);
    model.inspect.repo_id = Some(row.repo_id.clone());
    model.inspect.effects.push(InspectEffect::LoadAsset {
        repo_id: row.repo_id,
        asset_id: row.asset_id,
    });
}

/// 命中路径的父目录。根目录下的文件父目录是空串。
fn parent_path(path: &str) -> String {
    let path = normalize_directory(path);
    path.rsplit_once('/')
        .map(|(parent, _)| parent.to_string())
        .unwrap_or_default()
}

fn normalize_directory(path: &str) -> String {
    path.replace('\\', "/").trim_matches('/').to_string()
}

#[cfg(test)]
mod tests;
