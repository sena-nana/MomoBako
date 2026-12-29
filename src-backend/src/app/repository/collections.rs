//! 合集、手动次序和文件夹说明的应用服务。

use std::collections::BTreeMap;

use crate::services::repository::{
    ArrangeRequest, AssetCollection, AssetCollectionsRequest, Collection, CollectionMembersRequest,
    CollectionMembersResponse, CollectionSaveRequest, FolderInfo, FolderInfoRequest,
    ManualOrderRequest,
};
use crate::services::runtime::RepositoryRuntime;

#[derive(Clone)]
pub struct RepositoryCollections {
    runtime: RepositoryRuntime,
}

impl RepositoryCollections {
    pub fn new(runtime: RepositoryRuntime) -> Self {
        Self { runtime }
    }

    pub fn list_collections(&self, repo_id: String) -> Result<Vec<Collection>, String> {
        self.runtime
            .read(move |state| state.list_collections(&repo_id))
    }

    pub fn save_collection(&self, request: CollectionSaveRequest) -> Result<Collection, String> {
        self.runtime
            .write(move |state| state.save_collection(request))
    }

    pub fn delete_collection(&self, repo_id: String, collection_id: String) -> Result<(), String> {
        self.runtime
            .write(move |state| state.delete_collection(&repo_id, &collection_id))
    }

    pub fn set_collection_members(
        &self,
        request: CollectionMembersRequest,
    ) -> Result<CollectionMembersResponse, String> {
        self.runtime
            .write(move |state| state.set_collection_members(request))
    }

    pub fn asset_collections(
        &self,
        request: AssetCollectionsRequest,
    ) -> Result<Vec<AssetCollection>, String> {
        self.runtime
            .read(move |state| state.asset_collections(request))
    }

    pub fn arrange(&self, request: ArrangeRequest) -> Result<(), String> {
        self.runtime.write(move |state| state.arrange(request))
    }

    pub fn set_manual_order(&self, request: ManualOrderRequest) -> Result<(), String> {
        self.runtime
            .write(move |state| state.set_manual_order(request))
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
            .write(move |state| state.set_folder_info(request))
    }
}
