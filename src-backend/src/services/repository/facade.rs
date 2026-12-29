//! RepositoryState service facade methods grouped away from the module map.

use super::*;
use crate::services::mutsuki_host::PluginUiCancellation;
use crate::services::plugin_error::PluginCallError;

mod collections;
mod files;
mod ownership;
mod registry;
mod tag_names;
mod thumbnails;
mod works;

pub(super) use registry::read_records;

pub(crate) use thumbnails::CoverFrom;

impl RepositoryState {
    pub fn create_repository(
        &self,
        request: RepositoryMutationRequest,
    ) -> Result<RepositoryMutationResponse, String> {
        management::create_repository(self, request, None)
    }

    pub fn import_repository(
        &self,
        request: RepositoryMutationRequest,
    ) -> Result<RepositoryMutationResponse, String> {
        management::import_repository(self, request, None)
    }

    pub fn attach_repository_folder(
        &self,
        request: RepositoryFolderRequest,
    ) -> Result<RepositoryMutationResponse, String> {
        management::attach_repository_folder(self, request, None)
    }

    /// 替插件新建：会用到的来源先给 `permit` 看，不让就什么也不写。下面两个一样。
    pub(crate) fn create_repository_permitted(
        &self,
        request: RepositoryMutationRequest,
        permit: Option<Permit<'_>>,
    ) -> Result<RepositoryMutationResponse, String> {
        management::create_repository(self, request, permit)
    }

    pub(crate) fn import_repository_permitted(
        &self,
        request: RepositoryMutationRequest,
        permit: Option<Permit<'_>>,
    ) -> Result<RepositoryMutationResponse, String> {
        management::import_repository(self, request, permit)
    }

    pub(crate) fn attach_repository_folder_permitted(
        &self,
        request: RepositoryFolderRequest,
        permit: Option<Permit<'_>>,
    ) -> Result<RepositoryMutationResponse, String> {
        management::attach_repository_folder(self, request, permit)
    }

    pub fn delete_repository(&self, request: RepositoryDeleteRequest) -> Result<(), String> {
        deletion::delete_repository(self, request)
    }

    pub fn relocate_repository(
        &self,
        request: RepositoryRelocateRequest,
    ) -> Result<RepositoryMutationResponse, String> {
        management::relocate_repository(self, request)
    }

    pub fn update_repository_backend_config(
        &self,
        request: RepositoryBackendConfigUpdateRequest,
    ) -> Result<RepositoryMutationResponse, String> {
        management::update_repository_backend_config(self, request)
    }

    pub fn configure_netease_repository_cache(
        &self,
        request: NeteaseRepositoryCacheConfigureRequest,
    ) -> Result<NeteaseRepositoryCacheConfigureResponse, String> {
        management::configure_netease_repository_cache(self, request)
    }

    pub fn load_snapshot(&self, repo_id: &str) -> Result<RepositorySnapshot, String> {
        query::load_snapshot(self, repo_id)
    }

    pub fn load_asset_detail(&self, repo_id: &str, asset_id: &str) -> Result<AssetDetail, String> {
        query::load_asset_detail(self, repo_id, asset_id)
    }

    /// 这个素材所在的组和全部成员，不成组时没有。
    pub fn list_group_members(
        &self,
        repo_id: &str,
        asset_id: &str,
    ) -> Result<Option<AssetGroupMembers>, String> {
        query::list_group_members(self, repo_id, asset_id)
    }

    /// 统计范围里各字段的取值和数量。
    pub fn load_facets(&self, request: FacetRequest) -> Result<FacetResponse, String> {
        grouping::load_facets(self, request)
    }

    /// 一个字段有哪些取值、数值怎么分布。
    pub fn load_field_profile(&self, request: FieldProfileRequest) -> Result<FieldProfile, String> {
        grouping::load_field_profile(self, request)
    }

    /// 按字段分组。
    pub fn load_groups(&self, request: GroupRequest) -> Result<GroupResponse, String> {
        grouping::load_groups(self, request)
    }

