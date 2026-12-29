//! 资源库状态的标签管理入口。

use super::*;

impl RepositoryState {
    /// 标签一览。
    pub fn list_tags(&self, repo_id: &str) -> Result<TagList, String> {
        tags::list_tags(self, repo_id)
    }

    /// 一个标签用在哪些地方。
    pub fn describe_tag(&self, repo_id: &str, name: &str) -> Result<TagDescription, String> {
        tags::describe_tag(self, repo_id, name)
    }

    /// 改名、合并或删除会改掉什么，不写任何东西。
    pub fn preview_tag_change(
        &self,
        request: TagChangePreviewRequest,
    ) -> Result<TagChangePreview, String> {
        tags::preview_tag_change(self, request)
    }
}
