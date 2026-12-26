//! 按取值筛选（分面）的状态：筛选的是哪个文件夹、它是哪种资源库、各字段的取值和数量，
//! 以及统计请求什么时候发。
//!
//! 算法：更多条件开着时，每次归约结束都按「仓库、文件夹、全部条件、数据版本、启用的类型插件」拼出现在该有的
//! 统计请求（[`FacetQuery`]）；和上次问的一样就不发，不一样就换代次重发。所以改条件、换文件夹、摘要重读
//! 都不用各自记得发请求。只收最近一代的结果。
//!
//! 资源库类型只看文件夹本身，不看条件：选了一个艺术家以后，栏里的字段不能跟着变。文件夹和数据都没换时
//! 沿用上次认出的类型，不再多问一次。
//!
//! 换文件夹时条件都不留，那是去了别处。打开搜索命中也会换文件夹，但不算去别处，条件仍算原来的文件夹。

use std::collections::BTreeSet;

use crate::backend::services::repository::{Facet, FacetFilter, FacetResponse};

use super::super::super::files::normalize_path;
use super::super::super::library_kind::{self, LibraryKind};
use super::super::super::workspace::{MainRegion, WorkspacePanel};
use super::super::super::{InspectEffect, ShellViewModel};
use super::super::InspectState;
use super::{SearchFilters, SearchRequestDraft, build_search_request};

/// 每个字段最多要几个取值，再多就不适合点选了。
pub(crate) const FACET_LIMIT: usize = 60;
/// 文件格式，每种文件夹都有的一栏。
pub(crate) const EXTENSION: &str = "extension";
/// 文件自己写明的资源库类型，只用来认类型，不成一栏。
const STATED_KIND: &str = "libraryKind";

/// 筛选的范围。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FilterScope {
    pub repo_id: Option<String>,
    /// 仓库里的文件夹，根目录是空串。
    pub path: String,
}

/// 一次统计问的是什么，相等就不用再问。
#[derive(Clone, Debug, PartialEq)]
pub struct FacetQuery {
    request: SearchRequestDraft,
    /// 仓库摘要重读过几次。
    version: u64,
    /// 启用的资源库类型插件，`标识@版本`。
    plugins: Vec<String>,
}

/// 派发出去的一次统计。
#[derive(Clone, Debug)]
pub struct FacetJob {
    query: FacetQuery,
    kinds: Vec<LibraryKind>,
    /// 同一个文件夹上次认出的情况，为空时要先认。
    known: Option<FolderFacts>,
}

/// 只看文件夹本身得出的情况，不受条件影响。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FolderFacts {
    /// 认出的资源库类型，认不出时没有。
    kind: Option<LibraryKind>,
    /// 里面出现过的扩展名，小写。类型候选按它列，选了一种以后别的类型仍能加选。
    pub(crate) extensions: Vec<String>,
}

/// 统计用到的一次后端请求，由派发侧转成 `FacetRequest`。
pub(crate) struct FacetAsk {
    pub request: SearchRequestDraft,
    pub fields: Vec<String>,
    pub limit: Option<usize>,
}

/// 统计结果。
#[derive(Clone, Debug, Default)]
pub struct FacetBoard {
    pub(crate) folder: FolderFacts,
    pub(crate) facets: Vec<Facet>,
}

/// 按取值筛选的状态。
#[derive(Clone, Debug, Default)]
pub(crate) struct FacetState {
    /// 条件算在哪个文件夹上。
    pub scope: FilterScope,
    /// 上次归约结束时的文件夹。
    seen: FilterScope,
    /// 正在为搜索命中打开的文件夹。
    pub hit_folder: Option<String>,
    /// 上一次搜索用的查询文字。输入中的字等搜索延时到了才算数。
    pub searched_query: String,
    version: u64,
    asked: Option<FacetQuery>,
    generation: u64,
    pub loading: bool,
    pub error: String,
    /// 统计结果；这个文件夹还没读回来时为空。
    pub board: Option<FacetBoard>,
    /// 这个文件夹认出的情况，为空是还没认。
    folder: Option<FolderFacts>,
    /// 展开看全部取值的字段。
    pub expanded: BTreeSet<String>,
    /// 「标签、颜色、形状和高级条件」展开着。
    pub more_open: bool,
    /// 启用的资源库类型和它们的标识，插件变了才重读清单。
    pub kinds: Vec<LibraryKind>,
    plugins: Vec<String>,
}

impl FacetState {
    /// 仓库摘要重读了，数量可能变了。
    pub(super) fn note_data_changed(&mut self) {
        self.version = self.version.wrapping_add(1);
    }

