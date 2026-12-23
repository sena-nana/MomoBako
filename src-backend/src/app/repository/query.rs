//! Read-heavy repository orchestration for snapshots, search, metadata, and file preview.

use crate::services::repository::{
    AssetDetail, CacheSnapshot, FilePreviewSourceResponse, FileReadRequest, MetadataBatchRequest,
    MetadataBatchResponse, MetadataBatchUndoRequest, MetadataCandidatesRequest,
    MetadataUpdateRequest, MetadataUpdateResponse, RepositorySnapshot, RepositorySummary,
    SearchRequest, SearchResponse,
};
use crate::services::runtime::RepositoryRuntime;

#[derive(Clone)]
pub struct RepositoryQueryService {
    runtime: RepositoryRuntime,
}

impl RepositoryQueryService {
    pub fn new(runtime: RepositoryRuntime) -> Self {
        Self { runtime }
    }

    pub fn list_repositories(&self) -> Result<Vec<RepositorySummary>, String> {
        self.runtime.read(|state| state.list_repositories())
    }

    pub fn get_repository_snapshot(&self, repo_id: String) -> Result<RepositorySnapshot, String> {
        self.runtime
            .read(move |state| state.load_snapshot(&repo_id))
    }

    pub fn get_asset_detail(
        &self,
        repo_id: String,
        asset_id: String,
    ) -> Result<AssetDetail, String> {
        self.runtime
            .read(move |state| state.load_asset_detail(&repo_id, &asset_id))
    }

    pub fn search_assets(&self, request: SearchRequest) -> Result<SearchResponse, String> {
        self.runtime.read(move |state| state.search_assets(request))
    }

    pub fn update_asset_metadata(
        &self,
        request: MetadataUpdateRequest,
    ) -> Result<MetadataUpdateResponse, String> {
        self.runtime
            .write(move |state| state.update_asset_metadata(request))
    }

    /// 给一批素材加减标签、设评分。
    pub fn update_metadata_batch(
        &self,
        request: MetadataBatchRequest,
    ) -> Result<MetadataBatchResponse, String> {
        self.runtime
            .write(move |state| state.update_metadata_batch(request))
    }

    /// 请解析器从本地文件里读元数据候选，存进各素材等用户确认。读文件时不占写锁。
    pub fn collect_metadata_candidates(
        &self,
        request: MetadataCandidatesRequest,
    ) -> Result<MetadataBatchResponse, String> {
        let reading = request.clone();
        let parsed = self
            .runtime
            .read(move |state| state.read_metadata_candidates(&reading))?;
        self.runtime
            .write(move |state| state.store_metadata_candidates(request, parsed))
    }

    /// 撤销一次批量编辑。
    pub fn undo_metadata_batch(
        &self,
        request: MetadataBatchUndoRequest,
    ) -> Result<MetadataBatchResponse, String> {
        self.runtime
            .write(move |state| state.undo_metadata_batch(request))
    }

    pub fn read_file(&self, request: FileReadRequest) -> Result<Vec<u8>, String> {
        self.runtime.read(move |state| state.read_file(request))
    }

    /// 本地文件的绝对路径，给边读边解的播放用。检查和 `read_file` 相同，不记访问。
    pub fn resolve_file_path(
        &self,
        request: FileReadRequest,
    ) -> Result<std::path::PathBuf, String> {
        self.runtime
            .read(move |state| state.resolve_file_path(request))
    }

    pub fn prepare_preview_file_source(
        &self,
        request: FileReadRequest,
    ) -> Result<FilePreviewSourceResponse, String> {
        self.runtime
            .write(move |state| state.prepare_preview_file_source(request))
    }

    /// 资源库的缓存占用：缩略图和 `.momo/cache` 下的各子缓存。
    pub fn get_cache_snapshot(&self, repo_id: String) -> Result<CacheSnapshot, String> {
        self.runtime
            .read(move |state| state.get_cache_snapshot(&repo_id))
    }
}
