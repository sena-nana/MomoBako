//! 搜索与筛选状态：生效的条件、搜索结果和仓库摘要候选。
//!
//! 也管打开搜索命中。挑取值、改评分、库类型快捷方式和清除都会切到搜索面板并重新查询。

use std::collections::{BTreeMap, HashSet};

use serde_json::Value;

use crate::backend::services::repository::{
    Condition, FileBrowserSnapshot, RepositorySnapshot, RepositoryTagGroup, SearchHit,
    SearchRequest, SearchSort,
};

use super::super::conditions::{self, fields};
use super::super::workspace::{LibraryCategory, WorkspacePanel};
use super::super::workspace_refresh::SilentMessage;
use super::super::{ShellMessage, ShellPage, ShellViewModel};
use super::{InspectEffect, InspectMessage, InspectState};

mod criteria;
pub(in crate::shell) mod facets;
pub(in crate::shell) mod finder;
pub(in crate::shell) mod pills;
pub(in crate::shell) mod save;
pub(in crate::shell) mod suggest;
pub use criteria::Criteria;
pub use facets::{FacetBoard, FacetJob};
pub(crate) use facets::{FacetState, FilterScope, load as load_facets};

/// 结果列表一批显示多少条。
pub(crate) const HIT_BATCH: usize = 200;

/// 一次取回来的一段命中。
#[derive(Clone, Debug, Default)]
pub struct SearchPage {
    pub rows: Vec<SearchRow>,
    /// 一共命中几条，不只这一段。
    pub total: usize,
    /// 全部命中都是同一种类型时是哪种。
    pub kind: Option<String>,
    /// 随机排用的种子。
    pub seed: Option<u64>,
}

/// 命中里还没取回来的那些。
#[derive(Clone, Debug, Default)]
pub(in crate::shell) struct RestHits {
    pub count: usize,
    /// 连同没取回来的，都是哪一种类型。
    pub kind: Option<String>,
    /// 随机排用的种子，取下一段时传回去。
    seed: Option<u64>,
    /// 下一段正在取。
    asking: bool,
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

/// 仓库摘要里一项素材的标签，标签候选从这里取。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AssetFacet {
    pub path: String,
    pub tags: Vec<String>,
}

