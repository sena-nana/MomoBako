//! 智能文件夹的新建、改名和条件的保存。
//!
//! 对话框只问名字和放在谁下面，条件在打开以后的那句话里改（`shell/conditions/`）。从搜索存过来时条件已经带上。
//! 改条件不经过对话框：当场换上并保存，保存中又改了就记下最新的一份，回来以后接着存。

use crate::backend::services::repository::{
    Condition, EntryQuery, SearchSort, SmartFolderMutationRequest, SmartFolderUpdateRequest,
};

use super::super::conditions::items_of;
use super::smart_flow::find_folder;
use super::{SidebarEffect, SidebarSmartFolder, SidebarState};

/// 对话框里的字段。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SmartFolderField {
    Name,
    Parent,
}

/// 对话框的草稿。请求在提交那一刻拼好，保存中再改输入框不影响已经发出的。
#[derive(Clone, Debug)]
pub struct SmartFolderDraft {
    pub open: bool,
    pub busy: bool,
    pub error: String,
    /// 空着时放在最上层。
    pub parent_id: String,
    pub name: String,
    pub query: EntryQuery,
    pub inherits: bool,
    pub mode_edit: bool,
    pub target_id: String,
}

impl Default for SmartFolderDraft {
    fn default() -> Self {
        Self {
            open: false,
            busy: false,
            error: String::new(),
            parent_id: String::new(),
            name: String::new(),
            query: EntryQuery::default(),
            inherits: true,
            mode_edit: false,
            target_id: String::new(),
        }
    }
}

impl SmartFolderDraft {
    /// 编辑已有的智能文件夹，条件原样带着。
    pub fn from_folder(folder: &SidebarSmartFolder) -> Self {
        Self {
            open: true,
            mode_edit: true,
            target_id: folder.id.clone(),
            parent_id: folder.parent_id.clone().unwrap_or_default(),
            name: folder.name.clone(),
            query: folder.query.clone(),
            inherits: folder.inherits,
            ..Self::default()
        }
    }

    /// 主按钮文案：新建是「创建」，编辑是「保存」。
    pub fn action_label(&self) -> &'static str {
        if self.mode_edit { "保存" } else { "创建" }
    }

    /// 读一个字段的当前文本，视图用它填输入框。
    pub fn value(&self, field: SmartFolderField) -> &str {
        match field {
            SmartFolderField::Name => &self.name,
            SmartFolderField::Parent => &self.parent_id,
        }
    }

    fn parent(&self) -> Option<String> {
        let parent = self.parent_id.trim();
        (!parent.is_empty()).then(|| parent.to_string())
    }
}

/// 条件的保存：同时只有一份在路上，其余按先后等着，同一个智能文件夹只等最新的一份。
///
/// 等着的认资源库和编号，换了资源库也照样存完。
#[derive(Clone, Debug, Default)]
pub(super) struct ConditionSaving {
    sent: Option<SmartFolderUpdateRequest>,
    waiting: Vec<SmartFolderUpdateRequest>,
}

fn same_folder(left: &SmartFolderUpdateRequest, right: &SmartFolderUpdateRequest) -> bool {
    left.repo_id == right.repo_id && left.smart_folder_id == right.smart_folder_id
}

impl ConditionSaving {
    fn push(&mut self, request: SmartFolderUpdateRequest) {
        self.waiting.retain(|other| !same_folder(other, &request));
        self.waiting.push(request);
    }

    /// 没有在路上的就取出下一份去存。
    fn send(&mut self) -> Option<SmartFolderUpdateRequest> {
        if self.sent.is_some() || self.waiting.is_empty() {
            return None;
        }
        self.sent = Some(self.waiting.remove(0));
        self.sent.clone()
    }

    /// 把还没存好的改动放回刚读来的树上，界面不退回旧的样子。
    pub(super) fn restore(&self, repo_id: &str, folders: &mut [SidebarSmartFolder]) {
        for request in self.sent.iter().chain(&self.waiting) {
            if request.repo_id != repo_id {
                continue;
            }
            if let Some(folder) = find_folder_mut(folders, &request.smart_folder_id) {
                folder.query.clone_from(&request.query);
                folder.inherits = request.inherits;
            }
        }
    }
}

impl SidebarState {
    /// 打开空白新建对话框。`parent_id` 是从某个智能文件夹行上新建子级时的父级。
    pub fn open_smart_dialog(&mut self, parent_id: Option<String>) {
        self.open_smart_draft(SmartFolderDraft {
            open: true,
            parent_id: parent_id.unwrap_or_default(),
            ..SmartFolderDraft::default()
        });
    }

