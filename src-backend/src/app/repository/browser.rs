//! File-browser orchestration for repository entries and trash operations.

use crate::services::repository::{
    draw_until_current, is_archive_path, read_dropped_page, read_dropped_text, CoverFrom,
    DroppedPage, FileBatchRenameRequest, FileBatchRenameResponse, FileBrowserRequest,
    FileBrowserSnapshot, FileCreateRequest, FileRenameRequest, FolderTagsRequest, NeverCancelled,
    OperationAction, OperationSummary, OrganizePlanSummary, OrganizePreviewRequest,
    OrganizePreviewResponse, RepositoryTreeSnapshot, ThumbnailRequest, ThumbnailResponse,
    TrashMutationRequest, WatchRule, WatchRuleRequest,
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
        self.runtime.write_in_turns(|state, turn| {
            state.recover_operations(&opened, turn)?;
            state.recover_gathering(&opened)
        })?;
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

    /// 存一段剪贴板图片或截屏，之后用 `GatherSource::Staged` 收。
    pub fn stage_bytes(&self, extension: &str, bytes: &[u8]) -> Result<String, String> {
        self.runtime
            .read(|state| state.stage_bytes(extension, bytes))
    }

    /// 从网页拖来、粘贴来的 HTML 片段里认出图片和链接的地址。
    pub fn read_dropped_page(html: &str) -> DroppedPage {
        read_dropped_page(html)
    }

    /// 从拖来、粘贴来的文字里认出地址。
    pub fn read_dropped_text(text: &str) -> DroppedPage {
        read_dropped_text(text)
    }

    /// 收进这个文件夹就加的标签。
    pub fn folder_tags(&self, repo_id: &str, path: &str) -> Result<Vec<String>, String> {
        self.runtime.read(|state| state.folder_tags(repo_id, path))
    }

    pub fn set_folder_tags(&self, request: FolderTagsRequest) -> Result<Vec<String>, String> {
        self.runtime
            .write(move |state| state.set_folder_tags(request))
    }

    /// 盯着库外文件夹的规则。
    pub fn list_watch_rules(&self, repo_id: &str) -> Result<Vec<WatchRule>, String> {
        self.runtime.read(|state| state.list_watch_rules(repo_id))
    }

    pub fn save_watch_rule(&self, request: WatchRuleRequest) -> Result<String, String> {
        self.runtime
            .write(move |state| state.save_watch_rule(request))
    }

    pub fn delete_watch_rule(&self, rule_id: &str) -> Result<(), String> {
        self.runtime.write(|state| state.delete_watch_rule(rule_id))
    }

    pub fn mutate_trash(
        &self,
        request: TrashMutationRequest,
    ) -> Result<FileBrowserSnapshot, String> {
        self.runtime.write(move |state| state.mutate_trash(request))
    }

    /// 生成、保存、清除或恢复条目缩略图。解码插件的等待放在取写锁以前。
    ///
    /// `sourceUrl` 当成元数据、来源或候选里带来的；用户自己粘贴的走 [`Self::save_pasted_cover`]。
    pub fn ensure_thumbnail(&self, request: ThumbnailRequest) -> Result<ThumbnailResponse, String> {
        self.thumbnail(request, CoverFrom::Found)
    }

    /// 把用户自己粘贴的 `sourceUrl` 存成自定义缩略图，局域网里的也取。
    pub fn save_pasted_cover(
        &self,
        request: ThumbnailRequest,
    ) -> Result<ThumbnailResponse, String> {
        self.thumbnail(request, CoverFrom::Pasted)
    }

    fn thumbnail(
        &self,
        request: ThumbnailRequest,
        cover_from: CoverFrom,
    ) -> Result<ThumbnailResponse, String> {
        if is_archive_path(&request.path) {
            return self.archive_thumbnail(request);
        }
        draw_until_current(
            || {
                self.runtime.read(|state| {
                    Ok(state.prepare_thumbnail(&request, cover_from, &NeverCancelled))
                })
            },
            |prepared| {
                self.runtime
                    .write(|state| state.store_thumbnail(&request, prepared))
            },
        )
    }
}