    /// 选中的几组一共有多少文件、多大。
    pub fn summarize_groups(&self, request: GroupsSummaryRequest) -> Result<GroupsSummary, String> {
        grouping::summarize(self, request)
    }

    /// 列出范围或某一组里的文件。
    pub fn browse_scope(
        &self,
        request: ScopeEntriesRequest,
    ) -> Result<FileBrowserSnapshot, String> {
        grouping::browse_scope(self, request)
    }

    /// 没看完的文件，最近打开的在前，最多给默认的个数。
    pub fn list_continue_entries(&self, repo_id: &str) -> Result<Vec<ContinueEntry>, String> {
        self.list_continue_entries_limited(ContinueListRequest {
            repo_id: repo_id.to_string(),
            limit: None,
        })
    }

    /// 没看完的文件，最近打开的在前，最多给 `limit` 个。
    pub fn list_continue_entries_limited(
        &self,
        request: ContinueListRequest,
    ) -> Result<Vec<ContinueEntry>, String> {
        grouping::list_continue_entries(self, request)
    }

    pub fn record_progress(&self, request: ProgressRecordRequest) -> Result<AssetProgress, String> {
        progress::record_progress(self, request)
    }

    pub fn mark_progress(&self, request: ProgressMarkRequest) -> Result<(), String> {
        progress::mark_progress(self, request)
    }

    pub fn list_playlists(&self, repo_id: &str) -> Result<Vec<PlaylistSummary>, String> {
        playlist::list_playlists(self, repo_id)
    }

    pub fn list_playlist_memberships(
        &self,
        repo_id: &str,
    ) -> Result<PlaylistMembershipIndex, String> {
        playlist::list_playlist_memberships(self, repo_id)
    }

    pub fn create_playlist(
        &self,
        request: PlaylistMutationRequest,
    ) -> Result<PlaylistMutationResponse, String> {
        playlist::create_playlist(self, request)
    }

    pub fn delete_playlist(
        &self,
        repo_id: &str,
        playlist_id: &str,
    ) -> Result<PlaylistMutationResponse, String> {
        playlist::delete_playlist(self, repo_id, playlist_id)
    }

    pub fn get_playlist_detail(
        &self,
        repo_id: &str,
        playlist_id: &str,
    ) -> Result<PlaylistDetail, String> {
        playlist::get_playlist_detail(self, repo_id, playlist_id)
    }

    pub fn add_playlist_items_by_paths(
        &self,
        request: PlaylistItemsByPathsAddRequest,
    ) -> Result<PlaylistDetail, String> {
        playlist::add_playlist_items_by_paths(self, request)
    }

    pub fn reorder_playlist_items(
        &self,
        request: PlaylistItemsOrderRequest,
    ) -> Result<PlaylistDetail, String> {
        playlist::reorder_playlist_items(self, request)
    }

    pub fn remove_playlist_item(
        &self,
        request: PlaylistItemRemoveRequest,
    ) -> Result<PlaylistDetail, String> {
        playlist::remove_playlist_item(self, request)
    }

    pub fn set_playlist_membership(
        &self,
        request: PlaylistMembershipRequest,
    ) -> Result<PlaylistMembershipSnapshot, String> {
        playlist::set_playlist_membership(self, request)
    }

    pub fn load_file_browser(
        &self,
        request: FileBrowserRequest,
    ) -> Result<FileBrowserSnapshot, String> {
        browser::load_file_browser(self, request)
    }

    pub fn load_repository_tree(&self, repo_id: &str) -> Result<RepositoryTreeSnapshot, String> {
        browser::load_repository_tree(self, repo_id)
    }

    pub fn read_file(&self, request: FileReadRequest) -> Result<Vec<u8>, String> {
        query::read_file(self, request)
    }

    /// 压缩包里文件的预览来源，访问记在最外面的包上。
    pub(crate) fn prepare_archive_preview(
        &self,
        request: FileReadRequest,
        file: &Path,
    ) -> Result<FilePreviewSourceResponse, String> {
        query::prepare_archive_preview(self, request, file)
    }

