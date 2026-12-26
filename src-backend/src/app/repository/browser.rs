//! File-browser orchestration for repository entries and trash operations.

use crate::services::repository::{
    is_archive_path, FileBatchRenameRequest, FileBatchRenameResponse, FileBrowserRequest,
    FileBrowserSnapshot, FileCreateRequest, FileRenameRequest, OperationAction, OperationSummary,
    OrganizePlanSummary, OrganizePreviewRequest, OrganizePreviewResponse, RepositoryTreeSnapshot,
    ThumbnailRequest, ThumbnailResponse, TrashMutationRequest,
};
use crate::services::runtime::RepositoryRuntime;

#[derive(Clone)]
pub struct FileBrowserService {
    pub(super) runtime: RepositoryRuntime,
}

impl FileBrowserService {
    pub fn new(runtime: RepositoryRuntime) -> Self {
        Self { runtime }
    }

    pub fn get_file_browser(
        &self,
        request: FileBrowserRequest,
    ) -> Result<FileBrowserSnapshot, String> {
        self.runtime
            .read(move |state| state.load_file_browser(request))
    }

    pub fn get_repository_tree(&self, repo_id: String) -> Result<RepositoryTreeSnapshot, String> {
        self.runtime
            .read(move |state| state.load_repository_tree(&repo_id))
    }

    pub fn create_directory(
        &self,
        request: FileCreateRequest,
    ) -> Result<FileBrowserSnapshot, String> {
        self.runtime
            .write(move |state| state.create_directory(request))
    }

    pub fn create_file(&self, request: FileCreateRequest) -> Result<FileBrowserSnapshot, String> {
        self.runtime.write(move |state| state.create_file(request))
    }

    pub fn rename_entry(&self, request: FileRenameRequest) -> Result<FileBrowserSnapshot, String> {
        self.runtime.write(move |state| state.rename_entry(request))
    }

    /// 批量重命名文件，逐个报告结果。
    pub fn rename_entries(
        &self,
        request: FileBatchRenameRequest,
    ) -> Result<FileBatchRenameResponse, String> {
        self.runtime
            .write(move |state| state.rename_entries(request))
    }

    /// 按模板算出每个文件的新位置，不移动。执行走任务协议 `OrganizeRun`。
    pub fn preview_organize(
        &self,
        request: OrganizePreviewRequest,
    ) -> Result<OrganizePreviewResponse, String> {
        self.runtime
            .read(move |state| state.preview_organize(request))
    }

    /// 列出整理计划，新的在前；没做完的要问用户继续还是退回。
    /// 界面打开资源库时问这一次，顺带收拾上次断掉的事。
    pub fn list_organize_plans(&self, repo_id: String) -> Result<Vec<OrganizePlanSummary>, String> {
        let opened = repo_id.clone();
        self.runtime
            .write(move |state| state.recover_operations(&opened))?;
        self.runtime
            .read(move |state| state.list_organize_plans(&repo_id))
    }

    /// 这个窗口接下来会撤销或重做哪一件，不动手；没有时为空。
    pub fn peek_operation(
        &self,
        repo_id: String,
        action: OperationAction,
    ) -> Result<Option<OperationSummary>, String> {
        self.runtime
            .read(move |state| state.peek_operation(&repo_id, action))
    }

    /// 「最近做过的事」，新的在前。撤销和重做走任务协议 `OperationApply`。
    pub fn list_operations(&self, repo_id: String) -> Result<Vec<OperationSummary>, String> {
        self.runtime
            .read(move |state| state.list_operations(&repo_id))
    }

    pub fn mutate_trash(
        &self,
        request: TrashMutationRequest,
    ) -> Result<FileBrowserSnapshot, String> {
        self.runtime.write(move |state| state.mutate_trash(request))
    }

    /// 生成、保存、清除或恢复条目缩略图。解码插件的等待放在取写锁以前。
    pub fn ensure_thumbnail(&self, request: ThumbnailRequest) -> Result<ThumbnailResponse, String> {
        if is_archive_path(&request.path) {
            return self.archive_thumbnail(request);
        }
        let prepared = self
            .runtime
            .read(|state| Ok(state.prepare_thumbnail(&request)))?;
        self.runtime
            .write(move |state| state.store_thumbnail(request, prepared))
    }
}