/// 搜索面板的附加状态：仓库摘要候选、要切到搜索面板的标记和等待目录的命中。
#[derive(Clone, Debug, Default)]
pub struct SearchUi {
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
    /// 命中里还没取回来的。
    pub(in crate::shell) rest: RestHits,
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
            InspectMessage::RunSearch => self.run_search(active_repo),
            InspectMessage::ToggleFilterBar => self.filter_bar_open = !self.filter_bar_open,
            InspectMessage::ToggleValue { field, value } => {
                conditions::toggle(&mut self.criteria.items, &field, &value);
                self.search_again(active_repo);
            }
            InspectMessage::SetSort(sort) => {
                self.criteria.sort = sort;
                self.search_again(active_repo);
            }
            InspectMessage::ToggleFacetValues(key) => {
                let expanded = &mut self.search_ui.filter.expanded;
                if !expanded.remove(&key) {
                    expanded.insert(key);
                }
            }
            InspectMessage::FacetsLoaded { generation, result } => {
                self.search_ui.filter.note_loaded(generation, result)
            }
            InspectMessage::RetryFacets => self.search_ui.filter.retry(),
            InspectMessage::ShowMoreHits => self.fetch_more_hits(active_repo),
            InspectMessage::SetMinimumRating(value) => {
                self.criteria.set_rating(value);
                self.search_again(active_repo);
            }
            InspectMessage::ClearFilters => {
                self.criteria = Criteria::default();
                self.search_again(active_repo);
            }
            InspectMessage::SearchColor(color) => {
                self.search_ui.everywhere = false;
                self.criteria = Criteria::default();
                conditions::toggle(&mut self.criteria.items, fields::COLOR, &color);
                self.search_again(active_repo);
            }
            InspectMessage::ApplyShortcut { conditions, sort } => {
                self.apply_shortcut(conditions, sort);
                self.search_again(active_repo);
            }
            InspectMessage::SearchFinished { generation, result } => {
                self.note_search(generation, result)
            }
            InspectMessage::OpenHit { repo_id, asset_id } => self.request_hit(&repo_id, &asset_id),
            _ => eprintln!("Nana 搜索归约收到非搜索消息"),
        }
    }

    /// 条件或顺序变了：切到按条件看的结果并重新查。
    fn search_again(&mut self, active_repo: Option<&str>) {
        self.search_ui.reveal_panel = true;
        self.run_search(active_repo);
    }

    /// 库类型快捷方式：它说到的字段换成它的条件，别的条件不动，顺序照它的。
    fn apply_shortcut(&mut self, added: Vec<Condition>, sort: Vec<SearchSort>) {
        for condition in &added {
            condition.each_field(&mut |leaf| self.criteria.put(&leaf.field, None));
        }
        self.criteria.items.extend(added);
        self.criteria.sort = sort;
    }

    /// 按现在的条件找。结果看文件网格时由网格自己查（`sidebar::reveal`），命中列表只用在全部
    /// 资源库里找的时候。没有任何条件时清空结果，不发请求，结果区回到等条件。
    ///
    /// 在全部资源库里找时只能是打的字；有了别的条件就回到当前资源库。
    fn run_search(&mut self, active_repo: Option<&str>) {
        self.search_generation += 1;
        let generation = self.search_generation;
        self.search_ui.rest = RestHits::default();
        self.search_ui.everywhere &= self.criteria.only_words();
        let stranded = active_repo.is_none() && !self.criteria.only_words();
        if stranded {
            eprintln!("Nana 筛选需要活动仓库");
        }
        let in_grid = active_repo.is_some() && !self.search_ui.everywhere;
        if stranded || in_grid || self.criteria.is_empty() {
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
            request: SearchRequest {
                limit: Some(HIT_BATCH),
                ..self.search_request(active_repo)
            },
        });
    }

    /// 接着取下一段命中。取的时候列表照旧，回来以后接在后面。
    fn fetch_more_hits(&mut self, active_repo: Option<&str>) {
        let rest = &mut self.search_ui.rest;
        if rest.count == 0 || std::mem::replace(&mut rest.asking, true) {
            return;
        }
        let seed = rest.seed;
        self.search_generation += 1;
        self.effects.push(InspectEffect::Search {
            generation: self.search_generation,
            request: SearchRequest {
                seed,
                offset: self.results.len(),
                limit: Some(HIT_BATCH),
                ..self.search_request(active_repo)
            },
        });
    }

    /// 现在的条件拼成的请求。
    pub(crate) fn search_request(&self, active_repo: Option<&str>) -> SearchRequest {
        if self.search_ui.everywhere {
            return self.criteria.request(&FilterScope::default());
        }
        self.local_request(active_repo)
    }

    /// 同样的条件，只在当前资源库的范围里找。
    fn local_request(&self, active_repo: Option<&str>) -> SearchRequest {
        self.criteria.request(&FilterScope {
            repo_id: active_repo.map(str::to_string),
            path: self.search_ui.filter.scope.path.clone(),
            collection: self.search_ui.filter.scope.collection.clone(),
        })
    }

    /// 有条件可存。智能文件夹里写不了合集，在合集里找的不能存。
    pub(in crate::shell) fn can_save_search(&self) -> bool {
        !self.criteria.is_empty() && self.searched_collection().is_none()
    }

    /// 条件算在哪个合集里。
    pub(in crate::shell) fn searched_collection(&self) -> Option<&str> {
        let scope = &self.search_ui.filter.scope;
        let here = !self.search_ui.everywhere;
        scope.collection.as_deref().filter(|_| here)
    }

    /// 从头看一个合集：原来的条件不留。
    pub(in crate::shell) fn enter_collection(&mut self, collection_id: &str) {
        self.forget_conditions();
        let filter = &mut self.search_ui.filter;
        filter.narrow_to_collection(collection_id.to_string());
    }

    /// 合集没有了：条件留着，在整个资源库里找。
    pub(in crate::shell) fn leave_collection(&mut self) {
        self.search_ui.filter.narrow(String::new());
    }

    /// 只接受最近一次请求的结果。成功时哪怕一条都没有也算跑完；失败时保留上一批结果并写出错误。
    fn note_search(&mut self, generation: u64, result: Result<SearchPage, String>) {
        if generation != self.search_generation {
            eprintln!("Nana 忽略过期的搜索结果");
            return;
        }
        self.searching = false;
        let more = std::mem::take(&mut self.search_ui.rest.asking);
        match result {
            Ok(page) => {
                if !more {
                    self.results.clear();
                }
                // 取这一段以前又删过或加过文件时会重一两条。
                let known = self.results.iter();
                let known = known
                    .map(|row| (row.repo_id.clone(), row.path.clone()))
                    .collect::<HashSet<_>>();
                let empty = page.rows.is_empty();
                let fresh = page.rows.into_iter();
                self.results.extend(
                    fresh.filter(|row| !known.contains(&(row.repo_id.clone(), row.path.clone()))),
                );
                let count = page.total.saturating_sub(self.results.len());
                self.search_ui.rest = RestHits {
                    count: if empty { 0 } else { count },
                    kind: page.kind,
                    seed: page.seed,
                    asking: false,
                };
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

    /// 不再按条件看：条件和结果都清掉。
    fn forget_conditions(&mut self) {
        self.search_generation += 1;
        self.search_ui.everywhere = false;
        self.search_ui.rest = RestHits::default();
        self.results.clear();
        self.criteria = Criteria::default();
        self.searching = false;
        self.searched = false;
        self.search_error.clear();
        self.search_ui.filter.follow_seen();
        self.search_ui.at_hit = false;
    }

    /// 切换资源库时清空结果和条件，收起搜索框的面板。
    ///
    /// 为了打开别的资源库里的一条命中而切换时，条件和命中列表都留着，返回还能接着看。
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
