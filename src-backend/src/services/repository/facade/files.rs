//! 仓库状态的文件条目操作、硬链接复制记录与操作记录入口。

use super::*;

impl RepositoryState {
    pub fn create_directory(
        &self,
        request: FileCreateRequest,
    ) -> Result<FileBrowserSnapshot, String> {
        browser::create_directory(self, request)
    }

    pub fn create_file(&self, request: FileCreateRequest) -> Result<FileBrowserSnapshot, String> {
        browser::create_file(self, request)
    }

    pub fn import_entries(&self, request: FileImportRequest) -> Result<FileImportResponse, String> {
        browser::import_entries_cancellable(self, request, &NeverCancelled)
    }

    pub(crate) fn import_entries_cancellable(
        &self,
        request: FileImportRequest,
        cancellation: &dyn CancellationCheck,
    ) -> Result<FileImportResponse, String> {
        browser::import_entries_cancellable(self, request, cancellation)
    }

    pub fn add_external_assets(
        &self,
        request_id: String,
        request: ExternalAddAssetRequest,
    ) -> ExternalAddAssetResponse {
        external_assets::add_external_assets(self, request_id, request)
    }

    pub(crate) fn move_entries_cancellable(
        &self,
        request: FileMoveRequest,
        cancellation: &dyn CancellationCheck,
    ) -> Result<FileBrowserSnapshot, String> {
        browser::move_entries_cancellable(self, request, cancellation)
    }

    pub(in super::super) fn finish_file_copy_operation(
        &self,
        repo_id: &str,
        parent_path: String,
        include_tree: bool,
        outcomes: Vec<HardlinkCopyOutcome>,
    ) -> Result<FileBrowserSnapshot, String> {
        let skip_candidate_paths = hardlink_outcome_target_paths(&outcomes);
        self.sync_repository_with_candidate_skips(repo_id, &skip_candidate_paths)?;
        self.record_hardlink_copy_outcomes(repo_id, outcomes)?;

        self.load_file_browser(FileBrowserRequest {
            repo_id: repo_id.to_string(),
            directory_path: Some(parent_path),
            include_tree: Some(include_tree),
            special_location: None,
            offset: None,
            limit: None,
            sort: None,
        })
    }

    pub(in super::super) fn record_hardlink_copy_outcomes(
        &self,
        repo_id: &str,
        outcomes: Vec<HardlinkCopyOutcome>,
    ) -> Result<(), String> {
        if outcomes.is_empty() {
            return Ok(());
        }
        let repo = self.load_repository_record(repo_id)?;
        let mut connection = self.open_repository_connection(
            &repo.summary.repo_id,
            &repo.summary.path,
            &repo.backend_record,
        )?;
        let tx = connection.transaction().map_err(db_error)?;
        for outcome in outcomes {
            let Some(target_asset) =
                load_hardlink_asset_for_path(&tx, repo_id, &outcome.target_path)
                    .map_err(db_error)?
            else {
                continue;
            };
            upsert_hardlink_member(
                &tx,
                repo_id,
                &target_asset.asset_id,
                &outcome.target_path,
                &target_asset.content_hash,
                target_asset.size_bytes,
                &outcome.link_state,
            )
            .map_err(db_error)?;

            if outcome.link_state == "linked" {
                let Some(source_path) = outcome.source_path.as_deref() else {
                    continue;
                };
                let Some(source_asset) =
                    load_hardlink_asset_for_path(&tx, repo_id, source_path).map_err(db_error)?
                else {
                    continue;
                };
                if source_asset.content_hash == target_asset.content_hash
                    && source_asset.size_bytes == target_asset.size_bytes
                {
                    upsert_hardlink_member(
                        &tx,
                        repo_id,
                        &source_asset.asset_id,
                        source_path,
                        &target_asset.content_hash,
                        target_asset.size_bytes,
                        "linked",
                    )
                    .map_err(db_error)?;
                }
            }
        }
        tx.commit().map_err(db_error)
    }

    pub fn rename_entry(&self, request: FileRenameRequest) -> Result<FileBrowserSnapshot, String> {
        browser::rename_entry(self, request)
    }

    /// 批量重命名文件：逐个改、逐个报告，改不了的留着原名。
    pub fn rename_entries(
        &self,
        request: FileBatchRenameRequest,
    ) -> Result<FileBatchRenameResponse, String> {
        browser::rename_entries(self, request)
    }

    pub fn delete_entry(&self, request: FileDeleteRequest) -> Result<FileBrowserSnapshot, String> {
        browser::delete_entries(
            self,
            &request.repo_id,
            &[request.path],
            request.mode.as_deref(),
            &NeverCancelled,
        )
    }

    /// 删除一批，算一件事。
    pub(crate) fn delete_entries(
        &self,
        repo_id: &str,
        paths: &[String],
        mode: Option<&str>,
        cancellation: &dyn CancellationCheck,
    ) -> Result<FileBrowserSnapshot, String> {
        browser::delete_entries(self, repo_id, paths, mode, cancellation)
    }

    pub fn mutate_trash(
        &self,
        request: TrashMutationRequest,
    ) -> Result<FileBrowserSnapshot, String> {
        browser::mutate_trash(self, request)
    }

