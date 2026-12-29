//! 标签管理的应用服务：一页看全、一个标签用在哪、改名合并删除之前先看清楚，颜色和分组。
//! 改名、合并、删除本身是长任务 `momobako.tag.change`，走 `TaskService`。

use crate::services::repository::{
    ResolvedTag, TagChangePreview, TagChangePreviewRequest, TagDescription, TagEditResponse,
    TagGroupSaveRequest, TagList, TagSaveRequest,
};
use crate::services::runtime::RepositoryRuntime;

#[derive(Clone)]
pub struct RepositoryTags {
    runtime: RepositoryRuntime,
}

impl RepositoryTags {
    pub fn new(runtime: RepositoryRuntime) -> Self {
        Self { runtime }
    }

    pub fn list_tags(&self, repo_id: String) -> Result<TagList, String> {
        self.runtime.read(move |state| state.list_tags(&repo_id))
    }

    pub fn describe_tag(&self, repo_id: String, name: String) -> Result<TagDescription, String> {
        self.runtime
            .read(move |state| state.describe_tag(&repo_id, &name))
    }

    pub fn preview_tag_change(
        &self,
        request: TagChangePreviewRequest,
    ) -> Result<TagChangePreview, String> {
        self.runtime
            .read(move |state| state.preview_tag_change(request))
    }

    pub fn resolve_tag(&self, repo_id: String, name: String) -> Result<ResolvedTag, String> {
        self.runtime
            .read(move |state| state.resolve_tag(&repo_id, &name))
    }

    pub fn keep_tag(&self, repo_id: String, name: String) -> Result<TagEditResponse, String> {
        self.runtime
            .write(move |state| state.keep_tag(&repo_id, &name))
    }

    pub fn save_tag(&self, request: TagSaveRequest) -> Result<TagEditResponse, String> {
        self.runtime.write(move |state| state.save_tag(request))
    }

    pub fn save_tag_group(&self, request: TagGroupSaveRequest) -> Result<TagEditResponse, String> {
        self.runtime
            .write(move |state| state.save_tag_group(request))
    }

    pub fn delete_tag_group(
        &self,
        repo_id: String,
        group_id: String,
    ) -> Result<TagEditResponse, String> {
        self.runtime
            .write(move |state| state.delete_tag_group(&repo_id, &group_id))
    }
}
