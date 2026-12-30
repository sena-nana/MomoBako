//! 文件面板里按库类型浏览：专辑、艺术家、时间线、最近、缺信息这些视图。
//!
//! 文件夹认出是哪一种资源库（`library_kind.rs`）以后，头部多一排视图标签。选中一个视图时，列表换成
//! 这个文件夹连同子文件夹里的内容：封面视图是一组一张卡片，点「打开」列出这一组的文件；时间线和列表
//! 直接是文件。文件行放在 `FilesState::category_rows`，所以选择、菜单、批量编辑和缩略图都走原来的路。
//!
//! 算法：每次归约结束时 [`settle`] 比较「现在看的文件夹」和手上数据属于的文件夹，不同就重新统计认类型，
//! 认出来还有原来选着的那种视图就接着读，没有就回到文件列表。请求都带代次，换过文件夹、视图或排序以后，
//! 旧结果回来直接丢掉。文件一页一页读完，第一页到了就能看；已经在看的内容重读时一次读回同样多，不闪也不跳。

use crate::backend::services::repository::{
    Condition, EntryGroup, EntryScope, Facet, FacetRequest, FacetResponse, FileBrowserSnapshot,
    GroupRequest, GroupResponse, GroupSelection, GroupsSummary, GroupsSummaryRequest,
    ScopeEntriesRequest,
};

use super::ShellViewModel;
use super::archive_page;
use super::conditions::fields;
use super::files::{FileContext, FileRow, FileSort, LibraryRows, SelectionMode, SortField};
use super::library_kind::{
    DEFAULT_UNIT, LibraryKind, LibraryView, ViewLayout, entry_sort, library_kinds, recognize,
};
use super::workspace::{LibraryCategory, WorkspacePanel};

mod chosen;
mod reduce;
pub(super) mod words;

use chosen::Chosen;
pub(super) use reduce::reduce;

/// 文件第一页读多少，先让人看到东西。
const FIRST_PAGE: usize = 400;
/// 后面每一页读多少。
const NEXT_PAGE: usize = 5000;
/// 详情里先列出组里前几个文件。
const TRACKS: usize = 5;

/// 手上的数据属于哪个文件夹。
#[derive(Clone, Debug, PartialEq, Eq)]
struct Place {
    repo_id: String,
    path: String,
}

/// 读回来的文件给谁用。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntriesFor {
    /// 列表的行。`append` 时接在后面。
    Rows { append: bool },
    /// 详情里列的这一组的前几个。
    Tracks(String),
    /// 整组拿去播放。
    Play,
}

/// 视图要服务做的事。结果带着同一个代次回来。
#[derive(Clone, Debug)]
pub enum LibraryViewEffect {
    Recognize {
        generation: u64,
        request: FacetRequest,
    },
    Groups {
        generation: u64,
        request: GroupRequest,
    },
    Entries {
        generation: u64,
        purpose: EntriesFor,
        request: ScopeEntriesRequest,
    },
    /// 数选中的几组一共多少。
    Summarize {
        generation: u64,
        request: GroupsSummaryRequest,
    },
}

/// 视图的界面消息和服务结果。
#[derive(Clone, Debug)]
pub enum LibraryViewMessage {
    /// 切到一个视图；`None` 是「文件」。
    SelectView(Option<String>),
    /// 点了一组，按着 Ctrl 和 Shift 时和点文件一样。
    SelectGroup(String),
    /// 用方向键走到一组。`extend` 时从锚点选到这里。
    MoveToGroup {
        group_id: String,
        extend: bool,
    },
    SelectAllGroups,
    ClearGroups,
    /// 列出这一组的文件。`select_all` 时读完全选，接着批量编辑。
    OpenGroup {
        group_id: String,
        select_all: bool,
    },
    /// 从一组回到全部组。
    CloseGroup,
    PlayGroup(String),
    /// 重读没读出来的内容。
    Retry,
    Recognized {
        generation: u64,
        result: Result<FacetResponse, String>,
    },
    GroupsLoaded {
        generation: u64,
        result: Result<GroupResponse, String>,
    },
    EntriesLoaded {
        generation: u64,
        purpose: EntriesFor,
        result: Result<FileBrowserSnapshot, String>,
    },
    Summarized {
        generation: u64,
        result: Result<GroupsSummary, String>,
    },
}