    /// 打开带着条件的新建对话框（搜索的「存成智能文件夹」）。
    pub(in crate::shell) fn open_smart_draft(&mut self, draft: SmartFolderDraft) {
        if self.smart_draft.busy {
            eprintln!("Nana 智能文件夹正在保存，不打开新的对话框");
            return;
        }
        self.smart_draft = draft;
    }

    pub fn close_smart_dialog(&mut self) {
        if self.smart_draft.busy {
            return;
        }
        self.smart_draft = SmartFolderDraft::default();
    }

    /// 改对话框里的一个字段。
    pub fn set_smart_field(&mut self, field: SmartFolderField, value: String) {
        match field {
            SmartFolderField::Name => self.smart_draft.name = value,
            SmartFolderField::Parent => self.smart_draft.parent_id = value,
        }
    }

    /// 名称和仓库都有效时才发出创建或保存请求。保存中再提交（名称框回车、再点主按钮）不另发一次。
    pub fn submit_smart_folder(&mut self, repo_id: Option<&str>) {
        if self.smart_draft.busy {
            eprintln!("Nana 智能文件夹保存进行中，不重复提交");
            return;
        }
        let Some(repo_id) = repo_id.map(str::trim).filter(|id| !id.is_empty()) else {
            self.smart_draft.error = "先选择一个资源库。".into();
            eprintln!("Nana 新建智能文件夹时没有活动仓库");
            return;
        };
        let draft = &mut self.smart_draft;
        let name = draft.name.trim().to_string();
        if name.is_empty() {
            draft.error = "名称不能为空".into();
            return;
        }
        draft.error.clear();
        draft.busy = true;
        let (repo_id, parent_id) = (repo_id.to_string(), draft.parent());
        let (mut query, mut inherits) = (draft.query.clone(), draft.inherits);
        if !draft.mode_edit {
            self.effects.push(SidebarEffect::CreateSmartFolder(
                SmartFolderMutationRequest {
                    repo_id,
                    smart_folder_id: None,
                    parent_id,
                    name,
                    query,
                    inherits,
                },
            ));
            return;
        }
        let smart_folder_id = draft.target_id.clone();
        // 对话框开着时那句话里的条件可能改过，照最新的存。
        if let Some(folder) = find_folder(&self.smart_folders, &smart_folder_id) {
            query.clone_from(&folder.query);
            inherits = folder.inherits;
        }
        self.effects
            .push(SidebarEffect::UpdateSmartFolder(SmartFolderUpdateRequest {
                repo_id,
                smart_folder_id,
                parent_id,
                name,
                query,
                inherits,
            }));
    }

    /// 新建、保存和删除都返回整棵树。成功换上树、关闭对话框，返回真；失败和换了仓库以后才回来的结果把错误留在
    /// 对话框里，返回假。打开新建的、重查和退出被删的在壳层上做（`shell/sidebar/smart_flow.rs`）。
    pub fn note_smart_saved(
        &mut self,
        repo_id: &str,
        result: Result<Vec<SidebarSmartFolder>, String>,
    ) -> bool {
        self.smart_draft.busy = false;
        let done = self.apply_smart_saved_tree(repo_id, result);
        self.save_next_smart();
        done
    }

    fn apply_smart_saved_tree(
        &mut self,
        repo_id: &str,
        result: Result<Vec<SidebarSmartFolder>, String>,
    ) -> bool {
        if self.bound_repo_id.as_deref() != Some(repo_id) {
            eprintln!("Nana 忽略过期的智能文件夹创建结果：{repo_id}");
            self.smart_draft.error = "智能文件夹结果已过期".into();
            return false;
        }
        match result {
            Ok(folders) => {
                self.apply_smart_folders(repo_id, Ok(folders));
                self.smart_draft = SmartFolderDraft::default();
                self.smart_delete_id.clear();
                self.smart_delete_label.clear();
                true
            }
            Err(error) => {
                eprintln!("Nana 保存智能文件夹失败：{error}");
                self.smart_draft.error = error;
                false
            }
        }
    }

    /// 树里的一个智能文件夹。
    pub(in crate::shell) fn smart_folder(&self, id: &str) -> Option<&SidebarSmartFolder> {
        find_folder(&self.smart_folders, id)
    }

    /// 上面几级带下来的条件，一直到不沿用父级的那一层。
    pub(in crate::shell) fn inherited_conditions(&self, id: &str) -> Vec<Condition> {
        let mut found = Vec::new();
        let mut current = self.smart_folder(id);
        while let Some(folder) = current.filter(|folder| folder.inherits) {
            current = folder
                .parent_id
                .as_deref()
                .and_then(|parent| self.smart_folder(parent));
            if let Some(parent) = current {
                found.extend(items_of(parent.query.condition.clone()));
            }
        }
        found
    }