    pub fn resolve_file_path(
        &self,
        request: FileReadRequest,
    ) -> Result<std::path::PathBuf, String> {
        query::resolve_file_path(self, request)
    }

    /// 这几个路径上各是哪个素材，没有同步进来的不在里面。
    pub fn asset_ids_at(
        &self,
        repo_id: &str,
        paths: &[String],
    ) -> Result<BTreeMap<String, String>, String> {
        query::asset_ids_at(self, repo_id, paths)
    }

    pub fn record_entry_access(
        &self,
        request: EntryAccessRecordRequest,
    ) -> Result<EntryAccessRecordResponse, String> {
        query::record_entry_access(self, request)
    }

    pub fn clear_recent_access_history(
        &self,
        request: RecentAccessHistoryClearRequest,
    ) -> Result<RecentAccessHistoryClearResponse, String> {
        query::clear_recent_access_history(self, request)
    }

    pub fn prepare_preview_file_source(
        &self,
        request: FileReadRequest,
    ) -> Result<FilePreviewSourceResponse, String> {
        query::prepare_preview_file_source(self, request)
    }

    pub fn prepare_entry_playback_source_with_progress(
        &self,
        request: EntryPlaybackRequest,
        emit: &mut dyn FnMut(EntryPlaybackProgressEvent) -> Result<(), String>,
    ) -> Result<EntryPlaybackSourceResponse, String> {
        query::prepare_entry_playback_source_with_progress(self, request, emit)
    }

    pub fn call_plugin(&self, request: PluginCallRequest) -> Result<PluginCallResult, String> {
        plugin::call_plugin(self, request)
    }

    /// 发一次插件界面调用，阻塞到有结果、超时或取消为止。
    pub fn call_plugin_ui(
        &self,
        request: PluginUiCallRequest,
        cancellation: &PluginUiCancellation,
    ) -> Result<PluginUiCallResponse, PluginCallError> {
        plugin::call_plugin_ui(self, request, cancellation)
    }

    /// 执行用户确认过的插件界面动作。
    pub fn apply_plugin_ui_actions(
        &self,
        repo_id: &str,
        plugin_id: &str,
        actions: Vec<PluginUiAction>,
    ) -> Result<PluginUiActionsResult, String> {
        plugin::apply_ui_actions(self, repo_id, plugin_id, actions)
    }

    pub fn get_plugin_data_directory(
        &self,
        plugin_id: String,
    ) -> Result<PluginDataDirectoryResponse, String> {
        plugin::get_plugin_data_directory(self, plugin_id)
    }

    pub fn get_plugin_config(&self, plugin_id: String) -> Result<PluginConfigSnapshot, String> {
        plugin::get_plugin_config(self, plugin_id)
    }

    pub fn set_plugin_config_value(
        &self,
        request: PluginConfigSetRequest,
    ) -> Result<PluginConfigSnapshot, String> {
        plugin::set_plugin_config_value(self, request)
    }

    pub fn delete_plugin_config_value(
        &self,
        request: PluginConfigDeleteRequest,
    ) -> Result<PluginConfigSnapshot, String> {
        plugin::delete_plugin_config_value(self, request)
    }

    pub fn update_plugin_config(
        &self,
        request: PluginConfigUpdateRequest,
    ) -> Result<PluginConfigSnapshot, String> {
        plugin::update_plugin_config(self, request)
    }

    pub(super) fn load_plugin_config_values(
        &self,
        plugin_id: &str,
    ) -> Result<(PluginManifest, PathBuf, BTreeMap<String, serde_json::Value>), String> {
        let registry = plugin_catalog(&self.root);
        let normalized_plugin_id = registry.normalize_plugin_id(plugin_id);
        let registration = registry
            .registration(&normalized_plugin_id)
            .ok_or_else(|| format!("plugin not found: {plugin_id}"))?;
        let manifest = registration.manifest.clone();
        let data_dir = ensure_plugin_data_dir(&self.root, &manifest.plugin_id)?;
        let values = load_plugin_config_values(&data_dir)?;
        Ok((manifest, data_dir, values))
    }

