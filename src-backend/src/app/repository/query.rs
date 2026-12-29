//! Read-heavy repository orchestration for snapshots, search, metadata, and file preview.

use super::works::{parent_of, InsideFolder};
use crate::services::image_codec::FrameReader;
use crate::services::mutsuki_host::{
    self, BookPages, FontFile, ModelFile, PluginImage, ReaderKind, TextBlock, TextBook,
};
use crate::services::repository::{
    is_archive_path, AssetDetail, AssetGroupMembers, AssetProgress, CacheSnapshot, ContinueEntry,
    ContinueListRequest, FacetRequest, FacetResponse, FieldProfile, FieldProfileRequest,
    FileBrowserSnapshot, FilePreviewSourceResponse, FileReadRequest, GroupRequest, GroupResponse,
    GroupsSummary, GroupsSummaryRequest, LinkChangePreview, LinkChangePreviewRequest,
    MetadataBatchRequest, MetadataBatchResponse, MetadataCandidatesRequest, MetadataUpdateRequest,
    MetadataUpdateResponse, ProgressMarkRequest, ProgressRecordRequest, RepositorySnapshot,
    RepositorySummary, ScopeEntriesRequest, SearchRequest, SearchResponse,
};
use crate::services::runtime::RepositoryRuntime;

#[derive(Clone)]
pub struct RepositoryQueryService {
    pub(super) runtime: RepositoryRuntime,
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

    /// 这个素材所在的组和全部成员，不成组时没有。
    pub fn list_group_members(
        &self,
        repo_id: String,
        asset_id: String,
    ) -> Result<Option<AssetGroupMembers>, String> {
        self.runtime
            .read(move |state| state.list_group_members(&repo_id, &asset_id))
    }

    pub fn search_assets(&self, request: SearchRequest) -> Result<SearchResponse, String> {
        self.runtime.read(move |state| state.search_assets(request))
    }

    /// 统计范围里各字段的取值和数量。
    pub fn load_facets(&self, request: FacetRequest) -> Result<FacetResponse, String> {
        self.runtime.read(move |state| state.load_facets(request))
    }

    /// 一个字段有哪些取值、数值怎么分布。
    pub fn load_field_profile(&self, request: FieldProfileRequest) -> Result<FieldProfile, String> {
        self.runtime
            .read(move |state| state.load_field_profile(request))
    }

    /// 按字段分组。
    pub fn load_groups(&self, request: GroupRequest) -> Result<GroupResponse, String> {
        self.runtime.read(move |state| state.load_groups(request))
    }

    /// 选中的几组一共有多少文件、多大。
    pub fn summarize_groups(&self, request: GroupsSummaryRequest) -> Result<GroupsSummary, String> {
        self.runtime
            .read(move |state| state.summarize_groups(request))
    }

    /// 列出范围或某一组里的文件。
    pub fn browse_scope(
        &self,
        request: ScopeEntriesRequest,
    ) -> Result<FileBrowserSnapshot, String> {
        self.runtime.read(move |state| state.browse_scope(request))
    }

    /// 没看完的文件，最近打开的在前，最多给默认的个数。
    pub fn list_continue_entries(&self, repo_id: String) -> Result<Vec<ContinueEntry>, String> {
        self.runtime
            .read(move |state| state.list_continue_entries(&repo_id))
    }

    /// 没看完的文件，最近打开的在前，最多给 `limit` 个。
    pub fn list_continue_entries_limited(
        &self,
        request: ContinueListRequest,
    ) -> Result<Vec<ContinueEntry>, String> {
        self.runtime
            .read(move |state| state.list_continue_entries_limited(request))
    }

    /// 记下播放或阅读到哪里了。
    pub fn record_progress(&self, request: ProgressRecordRequest) -> Result<AssetProgress, String> {
        self.runtime
            .write(move |state| state.record_progress(request))
    }