    /// 失败以后再试一次。
    pub(super) fn retry(&mut self) {
        self.asked = None;
    }

    /// 收下统计结果。过期的丢掉。
    pub(super) fn note_loaded(&mut self, generation: u64, result: Result<FacetBoard, String>) {
        if generation != self.generation {
            eprintln!("Nana 忽略过期的分面统计");
            return;
        }
        self.loading = false;
        match result {
            Ok(board) => {
                self.error.clear();
                self.folder = Some(board.folder.clone());
                self.board = Some(board);
            }
            Err(error) => {
                eprintln!("Nana 分面统计失败：{error}");
                self.error = error;
            }
        }
    }

    /// 只改条件算在哪个文件夹上，眼前的文件夹不变。
    pub(super) fn narrow(&mut self, path: String) {
        let repo_id = self.scope.repo_id.clone();
        self.enter(FilterScope { repo_id, path });
    }

    /// 条件不留了，范围也回到眼前的文件夹。
    pub(super) fn follow_seen(&mut self) {
        if self.scope != self.seen {
            self.enter(self.seen.clone());
        }
    }

    /// 换了范围：上一个文件夹的统计作废。
    fn enter(&mut self, scope: FilterScope) {
        self.scope = scope;
        self.generation = self.generation.wrapping_add(1);
        self.asked = None;
        self.folder = None;
        self.board = None;
        self.loading = false;
        self.error.clear();
        self.expanded.clear();
    }
}

/// 点一个取值：没选就加上，选了就去掉。字段的取值都去掉以后不留空条件。
pub(super) fn toggle(filters: &mut SearchFilters, key: &str, value: &str) {
    let Some(index) = filters.facets.iter().position(|facet| facet.key == key) else {
        filters.facets.push(FacetFilter {
            key: key.into(),
            values: vec![value.into()],
        });
        return;
    };
    let values = &mut filters.facets[index].values;
    // 统计把大小写不同的归成一个取值，显示哪种写法会变，选没选中也不分大小写。
    let same = |item: &String| item.to_lowercase() == value.to_lowercase();
    match values.iter().position(same) {
        Some(position) => {
            values.remove(position);
            if values.is_empty() {
                filters.facets.remove(index);
            }
        }
        None => values.push(value.into()),
    }
}

/// 归约结束：跟上文件夹，需要时重发统计，并把结果行（或视频页选集）的封面报给文件表面去解码。
pub(in crate::shell) fn settle(model: &mut ShellViewModel) {
    super::finder::settle(model);
    follow_folder(model);
    follow_plugins(model);
    ask(model);
    let covers = if model.workspace.panel == WorkspacePanel::Search {
        model
            .inspect
            .shown_hits()
            .iter()
            .filter_map(|row| row.thumbnail_path.clone())
            .collect()
    } else {
        // 选集、系列封面和模型的贴图也不一定在文件列表里，走同一条解码的路。
        let mut covers = crate::shell::media_page::pictures(model);
        covers.extend(crate::shell::model_page::covers(model));
        covers
    };
    model.files.set_search_covers(covers);
}

fn folder_of(path: &str) -> String {
    use crate::shell::archive_page::{is_inside, outer};
    let folder = |archive: &str| {
        archive
            .rsplit_once('/')
            .map(|(folder, _)| folder.to_string())
    };
    if is_inside(path) {
        folder(outer(path)).unwrap_or_default()
    } else {
        path.to_string()
    }
}

fn follow_folder(model: &mut ShellViewModel) {
    // 回收站不是资源库里的文件夹，进出回收站不算换范围。
    if model.workspace.panel == WorkspacePanel::Trash || model.files.trash {
        return;
    }
    let current = FilterScope {
        repo_id: model.workspace.active_repo_id.clone(),
        // 压缩包里不能按条件找，范围还是包所在的文件夹。
        path: folder_of(&normalize_path(&model.files.current_path)),
    };
    let state = &mut model.inspect.search_ui.filter;
    if state.seen == current {
        return;
    }
    let same_repo = state.seen.repo_id == current.repo_id;
    let for_hit = state.hit_folder.take().as_deref() == Some(current.path.as_str());
    state.seen = current.clone();
    if same_repo && for_hit {
        // 结果里打开的素材在别的文件夹里，条件和它的范围都不动。
        return;
    }
    state.enter(current);
    // 命中在别的资源库里，正在换过去：条件留着。
    if model.inspect.search_ui.after_switch.is_some() {
        return;
    }
    // 眼前就是按条件找的结果时按新范围重看，取值是上一个文件夹里的，不留；已经离开结果时条件全都不留。
    if super::finder::conditions_on_screen(model) {
        model.inspect.filters.facets.clear();
        super::finder::follow_scope(model);
    } else {
        model.inspect.forget_conditions();
    }
}