    pub fn list_smart_folders(&self, repo_id: &str) -> Result<Vec<SmartFolderTreeNode>, String> {
        smart_folder::list_smart_folders(self, repo_id)
    }

    pub fn create_smart_folder(
        &self,
        request: SmartFolderMutationRequest,
    ) -> Result<SmartFolderMutationResponse, String> {
        smart_folder::create_smart_folder(self, request)
    }

    pub fn update_smart_folder(
        &self,
        request: SmartFolderUpdateRequest,
    ) -> Result<SmartFolderMutationResponse, String> {
        smart_folder::update_smart_folder(self, request)
    }

    pub fn delete_smart_folder(
        &self,
        repo_id: &str,
        smart_folder_id: &str,
    ) -> Result<SmartFolderMutationResponse, String> {
        smart_folder::delete_smart_folder(self, repo_id, smart_folder_id)
    }

    /// 智能文件夹的结果清单：编号、次序和排版要的几项，内容另用 [`Self::load_entries`] 取。
    /// 重列时把上一次的 `seed` 传回来，随机排的次序不变。
    pub fn list_smart_folder(
        &self,
        repo_id: &str,
        smart_folder_id: &str,
        seed: Option<u64>,
    ) -> Result<SmartFolderListSnapshot, String> {
        smart_folder::list_smart_folder(self, repo_id, smart_folder_id, seed)
    }

    /// 没有保存的条件的结果清单。
    pub fn list_entries(
        &self,
        repo_id: &str,
        query: EntryQuery,
        seed: Option<u64>,
    ) -> Result<FilteredListSnapshot, String> {
        smart_folder::list_entries(self, repo_id, query, seed)
    }

    /// 按编号取条目内容。
    pub fn load_entries(&self, request: EntryPageRequest) -> Result<EntryPage, String> {
        entry_list::load_entries(self, request)
    }

    pub fn list_repository_actions(&self, repo_id: &str) -> Result<Vec<RepositoryAction>, String> {
        action::list_repository_actions(self, repo_id)
    }

    pub fn get_repository_action(
        &self,
        repo_id: &str,
        action_id: &str,
    ) -> Result<RepositoryAction, String> {
        action::get_repository_action(self, repo_id, action_id)
    }

    pub fn set_repository_action_enabled(
        &self,
        request: RepositoryActionEnabledRequest,
    ) -> Result<RepositoryActionMutationResponse, String> {
        action::set_repository_action_enabled(self, request)
    }

    pub fn run_repository_action(
        &self,
        request: RepositoryActionRunRequest,
    ) -> Result<RepositoryActionRunResponse, String> {
        action::run_repository_action(self, request)
    }

    pub fn search_assets(&self, request: SearchRequest) -> Result<SearchResponse, String> {
        query::search_assets(self, request)
    }

    pub fn list_hardlink_candidates(
        &self,
        repo_id: &str,
    ) -> Result<HardlinkCandidateResponse, String> {
        self.ensure_initialized()?;
        let repo = self.load_repository_record(repo_id)?;
        let connection = self.open_repository_connection(&repo)?;
        let candidates = load_hardlink_candidates(&connection, &repo.library).map_err(db_error)?;
        Ok(HardlinkCandidateResponse {
            repo_id: repo_id.to_string(),
            candidates,
        })
    }

