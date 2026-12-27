//! 资源库归哪个来源插件管。任务网关靠它判断插件能不能拿这个资源库提交任务。

use super::*;
use crate::services::plugin_permissions::{LibraryOwner, LibraryOwners};
use crate::services::repository::opening::{owner_of, Opening};

impl LibraryOwners for RepositoryState {
    fn of_library(&self, repo_id: &str) -> Result<LibraryOwner, String> {
        let record = self.load_repository_record(repo_id)?;
        Ok(owner_of(record.backend_record.plugin_id))
    }

    fn of_creating(
        &self,
        request: &RepositoryMutationRequest,
    ) -> Result<Vec<LibraryOwner>, String> {
        Opening::creating(self, request)?.owners(self)
    }

    fn of_importing(
        &self,
        request: &RepositoryMutationRequest,
    ) -> Result<Vec<LibraryOwner>, String> {
        Opening::importing(self, request)?.owners(self)
    }

    fn of_folder(&self, request: &RepositoryFolderRequest) -> Result<Vec<LibraryOwner>, String> {
        Opening::attaching(self, request)?.owners(self)
    }
}
