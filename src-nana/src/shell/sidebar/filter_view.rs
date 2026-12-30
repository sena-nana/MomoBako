//! 按条件看的文件网格：把搜索框里现在的条件当成一个没存下来的智能文件夹来看。
//!
//! 它和智能文件夹共用面板、结果和过期判断，只是编号是临时的，查询按条件发而不是按文件夹发。
//! 每换一次条件换一个编号，先发出的查询后到时就对不上。

use super::super::ShellViewModel;
use super::super::files::{FileContext, leave_preview};
use super::super::files_view::previewing;
use super::super::workspace::{WorkspacePanel, WorkspaceState};
use super::{SidebarEffect, SidebarState};
use crate::backend::services::repository::SearchRequest;

/// 临时编号的前缀。真正的智能文件夹编号里没有斜杠。
const ID_PREFIX: &str = "filter/";

/// 正在按条件看的网格。
#[derive(Clone, Debug, PartialEq)]
pub struct FilterView {
    pub id: String,
    pub request: SearchRequest,
}

impl SidebarState {
    /// 正在按条件看的网格；打开的是存下来的智能文件夹时为 `None`。
    pub(crate) fn filter_view(&self) -> Option<&FilterView> {
        let active = self.active_smart_folder_id.as_deref();
        self.filter
            .as_ref()
            .filter(|view| Some(view.id.as_str()) == active)
    }

    /// 用这些条件看网格。条件没变、网格就在眼前、上次也没查失败时不重查。
    pub(crate) fn show_filter(&mut self, workspace: &mut WorkspaceState, request: SearchRequest) {
        let Some(repo_id) = workspace.active_repo_id.clone() else {
            eprintln!("Nana 没有活动仓库，不按条件看网格");
            return;
        };
        let shown = workspace.panel == WorkspacePanel::SmartFolder
            && self.smart_error.is_empty()
            && self
                .filter_view()
                .is_some_and(|view| view.request == request);
        workspace.panel = WorkspacePanel::SmartFolder;
        if shown {
            return;
        }
        self.filter_seq += 1;
        let id = format!("{ID_PREFIX}{}", self.filter_seq);
        self.active_smart_folder_id = Some(id.clone());
        self.filter = Some(FilterView { id, request });
        self.query_active(&repo_id);
    }

    /// 正看着的结果改成按这个请求看，编号不变，不查。以后重查用它。
    pub(in crate::shell) fn adopt(&mut self, request: SearchRequest) {
        if self.filter_view().is_some()
            && let Some(view) = &mut self.filter
        {
            view.request = request;
        }
    }

    /// 查正在看的智能文件夹或条件。随机排时重新洗一遍。
    pub(super) fn query_active(&mut self, repo_id: &str) {
        self.query_with(repo_id, None);
    }

    /// `seed` 是正在看的这份结果随机排用的种子，传回去次序不变。
    pub(super) fn query_with(&mut self, repo_id: &str, seed: Option<u64>) {
        let Some(id) = self.active_smart_folder_id.clone() else {
            return;
        };
        self.smart_loading = true;
        self.smart_error.clear();
        let seq = self.next_query();
        let repo_id = repo_id.to_string();
        self.effects.push(if self.filter_view().is_some() {
            SidebarEffect::QueryFilter {
                repo_id,
                view_id: id,
                seq,
                seed,
            }
        } else {
            SidebarEffect::QuerySmartFolder {
                repo_id,
                smart_folder_id: id,
                seq,
                seed,
            }
        });
    }
}

/// 条件变了以后该看哪里：有条件或者看着合集就看文件网格，在全部资源库里找时看命中列表，没有资源库时看搜索面板的
/// 说明，去掉了最后一个条件就回到文件面板。开着的预览会盖住结果，先收起来。
pub(in crate::shell) fn reveal(model: &mut ShellViewModel) {
    let request = model
        .inspect
        .search_request(model.workspace.active_repo_id.as_deref());
    let has_conditions = !model.inspect.criteria.is_empty();
    if previewing(model) {
        leave_preview(model);
    }
    let in_repository = model.workspace.active_repo_id.is_some();
    // 合集没有条件时也是这样看的。
    let narrowed = has_conditions || model.inspect.searched_collection().is_some();
    if narrowed && in_repository && !model.inspect.search_ui.everywhere {
        model.sidebar.show_filter(&mut model.workspace, request);
        return;
    }
    let filtering = model.workspace.panel == WorkspacePanel::SmartFolder
        && model.sidebar.filter_view().is_some();
    if filtering {
        model.sidebar.filter = None;
        model.sidebar.active_smart_folder_id = None;
        model.sidebar.smart_result = None;
        model.sidebar.smart_loading = false;
        model.files.set_virtual_rows(Vec::new());
    }
    if has_conditions || !in_repository {
        model.workspace.panel = WorkspacePanel::Search;
        return;
    }
    if !filtering && model.workspace.panel != WorkspacePanel::Search {
        return;
    }
    model.workspace.panel = WorkspacePanel::Files;
    // 看网格的时候换过排序或目录变过，当时都没有重读目录。
    let context = FileContext::from_model(model);
    model.files.reload_silent(&context);
}
