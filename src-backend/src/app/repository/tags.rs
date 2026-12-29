//! 标签管理的应用服务：一页看全、一个标签用在哪、改名合并删除之前先看清楚。

use crate::services::repository::{
    TagChangePreview, TagChangePreviewRequest, TagDescription, TagList,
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
}