    pub fn confirm_hardlink_candidate(
        &self,
        request: HardlinkConfirmRequest,
    ) -> Result<HardlinkConfirmResponse, String> {
        self.ensure_initialized()?;
        let repo = self.load_repository_record(&request.repo_id)?;
        if !repository_supports_local_write_access(&repo) {
            return Err(
                "hardlink confirmation is only supported for repositories with local write access"
                    .to_string(),
            );
        }
        let repo_root = PathBuf::from(&repo.summary.path);
        let mut connection = self.open_repository_connection(&repo)?;
        let tx = connection.transaction().map_err(db_error)?;
        let candidate =
            load_hardlink_candidate_from_transaction(&tx, &repo.library, &request.candidate_id)
                .map_err(db_error)?
                .ok_or_else(|| format!("hardlink candidate not found: {}", request.candidate_id))?;

        let existing_abs = resolve_repository_relative_path(&repo_root, &candidate.existing_path)?;
        let new_abs = resolve_repository_relative_path(&repo_root, &candidate.new_path)?;
        let existing_file_current = current_file_matches_content(
            &existing_abs,
            &candidate.content_hash,
            candidate.size_bytes,
        )?;
        let new_file_current =
            current_file_matches_content(&new_abs, &candidate.content_hash, candidate.size_bytes)?;
        if !existing_file_current || !new_file_current {
            delete_hardlink_candidate(&tx, &repo.library, &request.candidate_id)
                .map_err(db_error)?;
            tx.commit().map_err(db_error)?;
            return Err("hardlink candidate is no longer valid".to_string());
        }

        replace_file_with_hardlink(&repo_root, &existing_abs, &new_abs)?;
        upsert_hardlink_member(
            &tx,
            &repo.library,
            &candidate.existing_asset_id,
            &candidate.existing_path,
            &candidate.content_hash,
            candidate.size_bytes,
            "linked",
        )
        .map_err(db_error)?;
        upsert_hardlink_member(
            &tx,
            &repo.library,
            &candidate.new_asset_id,
            &candidate.new_path,
            &candidate.content_hash,
            candidate.size_bytes,
            "linked",
        )
        .map_err(db_error)?;
        delete_hardlink_candidate(&tx, &repo.library, &request.candidate_id).map_err(db_error)?;
        tx.commit().map_err(db_error)?;

        Ok(HardlinkConfirmResponse {
            repo_id: request.repo_id,
            candidate,
            state: "linked".to_string(),
        })
    }

    pub fn update_asset_metadata(
        &self,
        request: MetadataUpdateRequest,
    ) -> Result<MetadataUpdateResponse, String> {
        query::update_asset_metadata(self, request)
    }

    pub fn sync_repository(&self, request: SyncRequest) -> Result<SyncResult, String> {
        management::sync_repository(self, request)
    }

    /// 单独的一次同步：扫描不占写锁，写的每一段用 `locked` 占一次；已经在同步的并到一起。
    pub(crate) fn sync_repository_in_steps(
        &self,
        request: SyncRequest,
        locked: Locked<'_>,
        cancellation: &dyn CancellationCheck,
    ) -> Result<SyncResult, String> {
        management::sync_repository_in_steps(self, request, locked, cancellation)
    }

    /// 监听报来的变化。碰着等着搬的文件夹的不写，交给整库同步：现在写了，那边就认不出是搬家了。
    pub(crate) fn sync_repository_changed_paths(
        &self,
        repo_id: &str,
        changed_paths: &std::collections::BTreeSet<String>,
    ) -> Result<SyncResult, String> {
        let changed_paths = &self.sync_gate.leave_held(repo_id, changed_paths);
        management::sync_repository_changed_paths(self, repo_id, changed_paths, &HashMap::new())
    }

    /// 有搬家留着没写的，到时候该再整库同步一次的资源库。
    pub(crate) fn held_moves_due(&self) -> Vec<String> {
        self.sync_gate.follow_ups_due()
    }

    /// 为留着没写的搬家再整库同步一次，没有留着的返回 `None`。要在处理监听报来的变化以前做。
    pub(crate) fn sync_held_moves(
        &self,
        repo_id: &str,
        pass: &SyncPass<'_>,
        locked: Locked<'_>,
    ) -> Option<Result<SyncResult, String>> {
        management::sync_held_moves(self, repo_id, pass, locked)
    }

    /// 刚收进来的这些，重复不重复已经问过了，见 [`gather`]。
    pub(super) fn sync_gathered_paths(
        &self,
        repo_id: &str,
        changed_paths: &std::collections::BTreeSet<String>,
        settled: &HashMap<String, KnownContent>,
    ) -> Result<SyncResult, String> {
        management::sync_repository_changed_paths(self, repo_id, changed_paths, settled)
    }
}
