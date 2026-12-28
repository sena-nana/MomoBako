//! 智能文件夹增改删和查询的结果落到壳层上。
//!
//! 新建以后打开新建的那个，编辑以后重查正在看的结果，删掉正在看的（连同它的
//! 祖先）以后回到文件面板。查询结果记下文件夹名、和祖先合并以后的筛选与条数，文件页头据此写标题和那句话。
//!
//! 编辑了正在看的文件夹的祖先（继承的条件跟着变）或者把它挪了位置
//! 也重查；只在智能文件夹面板开着时重查，不把在别的面板上的用户拉回来；删除以后只有正在看的被删了才回文件
//! 面板，没打开智能文件夹时删掉任何一个都不切面板。

use crate::backend::services::repository::EntryQuery;

use super::super::conditions::words::cut;
use super::super::conditions::{self, items_of};
use super::super::files::VirtualQuery;
use super::super::inspect::search::pills;
use super::super::status::FailureSource;
use super::super::{ShellViewModel, WorkspacePanel};
use super::{SidebarSmartFolder, SidebarState, smart_ancestor_ids};

/// 没有打开的智能文件夹、也找不到名字时文件页头的标题。
const FALLBACK_TITLE: &str = "智能文件夹";

/// 一次增改删改的是哪个智能文件夹。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SmartFolderChange {
    /// 新建；带服务交回的新文件夹标识，没交回时为 `None`。
    Created(Option<String>),
    Updated(String),
    Deleted(String),
}

/// 增改删成功以后交回的东西：整棵智能文件夹树，和这次改的是哪个。
#[derive(Clone, Debug)]
pub struct SmartFolderOutcome {
    pub folders: Vec<SidebarSmartFolder>,
    pub change: SmartFolderChange,
}

/// 一次查询的结果。
#[derive(Clone, Debug)]
pub struct SmartFolderResult {
    pub name: String,
    /// 连同父级一起的条件。
    pub query: EntryQuery,
    /// 认不出来的条件，写给用户看。
    pub unread: Vec<String>,
    /// 交给文件列表的只读行。
    pub found: VirtualQuery,
}

/// 最近一次查询的情况，文件页头照它写条数。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SmartResultSummary {
    pub smart_folder_id: String,
    pub name: String,
    pub count: usize,
    pub query: EntryQuery,
    pub unread: Vec<String>,
    /// 随机排用的种子。
    pub seed: Option<u64>,
}

impl SmartResultSummary {
    /// 从一次查询结果算摘要。
    pub fn of(smart_folder_id: &str, result: &SmartFolderResult) -> Self {
        Self {
            smart_folder_id: smart_folder_id.to_string(),
            name: result.name.clone(),
            count: result.found.count,
            query: result.query.clone(),
            unread: result.unread.clone(),
            seed: result.found.seed,
        }
    }

    /// 有认不出来的条件时接在条数后面说明是哪几条，免得只看到东西变少。
    pub(crate) fn unread_note(&self) -> String {
        match self.unread.as_slice() {
            [] => String::new(),
            unread => {
                let named = unread.iter().map(|text| cut(text)).collect::<Vec<_>>();
                format!("，有条件认不出来：{}", named.join("；"))
            }
        }
    }

    /// 只收一种类型时是哪种。
    pub(crate) fn only_kind(&self) -> Option<String> {
        conditions::only_kind(&items_of(self.query.condition.clone()))
    }
}

impl SidebarState {
    /// 文件页头的标题：正在看的智能文件夹的名字。在整棵树里找（子级也找得到）；树里还没有时用查询结果
    /// 带回的名字，都没有时写「智能文件夹」。
    pub fn smart_title(&self) -> String {
        let Some(active) = self.active_smart_folder_id.as_deref() else {
            return FALLBACK_TITLE.into();
        };
        find_folder(&self.smart_folders, active)
            .map(|folder| folder.name.clone())
            .or_else(|| {
                self.smart_result
                    .as_ref()
                    .filter(|summary| summary.smart_folder_id == active)
                    .map(|summary| summary.name.clone())
            })
            .unwrap_or_else(|| FALLBACK_TITLE.into())
    }

    /// 正在看的这一个的查询结果；换了、新的还没查回来时为 `None`。
    pub(crate) fn shown_result(&self) -> Option<&SmartResultSummary> {
        let active = self.active_smart_folder_id.as_deref();
        self.smart_result
            .as_ref()
            .filter(|summary| Some(summary.smart_folder_id.as_str()) == active)
    }
}

impl ShellViewModel {
    /// 文件页头写的名字：按条件看时照条件写，否则是智能文件夹的名字。
    pub(crate) fn smart_view_title(&self) -> String {
        if self.sidebar.filter_view().is_some() {
            pills::title(self)
        } else {
            self.sidebar.smart_title()
        }
    }