    pub(in crate::shell) fn set_smart_condition(&mut self, id: &str, condition: Condition) {
        self.change_smart(id, |folder| folder.query.condition = condition);
    }

    pub(in crate::shell) fn set_smart_sort(&mut self, id: &str, sort: SearchSort) {
        self.change_smart(id, |folder| folder.query.sort = vec![sort]);
    }

    /// 沿不沿用父级的条件。改过一次就不再提升级时的事。
    pub(in crate::shell) fn set_smart_inherits(&mut self, id: &str, inherits: bool) {
        self.change_smart(id, |folder| {
            folder.inherits = inherits;
            folder.detached_by_upgrade = false;
        });
    }

    /// 当场改树里的这一个，再存起来。
    fn change_smart(&mut self, id: &str, change: impl FnOnce(&mut SidebarSmartFolder)) {
        let Some(repo_id) = self.bound_repo_id.clone() else {
            eprintln!("Nana 侧栏没有资源库，不改智能文件夹");
            return;
        };
        let Some(folder) = find_folder_mut(&mut self.smart_folders, id) else {
            eprintln!("Nana 要改的智能文件夹已经不在：{id}");
            return;
        };
        change(folder);
        let request = SmartFolderUpdateRequest {
            repo_id,
            smart_folder_id: folder.id.clone(),
            parent_id: folder.parent_id.clone(),
            name: folder.name.clone(),
            query: folder.query.clone(),
            inherits: folder.inherits,
        };
        self.smart_saving.push(request);
        self.save_next_smart();
    }

    /// 接着存等着的。对话框正在存时先不发，等它的结果回来：名字和上一级照树上最新的写，
    /// 已经删掉的不再存。
    fn save_next_smart(&mut self) {
        if self.smart_draft.busy {
            return;
        }
        let (bound, folders) = (self.bound_repo_id.as_deref(), &self.smart_folders);
        self.smart_saving.waiting.retain_mut(|request| {
            if bound != Some(request.repo_id.as_str()) || folders.is_empty() {
                return true;
            }
            let Some(folder) = find_folder(folders, &request.smart_folder_id) else {
                eprintln!(
                    "Nana 智能文件夹已经删掉，不再存它的条件：{}",
                    request.smart_folder_id
                );
                return false;
            };
            request.name.clone_from(&folder.name);
            request.parent_id.clone_from(&folder.parent_id);
            true
        });
        if let Some(request) = self.smart_saving.send() {
            self.effects.push(SidebarEffect::SaveSmartQuery(request));
        }
    }

    /// 条件存好了，接着存等着的。返回要重查的那一个；它又改过时为空，等最后一份。
    ///
    /// 没存上、后面也没有新的一份时重读整棵树，界面回到库里实际的样子。
    pub(super) fn note_smart_query_saved(
        &mut self,
        repo_id: &str,
        smart_folder_id: &str,
        result: Result<Vec<SidebarSmartFolder>, String>,
    ) -> Result<Option<String>, String> {
        let sent = self.smart_saving.sent.take();
        let again = sent.is_some_and(|sent| {
            let mut waiting = self.smart_saving.waiting.iter();
            waiting.any(|next| same_folder(next, &sent))
        });
        let saved = self.apply_smart_query_tree(repo_id, smart_folder_id, again, result);
        self.save_next_smart();
        saved
    }

    fn apply_smart_query_tree(
        &mut self,
        repo_id: &str,
        smart_folder_id: &str,
        again: bool,
        result: Result<Vec<SidebarSmartFolder>, String>,
    ) -> Result<Option<String>, String> {
        if self.bound_repo_id.as_deref() != Some(repo_id) {
            eprintln!("Nana 智能文件夹条件存好时已经换了资源库：{repo_id}");
            return match result {
                Err(error) if !again => Err(format!("上一个资源库里的，{error}")),
                _ => Ok(None),
            };
        }
        match result {
            Ok(folders) => {
                self.apply_smart_folders(repo_id, Ok(folders));
                Ok((!again).then(|| smart_folder_id.to_string()))
            }
            Err(error) if again => {
                eprintln!("Nana 上一份智能文件夹条件没存上，接着存新的：{error}");
                Ok(None)
            }
            Err(error) => {
                eprintln!("Nana 保存智能文件夹的条件失败：{error}");
                self.effects.push(SidebarEffect::LoadSmartFolders {
                    repo_id: repo_id.to_string(),
                });
                Err(error)
            }
        }
    }
}

fn find_folder_mut<'a>(
    folders: &'a mut [SidebarSmartFolder],
    id: &str,
) -> Option<&'a mut SidebarSmartFolder> {
    folders.iter_mut().find_map(|folder| {
        if folder.id == id {
            Some(folder)
        } else {
            find_folder_mut(&mut folder.children, id)
        }
    })
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod view_tests;
