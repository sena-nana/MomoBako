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

    /// 用户打的名字是不是并过的旧名字。
    pub fn resolve_tag(&self, repo_id: &str, name: &str) -> Result<ResolvedTag, String> {
        tags::resolve_tag(self, repo_id, name)
    }

    /// 旧名字不再指向新名字，又当单独的标签用。
    pub fn keep_tag(&self, repo_id: &str, name: &str) -> Result<TagEditResponse, String> {
        tags::keep_tag(self, repo_id, name)
    }

    /// 改一个标签的颜色或分组。
    pub fn save_tag(&self, request: TagSaveRequest) -> Result<TagEditResponse, String> {
        tags::save_tag(self, request)
    }

    /// 新建或改一个标签组。
    pub fn save_tag_group(&self, request: TagGroupSaveRequest) -> Result<TagEditResponse, String> {
        tags::save_tag_group(self, request)
    }

    /// 去掉一个标签组，里面的标签还在。
    pub fn delete_tag_group(
        &self,
        repo_id: &str,
        group_id: &str,
    ) -> Result<TagEditResponse, String> {
        tags::delete_tag_group(self, repo_id, group_id)
    }
}