/// 选中的一组在详情里列出的前几个文件。
#[derive(Clone, Debug, Default)]
struct Tracks {
    group_id: String,
    rows: Vec<FileRow>,
}

/// 库类型视图的状态。
#[derive(Clone, Debug, Default)]
pub struct LibraryViewsState {
    place: Option<Place>,
    /// 这个文件夹的扩展名和 `libraryKind` 统计，插件启停以后不用重读就能重新认。
    facets: Vec<Facet>,
    kind: Option<LibraryKind>,
    /// 认类型时的插件：启用了哪些。
    plugins: Vec<String>,
    /// 选着的视图。换文件夹时留着，新文件夹也有这个视图就接着用。
    active: Option<String>,
    /// 用户换过的排序，换视图时回到清单写的那种。
    sort: Option<FileSort>,
    /// 认类型的请求代次。
    kind_generation: u64,
    /// 视图内容的请求代次。
    generation: u64,
    /// 播放请求的代次。后台重读内容不作废它，连点两组时后点的算数。
    play_generation: u64,
    recognizing: bool,
    /// 还没有可以看的内容。
    loading: bool,
    /// 上一次读取的错误。手上有内容时照样显示内容，错误写在状态条。
    error: String,
    /// 没有内容可看，只能显示错误。
    blocked: bool,
    groups: Vec<EntryGroup>,
    /// 范围里的文件数，和没有分组字段的文件数。
    total: usize,
    missing: usize,
    /// 列表文件的总数，可能比已经读回来的多。
    rows_total: usize,
    chosen: Chosen,
    /// 打开着的一组。
    opened: Option<EntryGroup>,
    select_all: bool,
    tracks: Tracks,
    effects: Vec<LibraryViewEffect>,
}

impl LibraryViewsState {
    pub fn take_effects(&mut self) -> Vec<LibraryViewEffect> {
        std::mem::take(&mut self.effects)
    }

    /// 视图标签：编号和名字，不含「文件」。没认出类型时是空的。
    pub(super) fn tabs(&self) -> Vec<(String, String)> {
        self.kind
            .iter()
            .flat_map(|kind| &kind.views)
            .map(|view| (view.id.clone(), view.label.clone()))
            .collect()
    }

    /// 正在看的视图。看文件列表时是 `None`。
    pub(super) fn view(&self) -> Option<&LibraryView> {
        self.place.as_ref()?;
        let active = self.active.as_deref()?;
        self.kind
            .as_ref()?
            .views
            .iter()
            .find(|view| view.id == active)
    }

    /// 数文件用的量词，由类型的清单声明。
    pub(super) fn unit(&self) -> &str {
        self.kind.as_ref().map_or(DEFAULT_UNIT, |kind| &kind.unit)
    }

