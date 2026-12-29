//! 合集、手动次序和文件夹说明的应用服务。

use std::collections::BTreeMap;
use std::time::Instant;

use crate::services::repository::{
    AssetCollection, AssetCollectionsRequest, Collection, CollectionMembersRequest,
    CollectionMembersResponse, CollectionSaveRequest, FolderInfo, FolderInfoRequest,
};
use crate::services::runtime::RepositoryRuntime;

#[derive(Clone)]
pub struct RepositoryCollections {
    runtime: RepositoryRuntime,
    /// 写的时候等到什么时候为止，空的一直等。
    until: Option<Instant>,
}

impl RepositoryCollections {
    pub fn new(runtime: RepositoryRuntime) -> Self {
        Self {
            runtime,
            until: None,
        }
    }

    /// 接下来的写最多排队等到 `until`，还轮不到就报错、什么也不写。给不能一直等的界面线程用。
    pub fn waiting_until(self, until: Instant) -> Self {
        Self {
            until: Some(until),
            ..self
        }
    }

    pub fn list_collections(&self, repo_id: String) -> Result<Vec<Collection>, String> {
        self.runtime
            .read(move |state| state.list_collections(&repo_id))
    }

    pub fn save_collection(&self, request: CollectionSaveRequest) -> Result<Collection, String> {
        self.runtime
            .write_until(self.until, move |state| state.save_collection(request))
    }

    pub fn delete_collection(&self, repo_id: String, collection_id: String) -> Result<(), String> {
        self.runtime.write_until(self.until, move |state| {
            state.delete_collection(&repo_id, &collection_id)
        })
    }

    pub fn set_collection_members(
        &self,
        request: CollectionMembersRequest,
    ) -> Result<CollectionMembersResponse, String> {
        self.runtime.write_until(self.until, move |state| {
            state.set_collection_members(request)
        })
    }

    pub fn asset_collections(
        &self,
        request: AssetCollectionsRequest,
    ) -> Result<Vec<AssetCollection>, String> {
        self.runtime
            .read(move |state| state.asset_collections(request))
    }

    /// 有说明、图标、颜色或者按手动排的文件夹，路径 → 内容，资源库最外层的路径是空的。
    pub fn list_folder_info(
        &self,
        repo_id: String,
    ) -> Result<BTreeMap<String, FolderInfo>, String> {
        self.runtime
            .read(move |state| state.list_folder_info(&repo_id))
    }

    pub fn set_folder_info(&self, request: FolderInfoRequest) -> Result<FolderInfo, String> {
        self.runtime
            .write_until(self.until, move |state| state.set_folder_info(request))
    }
}