    pub fn restore_revision(
        &self,
        request: RevisionRestoreRequest,
    ) -> Result<RevisionActionResponse, String> {
        revision::restore_revision(self, request)
    }

    pub fn update_metadata_batch(
        &self,
        request: MetadataBatchRequest,
    ) -> Result<MetadataBatchResponse, String> {
        revision::update_metadata_batch(self, request)
    }

    pub(crate) fn read_metadata_candidates(
        &self,
        request: &MetadataCandidatesRequest,
    ) -> Result<ParsedCandidates, String> {
        candidates::read_candidates(self, request)
    }

    pub(crate) fn store_metadata_candidates(
        &self,
        request: MetadataCandidatesRequest,
        parsed: ParsedCandidates,
    ) -> Result<MetadataBatchResponse, String> {
        candidates::store_candidates(self, &request.repo_id, request.asset_ids, parsed)
    }

    /// 存一个素材联网查到的候选，返回写下的修订。
    pub(crate) fn store_lookup_candidates(
        &self,
        repo_id: &str,
        asset_id: &str,
        candidates: Vec<serde_json::Value>,
    ) -> Result<Option<String>, String> {
        lookup::store_lookup(self, repo_id, asset_id, candidates)
    }

    /// 存一段剪贴板图片或截屏，交回收它用的名字。
    pub fn stage_bytes(&self, extension: &str, bytes: &[u8]) -> Result<String, String> {
        gather::stage_bytes(&self.root, extension, bytes)
    }

    /// 清掉存了很久没收的剪贴板图片和截屏。
    pub(crate) fn clear_old_bytes(&self) {
        gather::clear_old_bytes(&self.root);
    }

    /// 接着收完上次断掉的。拿着写锁调用。
    pub(crate) fn recover_gathering(&self, repo_id: &str) -> Result<(), String> {
        gather::recover_unfinished(self, repo_id)
    }

    /// 收进这个文件夹就加的标签。
    pub fn folder_tags(&self, repo_id: &str, path: &str) -> Result<Vec<String>, String> {
        gather::folder_tags(self, repo_id, path)
    }

    pub fn set_folder_tags(&self, request: FolderTagsRequest) -> Result<Vec<String>, String> {
        gather::set_folder_tags(self, request)
    }

    /// 盯着库外文件夹的规则。
    pub fn list_watch_rules(&self, repo_id: &str) -> Result<Vec<WatchRule>, String> {
        gather::list_watch_rules(self, repo_id)
    }

    /// 新建或改一条，交回它的编号。
    pub fn save_watch_rule(&self, request: WatchRuleRequest) -> Result<String, String> {
        gather::save_watch_rule(self, request)
    }

    pub fn delete_watch_rule(&self, rule_id: &str) -> Result<(), String> {
        gather::delete_watch_rule(self, rule_id)
    }

    /// 撤销或重做一件事；不说是哪一件时按这个窗口自己做的先后。
    pub(crate) fn apply_operation(
        &self,
        request: OperationRequest,
        cancellation: &dyn CancellationCheck,
        emit: &mut dyn FnMut(OperationProgress) -> Result<(), String>,
    ) -> Result<OperationOutcome, String> {
        operation::apply_operation(self, request, cancellation, emit)
    }

    /// 这个窗口接下来会撤销或重做哪一件；没有时为空。
    pub fn peek_operation(
        &self,
        repo_id: &str,
        action: OperationAction,
    ) -> Result<Option<OperationSummary>, String> {
        operation::peek_operation(self, repo_id, action)
    }

    /// 「最近做过的事」，新的在前。
    pub fn list_operations(&self, repo_id: &str) -> Result<Vec<OperationSummary>, String> {
        operation::list_operations(self, repo_id)
    }

    /// 打开资源库时把上次断掉的事收拾好；整理计划除外，那个要问用户。
    pub fn recover_operations(&self, repo_id: &str) -> Result<(), String> {
        operation::recover_operations(self, repo_id)
    }

    /// 按模板算出每个文件的新位置，不移动。
    pub fn preview_organize(
        &self,
        request: OrganizePreviewRequest,
    ) -> Result<OrganizePreviewResponse, String> {
        organize::preview_organize(self, request)
    }

    /// 按用户确认的预览移动文件。
    pub(crate) fn run_organize(
        &self,
        request: OrganizeRunRequest,
        cancellation: &dyn CancellationCheck,
        emit: &mut dyn FnMut(OperationProgress) -> Result<(), String>,
    ) -> Result<OrganizeResult, String> {
        organize::run_organize(self, request, cancellation, emit)
    }

    /// 继续或退回一份存着的整理计划。
    pub(crate) fn run_organize_plan(
        &self,
        request: OrganizePlanRequest,
        cancellation: &dyn CancellationCheck,
        emit: &mut dyn FnMut(OperationProgress) -> Result<(), String>,
    ) -> Result<OrganizeResult, String> {
        organize::run_organize_plan(self, request, cancellation, emit)
    }

    /// 列出整理计划，新的在前。
    pub fn list_organize_plans(&self, repo_id: &str) -> Result<Vec<OrganizePlanSummary>, String> {
        organize::list_organize_plans(self, repo_id)
    }
}