    /// 标为已完成，或者从头开始。
    pub fn mark_progress(&self, request: ProgressMarkRequest) -> Result<(), String> {
        self.runtime
            .write(move |state| state.mark_progress(request))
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

    /// 看看改来源会改成什么样，不写任何东西。
    pub fn preview_link_change(
        &self,
        request: LinkChangePreviewRequest,
    ) -> Result<LinkChangePreview, String> {
        self.runtime
            .read(move |state| state.preview_link_change(request))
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

    pub fn read_file(&self, request: FileReadRequest) -> Result<Vec<u8>, String> {
        if is_archive_path(&request.path) {
            let file = self.resolve_file_path(request)?;
            return std::fs::read(file).map_err(|error| format!("文件读不出来：{error}"));
        }
        self.runtime.read(move |state| state.read_file(request))
    }

    /// 让解码插件解一张本地图片，最长边不超过 `max_edge`；没有插件认这个扩展名时为空。
    ///
    /// 只在查路径时占用资源库，解码期间别的操作照常。
    pub fn decode_image(
        &self,
        request: FileReadRequest,
        max_edge: u32,
    ) -> Option<Result<PluginImage, String>> {
        let extension = std::path::Path::new(&request.path)
            .extension()?
            .to_str()?
            .to_string();
        if !mutsuki_host::plugin_decodes(&extension) {
            return None;
        }
        Some(
            self.resolve_file_path(request).and_then(|path| {
                mutsuki_host::decode_image_with_plugin(&path, &extension, max_edge)
            }),
        )
    }

    /// 逐帧打开一张动图，画面最长边不超过 `max_edge`。不是动图时为空，照静态图显示。
    pub fn open_animation(
        &self,
        request: FileReadRequest,
        max_edge: u32,
    ) -> Result<Option<Box<dyn FrameReader>>, String> {
        let extension = extension_of(&request.path);
        let path = self.resolve_file_path(request)?;
        mutsuki_host::open_animation(&path, &extension, max_edge)
    }

    /// 一本书有哪几页，按阅读次序。`retry` 时忘掉上次的失败，重新打开。
    pub fn list_book_pages(
        &self,
        request: FileReadRequest,
        retry: bool,
    ) -> Result<BookPages, String> {
        let extension = extension_of(&request.path);
        let path = self.resolve_file_path(request)?;
        if retry {
            mutsuki_host::retry_book(&path);
        }
        mutsuki_host::list_book_pages(&path, &extension)
    }

    /// 取出书里的几页，每一页各有成败。`max_edge` 是要多大的画面，现画的页和交给解码插件的格式照它来。
    /// `retry` 忘掉以前没成的，重新取。
    pub fn read_book_pages(
        &self,
        request: FileReadRequest,
        indexes: &[usize],
        max_edge: u32,
        retry: bool,
    ) -> Vec<(usize, Result<PluginImage, String>)> {
        let extension = extension_of(&request.path);
        match self.resolve_file_path(request) {
            Ok(path) => mutsuki_host::read_book_pages(&path, &extension, indexes, max_edge, retry),
            Err(error) => indexes
                .iter()
                .map(|index| (*index, Err(error.clone())))
                .collect(),
        }
    }

    /// 打开一本文字书：目录、有哪几节、封面和字体叫什么。`retry` 忘掉以前的失败。
    pub fn open_text_book(
        &self,
        request: FileReadRequest,
        retry: bool,
    ) -> Result<TextBook, String> {
        let extension = extension_of(&request.path);
        let path = self.resolve_file_path(request)?;
        if retry {
            mutsuki_host::retry_book(&path);
        }
        mutsuki_host::open_text_book(&path, &extension)
    }

    /// 文字书第 `section` 节的全部段落。
    pub fn read_text_section(
        &self,
        request: FileReadRequest,
        section: usize,
    ) -> Result<Vec<TextBlock>, String> {
        let extension = extension_of(&request.path);
        let path = self.resolve_file_path(request)?;
        mutsuki_host::read_text_section(&path, &extension, section)
    }

    /// 文字书里的一张图。
    pub fn read_text_picture(
        &self,
        request: FileReadRequest,
        name: &str,
        max_edge: u32,
    ) -> Result<PluginImage, String> {
        let extension = extension_of(&request.path);
        let path = self.resolve_file_path(request)?;
        mutsuki_host::read_text_picture(&path, &extension, name, max_edge)
    }

    /// 文字书自带的字体。
    pub fn read_text_font(&self, request: FileReadRequest, name: &str) -> Result<Vec<u8>, String> {
        let extension = extension_of(&request.path);
        let path = self.resolve_file_path(request)?;
        mutsuki_host::read_text_font(&path, &extension, name)
    }

    /// 打开一个字体文件：每一款是什么、收了哪些字，和能直接排字的字节。`retry` 忘掉以前的失败。
    pub fn open_font(&self, request: FileReadRequest, retry: bool) -> Result<FontFile, String> {
        let extension = extension_of(&request.path);
        let path = self.resolve_file_path(request)?;
        if retry {
            mutsuki_host::retry_open(ReaderKind::Font, &path);
        }
        mutsuki_host::open_font(&path, &extension)
    }

    /// 打开一个 3D 模型。贴图的路径换成资源库里的，填上是哪个素材；不在资源库里的当成没有路径。
    pub fn open_model(&self, request: FileReadRequest, retry: bool) -> Result<ModelFile, String> {
        let extension = extension_of(&request.path);
        let folder = parent_of(&request.path).to_string();
        let repo_id = request.repo_id.clone();
        let path = self.resolve_file_path(request)?;
        if retry {
            mutsuki_host::retry_open(ReaderKind::Model, &path);
        }
        let mut model = mutsuki_host::open_model(&path, &extension)?;
        let textures = &mut model.info.textures;
        let root = path.parent().unwrap_or(&path);
        let inside = InsideFolder::new(root, &folder);
        for texture in textures.iter_mut() {
            texture.path = texture
                .path
                .take()
                .and_then(|found| inside.library_path(&found));
        }
        let paths = textures.iter().filter_map(|one| one.path.clone()).collect();
        let known = self.known_assets(repo_id, paths)?;
        for texture in textures {
            let path = texture.path.as_ref();
            texture.asset_id = path.and_then(|path| known.get(path).cloned());
        }
        Ok(model)
    }

    pub fn prepare_preview_file_source(
        &self,
        request: FileReadRequest,
    ) -> Result<FilePreviewSourceResponse, String> {
        if is_archive_path(&request.path) {
            return self.prepare_archive_preview(request);
        }
        self.runtime
            .write(move |state| state.prepare_preview_file_source(request))
    }

    /// 资源库的缓存占用：缩略图和 `.momo/cache` 下的各子缓存。
    pub fn get_cache_snapshot(&self, repo_id: String) -> Result<CacheSnapshot, String> {
        self.runtime
            .read(move |state| state.get_cache_snapshot(&repo_id))
    }
}

pub(super) fn extension_of(path: &str) -> String {
    std::path::Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_string()
}
