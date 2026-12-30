//! 合集、手动次序和文件夹说明。

use super::*;
use crate::services::repository::collections;

impl RepositoryState {
    pub fn list_collections(&self, repo_id: &str) -> Result<Vec<Collection>, String> {
        collections::list_collections(self, repo_id)
    }

    pub fn save_collection(&self, request: CollectionSaveRequest) -> Result<Collection, String> {
        collections::save_collection(self, request)
    }

    pub fn delete_collection(&self, repo_id: &str, collection_id: &str) -> Result<(), String> {
        collections::delete_collection(self, repo_id, collection_id)
    }

    pub fn set_collection_members(
        &self,
        request: CollectionMembersRequest,
    ) -> Result<CollectionMembersResponse, String> {
        collections::set_collection_members(self, request)
    }

    pub fn asset_collections(
        &self,
        request: AssetCollectionsRequest,
    ) -> Result<Vec<AssetCollection>, String> {
        collections::asset_collections(self, request)
    }

    /// 在当前线程里一口气改完，不和别人抢写锁。
    #[cfg(test)]
    pub(crate) fn change_order(&self, change: OrderChange) -> Result<(), String> {
        collections::OrderTask {
            state: self,
            cancellation: &NeverCancelled,
            report: &|_| {},
            held: &|work| work(&operation::Alone),
        }
        .run(change)
    }

    #[cfg(test)]
    pub(crate) fn arrange(&self, request: ArrangeRequest) -> Result<(), String> {
        self.change_order(OrderChange::Arrange(request))
    }

    #[cfg(test)]
    pub(crate) fn set_manual_order(&self, request: ManualOrderRequest) -> Result<(), String> {
        self.change_order(OrderChange::SetManual(request))
    }

    pub fn list_folder_info(&self, repo_id: &str) -> Result<BTreeMap<String, FolderInfo>, String> {
        folder_info::list_folder_info(self, repo_id)
    }

    pub fn set_folder_info(&self, request: FolderInfoRequest) -> Result<FolderInfo, String> {
        folder_info::set_folder_info(self, request)
    }
}