    /// 新建、编辑、删除的结果。
    /// 换上整棵树、关掉对话框以后：新建的打开它，编辑的重查正在看的结果，
    /// 删除的清掉被删的结果。失败和过期的结果留在对话框里；删除的确认框没有错误行，失败写进状态区。
    pub(crate) fn apply_smart_saved(
        &mut self,
        repo_id: &str,
        result: Result<SmartFolderOutcome, String>,
    ) {
        let (folders, change) = match result {
            Ok(outcome) => (Ok(outcome.folders), Some(outcome.change)),
            Err(error) => (Err(error), None),
        };
        if !self.sidebar.note_smart_saved(repo_id, folders) {
            let draft = &self.sidebar.smart_draft;
            if !draft.open && !draft.error.is_empty() {
                let failure = format!("智能文件夹操作失败：{}", draft.error);
                self.status.fail(FailureSource::SmartFolder, failure);
            }
            return;
        }
        match change {
            Some(SmartFolderChange::Created(Some(id))) => self.apply_smart_folder(id),
            Some(SmartFolderChange::Created(None)) => {
                eprintln!("Nana 新建智能文件夹的结果没有带回新文件夹，不打开")
            }
            Some(SmartFolderChange::Updated(id)) => self.requery_edited_smart(repo_id, &id),
            Some(SmartFolderChange::Deleted(id)) => self.leave_deleted_smart(&id),
            None => {}
        }
    }

    /// 那句话里改的条件存好了：重查受影响的结果。没存上时写进状态区。
    pub(crate) fn apply_smart_query_saved(
        &mut self,
        repo_id: &str,
        smart_folder_id: &str,
        result: Result<Vec<SidebarSmartFolder>, String>,
    ) {
        match self
            .sidebar
            .note_smart_query_saved(repo_id, smart_folder_id, result)
        {
            Ok(Some(id)) => self.requery_edited_smart(repo_id, &id),
            Ok(None) => {}
            Err(error) => {
                let failure = format!("智能文件夹的条件没存上：{error}");
                self.status.fail(FailureSource::SmartFolder, failure);
            }
        }
    }

    /// 编辑以后：智能文件夹面板开着、正在看的就是它或者它的子孙（继承的条件跟着变）时重查。
    fn requery_edited_smart(&mut self, repo_id: &str, edited: &str) {
        if self.workspace.panel != WorkspacePanel::SmartFolder {
            return;
        }
        let Some(active) = self.sidebar.active_smart_folder_id.clone() else {
            return;
        };
        let affected = active == edited
            || smart_ancestor_ids(&self.sidebar.smart_folders, &active)
                .iter()
                .any(|id| id == edited);
        if affected {
            self.sidebar.query_active(repo_id);
        }
    }

    /// 删除以后：正在看的（删的是它或它的祖先）已经不在树里了，清掉它和它的结果；智能文件夹面板开着时回到
    /// 文件面板，列表照旧是上一次读的目录，不另读目录。
    fn leave_deleted_smart(&mut self, deleted: &str) {
        if self.sidebar.filter_view().is_some() {
            return;
        }
        let Some(active) = self.sidebar.active_smart_folder_id.clone() else {
            return;
        };
        if find_folder(&self.sidebar.smart_folders, &active).is_some() {
            return;
        }
        eprintln!("Nana 正在看的智能文件夹随 {deleted} 一起删掉了，清掉它的结果：{active}");
        self.sidebar.active_smart_folder_id = None;
        self.sidebar.smart_result = None;
        self.sidebar.smart_loading = false;
        self.sidebar.smart_error.clear();
        self.files.set_virtual_rows(Vec::new());
        if self.workspace.panel == WorkspacePanel::SmartFolder {
            self.workspace.panel = WorkspacePanel::Files;
        }
    }

    /// 查询结果：不是最近一次查的（`seq`）、仓库或正在看的文件夹已经换了的不写；写下摘要，把行交给文件列表。
    /// 还停在智能文件夹面板时清掉选择，写入以后的重查除外。失败不把文件列换成错误，原因留在侧栏状态区。
    pub(crate) fn apply_smart_query(
        &mut self,
        repo_id: &str,
        smart_folder_id: &str,
        seq: u64,
        result: Result<SmartFolderResult, String>,
    ) {
        if seq != self.sidebar.query_seq() {
            eprintln!("Nana 又查过一次了，先发出的那次不用：{smart_folder_id}");
            return;
        }
        let expected = self.sidebar.bound_repo_id() == Some(repo_id)
            && self.sidebar.active_smart_folder_id.as_deref() == Some(smart_folder_id);
        let quiet = expected && self.sidebar.requerying();
        if quiet && !self.sidebar.settle_quiet(result.as_ref().err()) {
            return;
        }
        let succeeded = result.is_ok();
        let summary = match &result {
            Ok(result) => Ok(SmartResultSummary::of(smart_folder_id, result)),
            Err(error) => Err(error.clone()),
        };
        if self
            .sidebar
            .note_smart_query(repo_id, smart_folder_id, summary)
        {
            self.files
                .set_found(result.map(|result| result.found).unwrap_or_default());
            if succeeded && !quiet && self.workspace.panel == WorkspacePanel::SmartFolder {
                self.files.drop_smart_selection();
            }
            // 平常的查询在途时改过素材，这份结果可能是改之前的。
            if self.sidebar.take_again() {
                self.sidebar.requery_quietly();
            }
        }
    }
}

/// 在整棵智能文件夹树里按标识找。
pub(super) fn find_folder<'a>(
    folders: &'a [SidebarSmartFolder],
    id: &str,
) -> Option<&'a SidebarSmartFolder> {
    folders.iter().find_map(|folder| {
        if folder.id == id {
            Some(folder)
        } else {
            find_folder(&folder.children, id)
        }
    })
}

#[cfg(test)]
mod tests;