    /// 列表现在画什么。
    pub(super) fn body(&self) -> Option<ViewBody<'_>> {
        // 刚换到这个文件夹、还没认出类型，原来选着的视图可能接着有。
        if self.place.is_some() && self.recognizing && self.active.is_some() {
            return Some(ViewBody::Loading);
        }
        let view = self.view()?;
        if self.blocked {
            return Some(ViewBody::Failed(&self.error));
        }
        if self.loading {
            return Some(ViewBody::Loading);
        }
        if self.opened.is_some() {
            return Some(ViewBody::Files);
        }
        Some(match view.layout {
            ViewLayout::Cards => ViewBody::Groups(&self.groups),
            ViewLayout::Timeline => ViewBody::Timeline,
            ViewLayout::List => ViewBody::Files,
        })
    }

    /// 有内容可看，但上一次没读完整。
    pub(super) fn partial_error(&self) -> Option<&str> {
        (!self.blocked && self.view().is_some() && !self.error.is_empty())
            .then_some(self.error.as_str())
    }

    pub(super) fn opened(&self) -> Option<&EntryGroup> {
        self.view().and(self.opened.as_ref())
    }

    /// 选中那一组的前几个文件，还没读回来时是空的。
    pub(super) fn selected_tracks(&self) -> &[FileRow] {
        if self.chosen.primary.as_deref() == Some(&self.tracks.group_id) {
            &self.tracks.rows
        } else {
            &[]
        }
    }

    /// 这个视图的全部组。时间线的一组是一个月。
    pub(super) fn groups(&self) -> &[EntryGroup] {
        &self.groups
    }

    pub(super) fn counts(&self) -> (usize, usize) {
        (self.total, self.missing)
    }

    pub(super) fn rows_total(&self) -> usize {
        self.rows_total
    }

    /// 视图的排序和能换的字段。打开着一组、或者只能按一种顺序看时字段是空的。
    pub(super) fn sorting(&self) -> Option<(FileSort, Vec<SortField>)> {
        let view = self.view()?;
        let mut fields = match view.layout {
            _ if self.opened.is_some() => Vec::new(),
            ViewLayout::Cards => std::iter::once(SortField::Name)
                .chain(view.subtitle.iter().cloned().map(SortField::Metadata))
                .collect(),
            ViewLayout::Timeline => vec![SortField::Metadata(first_key(view).to_string())],
            ViewLayout::List => SortField::ALL.to_vec(),
        };
        let sort = self.sort.clone().unwrap_or_else(|| default_sort(view));
        if !fields.is_empty() && !fields.contains(&sort.field) {
            fields.push(sort.field.clone());
        }
        Some((sort, fields))
    }

    /// 换排序并重读。不在视图里时返回 `false`，由文件列表自己排。
    pub(super) fn set_sort(&mut self, sort: FileSort) -> bool {
        let Some((current, fields)) = self.sorting() else {
            return false;
        };
        if sort != current && fields.contains(&sort.field) {
            self.sort = Some(sort);
            self.request_content(0);
        }
        true
    }

    fn scope(&self) -> EntryScope {
        let Some(place) = &self.place else {
            return EntryScope::default();
        };
        EntryScope {
            repo_id: place.repo_id.clone(),
            condition: within(&place.path).and(match &self.kind {
                Some(kind) if !kind.extensions.is_empty() => {
                    Condition::field(fields::EXTENSION, "is", kind.extensions.clone())
                }
                _ => Condition::default(),
            }),
            ..EntryScope::default()
        }
    }

    /// 统计这个文件夹里有哪些扩展名和写明的类型。
    fn request_kind(&mut self) {
        // 离开了文件夹也换代次，还在路上的统计回来时丢掉。
        self.kind_generation += 1;
        let Some(place) = self.place.clone() else {
            return;
        };
        let request = FacetRequest {
            scope: EntryScope {
                repo_id: place.repo_id,
                condition: within(&place.path),
                ..EntryScope::default()
            },
            fields: vec!["libraryKind".into(), fields::EXTENSION.into()],
            limit: None,
        };
        self.effects.push(LibraryViewEffect::Recognize {
            generation: self.kind_generation,
            request,
        });
    }

    /// 读正在看的视图。`keep` 是已经画着的行数，重读时第一页至少读回这么多。
    fn request_content(&mut self, keep: usize) {
        let Some(view) = self.view().cloned() else {
            return;
        };
        self.generation += 1;
        self.error.clear();
        self.loading |= std::mem::take(&mut self.blocked);
        if self.opened.is_none() && view.layout != ViewLayout::List {
            let (sort, _) = self.sorting().unwrap_or_default();
            let field = match sort.field {
                SortField::Metadata(key) if view.layout == ViewLayout::Cards => key,
                _ => "name".into(),
            };
            let request = GroupRequest {
                scope: self.scope(),
                group_by: view.group_by.clone(),
                title: view.title.clone(),
                subtitle: view.subtitle.clone(),
                sort: Some(crate::backend::services::repository::SearchSort {
                    field,
                    direction: if sort.descending { "desc" } else { "asc" }.into(),
                }),
                offset: None,
                limit: None,
            };
            self.effects.push(LibraryViewEffect::Groups {
                generation: self.generation,
                request,
            });
        }
        if self.opened.is_some() || view.layout != ViewLayout::Cards {
            self.request_rows(0, keep.max(FIRST_PAGE), false);
        }
    }

    fn request_rows(&mut self, offset: usize, limit: usize, append: bool) {
        let Some(view) = self.view() else {
            return;
        };
        let (group, sort) = if let Some(group) = &self.opened {
            (selection(view, group), view.item_sort.clone())
        } else {
            let (sort, _) = self.sorting().unwrap_or_default();
            let sort = entry_sort(&sort.field.value(), sort.direction());
            let missing = view.missing.then(|| GroupSelection {
                group_by: view.group_by.clone(),
                group_id: None,
            });
            (missing, vec![sort])
        };
        let request = ScopeEntriesRequest {
            scope: self.scope(),
            group,
            sort,
            offset: Some(offset),
            limit: Some(limit),
        };
        self.effects.push(LibraryViewEffect::Entries {
            generation: self.generation,
            purpose: EntriesFor::Rows { append },
            request,
        });
    }

    /// 读一组的文件：详情里的前几个，或者整组拿去播放。
    fn request_group(&mut self, group_id: &str, purpose: EntriesFor) {
        let Some(view) = self.view() else {
            return;
        };
        let Some(group) = self.groups.iter().find(|group| group.group_id == group_id) else {
            eprintln!("Nana 视图里没有这一组：{group_id}");
            return;
        };
        let play = purpose == EntriesFor::Play;
        let request = ScopeEntriesRequest {
            scope: self.scope(),
            group: selection(view, group),
            sort: view.item_sort.clone(),
            offset: None,
            limit: matches!(purpose, EntriesFor::Tracks(_)).then_some(TRACKS),
        };
        self.play_generation += u64::from(play);
        self.effects.push(LibraryViewEffect::Entries {
            generation: if play {
                self.play_generation
            } else {
                self.generation
            },
            purpose,
            request,
        });
    }

    fn request_tracks(&mut self, group_id: &str) {
        self.request_group(group_id, EntriesFor::Tracks(group_id.to_string()));
    }

    fn clear_content(&mut self) {
        self.generation += 1;
        self.loading = false;
        self.error.clear();
        self.blocked = false;
        self.groups.clear();
        self.total = 0;
        self.missing = 0;
        self.rows_total = 0;
        self.chosen = self.chosen.cleared();
        self.opened = None;
        self.select_all = false;
        self.tracks = Tracks::default();
    }
}