fn follow_plugins(model: &mut ShellViewModel) {
    let plugins = &model.admin.plugins;
    let enabled = plugins
        .iter()
        .filter(|plugin| plugin.enabled && plugin.contributes.get("libraryKind").is_some())
        .map(|plugin| format!("{}@{}", plugin.plugin_id, plugin.version))
        .collect::<Vec<_>>();
    let state = &mut model.inspect.search_ui.filter;
    if state.plugins != enabled {
        state.kinds = library_kind::library_kinds(plugins);
        state.plugins = enabled;
    }
}

fn ask(model: &mut ShellViewModel) {
    if !model.inspect.filter_bar_open
        || model.workspace.main_region() != MainRegion::HasRepository
        || model.navigation_locked()
    {
        return;
    }
    let InspectState {
        filters,
        search_ui,
        effects,
        ..
    } = &mut model.inspect;
    let state = &mut search_ui.filter;
    let Some(repo_id) = state.scope.repo_id.clone() else {
        return;
    };
    let mut request = build_search_request(&state.searched_query, filters, &state.scope);
    request.repo_id = Some(repo_id);
    request.path_prefix = state.scope.folder();
    // 顺序和条数不影响统计。
    request.sort_field = None;
    request.sort_direction = None;
    request.limit = None;
    let query = FacetQuery {
        request,
        version: state.version,
        plugins: state.plugins.clone(),
    };
    if state.asked.as_ref() == Some(&query) {
        return;
    }
    // 数据或插件变了，类型要重新认；只换条件时不用。
    if state
        .asked
        .as_ref()
        .is_none_or(|asked| asked.version != query.version || asked.plugins != query.plugins)
    {
        state.folder = None;
    }
    state.generation = state.generation.wrapping_add(1);
    state.loading = true;
    state.error.clear();
    state.asked = Some(query.clone());
    effects.push(InspectEffect::LoadFacets {
        generation: state.generation,
        job: FacetJob {
            query,
            kinds: state.kinds.clone(),
            known: state.folder.clone(),
        },
    });
}

impl FilterScope {
    /// 根目录不限制路径。
    pub(crate) fn folder(&self) -> Option<String> {
        (!self.path.is_empty()).then(|| self.path.clone())
    }

    /// 文件夹自己的名字，根目录为空。
    pub(crate) fn folder_name(&self) -> Option<&str> {
        self.path.rsplit('/').next().filter(|name| !name.is_empty())
    }
}

/// 在后台线程里统计：先认类型（认过就跳过），再按这种类型声明的字段加上格式去问。
pub(crate) fn load(
    job: FacetJob,
    fetch: impl Fn(FacetAsk) -> Result<FacetResponse, String>,
) -> Result<FacetBoard, String> {
    let request = job.query.request;
    let folder = match job.known {
        Some(folder) => folder,
        None => {
            let folder = FilterScope {
                repo_id: request.repo_id.clone(),
                path: request.path_prefix.clone().unwrap_or_default(),
            };
            let mut whole = build_search_request("", &SearchFilters::default(), &folder);
            whole.repo_id = folder.repo_id.clone();
            whole.path_prefix = folder.folder();
            let found = fetch(FacetAsk {
                request: whole,
                fields: vec![STATED_KIND.into(), EXTENSION.into()],
                limit: None,
            })?;
            let facet = |key: &str| found.facets.iter().find(|facet| facet.key == key);
            let extensions = facet(EXTENSION);
            FolderFacts {
                kind: library_kind::recognize(&job.kinds, facet(STATED_KIND), extensions).cloned(),
                extensions: extensions
                    .into_iter()
                    .flat_map(|facet| &facet.values)
                    .map(|value| value.value.to_lowercase())
                    .collect(),
            }
        }
    };
    let mut fields = folder
        .kind
        .iter()
        .flat_map(|kind| kind.facets.clone())
        .filter(|field| field != EXTENSION)
        .collect::<Vec<_>>();
    fields.push(EXTENSION.into());
    let response = fetch(FacetAsk {
        request,
        fields,
        limit: Some(FACET_LIMIT),
    })?;
    Ok(FacetBoard {
        folder,
        facets: response.facets,
    })
}

#[cfg(test)]
mod tests;