/// 列表区画什么。
#[derive(Clone, Copy, Debug)]
pub(super) enum ViewBody<'a> {
    Loading,
    Failed(&'a str),
    Groups(&'a [EntryGroup]),
    Timeline,
    Files,
}

/// 分组的第一个字段，去掉 `:month` 这类归并写法。
pub(super) fn first_key(view: &LibraryView) -> &str {
    let field = view.group_by.first().map_or("", String::as_str);
    field.split(':').next().unwrap_or(field)
}

/// 清单写了就用清单的。没写时封面按名称，时间线从新到旧，列表按名称。
fn default_sort(view: &LibraryView) -> FileSort {
    if let Some(sort) = &view.sort {
        let field = if view.layout == ViewLayout::Cards && sort.field != "name" {
            SortField::Metadata(sort.field.clone())
        } else {
            return FileSort::parse(&entry_sort(&sort.field, "").field, &sort.direction);
        };
        return FileSort {
            field,
            descending: sort.direction == "desc",
        };
    }
    if view.layout == ViewLayout::Timeline {
        return FileSort {
            field: SortField::Metadata(first_key(view).to_string()),
            descending: true,
        };
    }
    FileSort::default()
}

fn selection(view: &LibraryView, group: &EntryGroup) -> Option<GroupSelection> {
    Some(GroupSelection {
        group_by: view.group_by.clone(),
        group_id: Some(group.group_id.clone()),
    })
}

/// 现在看的是哪个文件夹。回收站、分类、智能文件夹、来源自己分页的资源库都没有这些视图。
fn place_of(model: &ShellViewModel, previous: Option<&Place>) -> Option<Place> {
    let ctx = FileContext::from_model(model);
    let showing = model.workspace.panel == WorkspacePanel::Files
        && model.workspace.library_category == LibraryCategory::All
        && ctx.sortable
        && !ctx.missing
        && archive_page::inside(model).is_none();
    let repo_id = ctx.repo_id.filter(|_| showing)?;
    // 目录还没读回来：先留在原来的地方，不为一路点过去的文件夹各统计一次。
    if model.files.loading || !model.files.error.is_empty() {
        return previous.filter(|place| place.repo_id == repo_id).cloned();
    }
    model
        .files
        .shows_directory(&model.files.current_path, false)
        .then(|| Place {
            repo_id,
            path: model.files.current_path.clone(),
        })
}

/// 归约收尾：文件夹换了就重新认类型；插件启停过就按手上的统计再认一次；最后把行的来源告诉文件表面。
pub(super) fn settle(model: &mut ShellViewModel) {
    let place = place_of(model, model.library_views.place.as_ref());
    let views = &mut model.library_views;
    if place != views.place {
        let moved =
            matches!((&place, &views.place), (Some(new), Some(old)) if new.repo_id == old.repo_id);
        views.clear_content();
        if !moved {
            views.kind = None;
        }
        views.place = place;
        views.facets.clear();
        views.recognizing = views.place.is_some();
        views.request_kind();
        if views.place.is_some() {
            model.files.clear_library_rows();
        } else {
            // 离开文件夹：行可能已经是分类视图的，按现在的面板重新取一次。
            model.files.set_library_rows(LibraryRows::Off);
            model.sync_category_rows();
        }
    }
    let views = &model.library_views;
    if views.place.is_some() && !views.facets.is_empty() {
        let enabled = enabled_plugins(model);
        if enabled != views.plugins {
            model.library_views.plugins = enabled;
            apply_kind(model);
        }
    }
    let views = &model.library_views;
    let rows = match views.body() {
        None => LibraryRows::Off,
        Some(ViewBody::Files | ViewBody::Timeline) => LibraryRows::Files,
        Some(_) => LibraryRows::Hidden,
    };
    model.files.set_library_rows(rows);
    let ctx = FileContext::from_model(model);
    model.files.reread_stale_rows(&ctx);
}

/// 只看这个文件夹里的；根目录时不限。
fn within(path: &str) -> Condition {
    if path.is_empty() {
        Condition::default()
    } else {
        Condition::field(fields::FOLDER, "within", path)
    }
}

fn enabled_plugins(model: &ShellViewModel) -> Vec<String> {
    model
        .admin
        .plugins
        .iter()
        .filter(|plugin| plugin.enabled)
        .map(|plugin| plugin.plugin_id.clone())
        .collect()
}

/// 按手上的统计认类型。认出的类型没有原来选着的视图时回到文件列表。
fn apply_kind(model: &mut ShellViewModel) {
    let kinds = library_kinds(&model.admin.plugins);
    let views = &mut model.library_views;
    let facet = |key: &str| views.facets.iter().find(|facet| facet.key == key);
    let kind = recognize(&kinds, facet("libraryKind"), facet(fields::EXTENSION)).cloned();
    let same = kind == views.kind && !views.recognizing;
    views.kind = kind;
    views.recognizing = false;
    if same {
        return;
    }
    if views.view().is_none() {
        views.active = None;
        views.clear_content();
        model.files.clear_library_rows();
        return;
    }
    views.clear_content();
    views.loading = true;
    views.request_content(0);
    model.files.clear_library_rows();
}

/// 资源库的内容变过：在后台重新统计，正在看的视图也重读，画面留到新内容回来。
pub(super) fn refresh(model: &mut ShellViewModel) {
    model.group_list.mark_stale();
    let shown = model.files.category_rows.len();
    let views = &mut model.library_views;
    if views.place.is_none() {
        return;
    }
    views.request_kind();
    if !views.recognizing {
        reload(views, shown);
    }
}

/// 重读正在看的视图和选中的那一组。`shown` 是已经画着的行数。
fn reload(views: &mut LibraryViewsState, shown: usize) {
    if views.view().is_none() {
        return;
    }
    views.request_content(shown);
    if let Some(group_id) = views.chosen.primary.clone() {
        views.request_tracks(&group_id);
    }
}

#[cfg(test)]
mod chosen_tests;
#[cfg(test)]
mod read_tests;
#[cfg(test)]
mod tests;
