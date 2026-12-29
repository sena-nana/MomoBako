//! 工作台流程落到壳层上的那一层：资源库列表、同步、摘要和目录的结果写进壳层，换了活动仓库时清掉上一个
//! 仓库的内容，同一个仓库刷新时重读当前目录。状态机本身在 `workspace.rs` 和 `shell/workspace/switch.rs`。

use crate::backend::services::repository::{
    FileBrowserSnapshot, RepositorySnapshot, RepositorySummary, SearchSort,
};

use super::files::FileContext;
use super::status::FailureSource;
use super::workspace::{IndexCounts, RefreshStage, StartupMode, SyncCounts};
use super::{
    MainRegion, ShellPage, ShellViewModel, StartupStatus, WorkspaceEffect, WorkspaceRepository,
};

impl ShellViewModel {
    /// 变更以后刷新工作区（仓库动作执行完、确认硬链接以后）：静默重读
    /// 仓库摘要；当前不在回收站、也不是智能文件夹时非静默地重读当前目录，选择留着，任务弹层出「读取目录」。
    /// 已经换了仓库就不读。
    pub(super) fn reload_after_mutation(&mut self, repo_id: &str) {
        if self.workspace.active_repo_id.as_deref() != Some(repo_id) {
            eprintln!("Nana 变更完成时已经换了仓库，不重读：{repo_id}");
            return;
        }
        let context = FileContext::from_model(self);
        if !context.trash && !context.smart_folder {
            let path = self.files.current_path.clone();
            if !self.files.request_refresh_read(&context, &path) {
                eprintln!("Nana 变更完成后没能重读目录：{path}");
            }
        }
        self.workspace
            .effects
            .push(WorkspaceEffect::LoadSnapshotSilent {
                repo_id: repo_id.to_string(),
            });
    }

    /// 把仓库列表结果写进工作台，再同步壳层上的仓库名称和页面。启动以后读失败时进状态区（缺失页自己显示）。
    pub(super) fn apply_loaded_repositories(
        &mut self,
        generation: Option<u64>,
        result: Result<Vec<RepositorySummary>, String>,
    ) {
        let mapped = match result {
            Ok(items) => Ok(items
                .iter()
                .map(WorkspaceRepository::from_summary)
                .collect()),
            Err(error) => Err(error),
        };
        let failed = mapped
            .as_ref()
            .err()
            .filter(|_| self.workspace.startup.status == StartupStatus::Ready)
            .cloned();
        let applied = self.workspace.apply_repository_list(generation, mapped);
        if let Some(error) = failed
            .filter(|_| applied && self.workspace.main_region() != MainRegion::MissingRepository)
        {
            self.status.fail(
                FailureSource::Repository,
                format!("无法读取资源库列表：{error}"),
            );
        }
        if !applied {
            return;
        }
        self.sync_repository_header();
        match self.workspace.main_region() {
            MainRegion::LoadError => self.page = ShellPage::Error,
            MainRegion::MissingRepository
            | MainRegion::EmptyRepository
            | MainRegion::HasRepository
            | MainRegion::Startup => {}
        }
        // 启动以后列表让当前仓库变成缺失或可用（不在刷新里，例如缺失仓库刷新后仍缺失），侧栏跟着换。
        // 还在同步、读摘要的刷新等摘要到了再绑定，免得目录树读到同步以前的结构。
        if self.workspace.startup.status == StartupStatus::Ready && self.workspace.refresh.is_none()
        {
            self.bind_sidebar_repository();
        }
    }

    /// 首屏启动等完设置包、结束了：空库和缺失仓库读列表时还在启动页上，这时才落到各自的主区，侧栏跟着绑定
    /// （可用的仓库读完摘要时已经绑定过，同一个仓库再绑定不重复读）。
    pub(super) fn settle_launch(&mut self) {
        self.sync_repository_header();
        self.bind_sidebar_repository();
    }

    /// 选一个资源库（切换列表、搜索命中、来源登录、附加成功……），见 `WorkspaceState::select_repository`。
    pub(super) fn select_workspace_repository(&mut self, repo_id: &str) {
        if self.workspace.select_repository(repo_id) {
            self.sync_repository_header();
        }
    }

    /// 同步的结果。同仓库刷新失败写进状态区；启动和换仓库失败停在启动页。
    pub(super) fn note_repository_synced(
        &mut self,
        generation: u64,
        result: Result<SyncCounts, String>,
    ) {
        if let Some(failure) = self.workspace.note_sync_finished(generation, result) {
            self.status.fail(FailureSource::Repository, failure);
        }
        if self.workspace.main_region() == MainRegion::LoadError {
            self.page = ShellPage::Error;
        }
    }

    /// 仓库摘要的结果：写进仓库名称和侧栏（同步以后才绑定侧栏），启动和换仓库接着读首屏目录，
    /// 同一个仓库的刷新接着重读当前目录和侧栏。过期的结果不算。
    pub(super) fn apply_repository_snapshot(
        &mut self,
        generation: u64,
        result: Result<RepositorySnapshot, String>,
    ) {
        if !self.workspace.awaits_snapshot(generation) {
            eprintln!("Nana 忽略过期的资源库摘要：代次 {generation}");
            return;
        }
        let refreshing = self.workspace.refresh_stage() == Some(RefreshStage::Snapshot);
        match result {
            Ok(snapshot) => {
                let repo_id = snapshot.repository.repo_id.clone();
                if self.workspace.active_repo_id.as_deref() != Some(repo_id.as_str()) {
                    eprintln!("Nana 忽略别的仓库的资源库摘要：{repo_id}");
                    return;
                }
                self.repository_name = snapshot.repository.name.clone();
                self.repository_id = Some(repo_id.clone());
                self.apply_snapshot_sidebar(&snapshot);
                if refreshing {
                    // 同一个仓库读完摘要也记成上次打开的资源库。
                    self.workspace.remember_repository(Some(repo_id.clone()));
                    // 同一个仓库：摘要一到就重读素材详情，选中路径先不动。
                    self.reload_asset_after_refresh(&snapshot);
                    self.reload_repository_side_data(&repo_id);
                    self.begin_refresh_directory();
                } else {
                    let counts = self.index_counts(&snapshot);
                    self.workspace.note_index_finished(Ok(counts));
                }
            }
            Err(error) => {
                eprintln!("Nana 读取资源库摘要失败：{error}");
                if refreshing {
                    self.workspace.finish_refresh();
                    self.status.fail(
                        FailureSource::Repository,
                        format!("无法读取资源库摘要：{error}"),
                    );
                } else {
                    self.workspace.note_index_finished(Err(error));
                    self.page = ShellPage::Error;
                }
            }
        }
    }

    /// 启动日志里摘要的计数：素材数、播放集数，默认预览对象是之前选中的素材（还在这份摘要里时），否则是第一个素材。
    fn index_counts(&self, snapshot: &RepositorySnapshot) -> IndexCounts {
        let selected = self
            .inspect
            .current_asset_id()
            .filter(|id| snapshot.assets.iter().any(|asset| asset.asset_id == *id))
            .map(str::to_string);
        IndexCounts {
            asset_count: snapshot.assets.len(),
            playlist_count: snapshot.playlists.len(),
            default_asset_id: selected
                .or_else(|| snapshot.assets.first().map(|asset| asset.asset_id.clone())),
        }
    }

    /// 读 `path` 的请求带的排序：默认顺序和按来源顺序分页的资源库都不带。
    pub(crate) fn browse_sort(&self, path: &str, trash: bool) -> Option<SearchSort> {
        FileContext::from_model(self)
            .sortable
            .then(|| self.files.order_at(path, trash).request())
            .flatten()
    }

    /// 目录快照到了：别的仓库的结果丢掉；文件表面认下以后，启动和换仓库的首屏目录到这里结束。
    /// 搜索命中是这份快照里的文件时，落地后立刻留在预览页，不等素材详情把页再换回来。
    pub(super) fn apply_file_browser(&mut self, browser: FileBrowserSnapshot) {
        // 先取走标记：对不上或过期的快照也清掉，免得下一份目录误开预览。
        let open_preview = self.inspect.search_ui.take_preview_after_browse();
        if self.workspace.active_repo_id.as_deref() != Some(browser.repo_id.as_str()) {
            if open_preview {
                eprintln!(
                    "Nana 搜索预览等的目录来自别的仓库，不打开预览：{}",
                    browser.repo_id
                );
            }
            eprintln!("Nana 忽略别的仓库的目录：{}", browser.repo_id);
            return;
        }
        let context = FileContext::from_model(self);
        if self.files.stale_order(&context, &browser) {
            eprintln!("Nana 忽略换排序以前读的目录：{}", browser.current_path);
            return;
        }
        let virtual_view = context.is_virtual();
        if !self.files.apply_browser(&browser, virtual_view) {
            if open_preview {
                eprintln!(
                    "Nana 搜索预览等的目录快照过期，不打开预览：{}",
                    browser.current_path
                );
            }
            return;
        }
        // 选中的组又读到成员时一起选上，免得整张卡片显示选中、实际只处理一部分。
        self.files.complete_groups(&context);
        self.workspace.note_first_screen_finished(Ok(()));
        if !self.page.covers_workspace() {
            self.page = if open_preview {
                ShellPage::SelectedFile
            } else {
                ShellPage::FileList
            };
        } else if open_preview {
            eprintln!("Nana 还在设置或快捷键页，搜索命中的预览先不开");
        }
        // 快照带着树才换侧栏，没有树时不动。过期快照在上面已经返回。
        if let Some(tree) = browser.tree.as_deref() {
            self.sidebar
                .apply_tree(&browser.repo_id, Ok(super::SidebarTree::from_nodes(tree)));
        }
        // 在压缩包里时，侧栏亮着包所在的文件夹。
        let folder = match super::archive_page::is_inside(&browser.current_path) {
            true => super::sidebar::parent_path(super::archive_page::outer(&browser.current_path)),
            false => browser.current_path.clone(),
        };
        self.sidebar.note_directory(
            &folder,
            browser.special_location.as_deref() == Some("trash"),
        );
        self.land_quick_file();
        // 搜索命中先清掉事实再等这份目录落地。落地以后、详情回来以前，用新列表里的这一条。
        if open_preview {
            if let Some(path) = self.inspect.target_path.clone() {
                super::inspect_view::seed_preview_facts(self, &path);
            }
        }
    }

    /// 快捷访问点的文件：父目录快照已经写进列表以后，才把这一行选成当前项。
    ///
    /// 先等父目录读完，再选中这一行。
    /// 和单击同一条一样只选中、读素材详情，不打开预览。这一页没有该文件时不选，记一条日志。
    fn land_quick_file(&mut self) {
        let Some(path) = self
            .sidebar
            .take_quick_file_for_directory(&self.files.current_path)
        else {
            return;
        };
        if !self.files.rows.iter().any(|row| row.path == path) {
            eprintln!("Nana 快捷访问的文件不在读回的这一页目录里：{path}");
            return;
        }
        let context = FileContext::from_model(self);
        let Some(follow) =
            self.files
                .activate_row(&context, &path, super::files::SelectionMode::Replace)
        else {
            eprintln!("Nana 快捷访问没能选中文件：{path}");
            return;
        };
        let file = self
            .files
            .rows
            .iter()
            .any(|row| row.path == follow && row.kind != "directory");
        if file && self.inspect.target_path.as_deref() != Some(follow.as_str()) {
            self.inspect.begin_selection(&follow);
        }
    }

    /// 读目录失败：文件表面自己发起的读取写在文件列；启动和换仓库的首屏失败停在启动页。
    pub(super) fn note_file_browser_failed(&mut self, error: String) {
        if self.files.loading || self.files.loading_more {
            let directory = self.files.current_path.clone();
            if self
                .sidebar
                .pending_quick_file()
                .is_some_and(|path| super::sidebar::parent_path(path) == directory)
            {
                eprintln!("Nana 快捷访问的父目录没有读回来，不选中文件：{directory}");
                self.sidebar.drop_quick_file_for_directory(&directory);
            }
        }
        if self.files.note_load_failed(&error) {
            return;
        }
        eprintln!("Nana 读取首屏目录失败：{error}");
        if self.workspace.startup.status == StartupStatus::Ready {
            self.status.fail(
                FailureSource::Directory,
                format!("无法读取文件列表：{error}"),
            );
        }
        self.workspace.note_first_screen_finished(Err(error));
        self.page = ShellPage::Error;
    }

    /// 归约结束时：活动仓库换了，清掉上一个仓库的内容；换仓库的启动页走完（或失败）时接着做等着的事；
    /// 同仓库刷新记下当前目录、等目录读完收尾。
    pub(super) fn settle_workspace(
        &mut self,
        active_before: &Option<String>,
        startup_before: StartupStatus,
    ) {
        if &self.workspace.active_repo_id != active_before {
            self.reset_repository_content();
            self.take.forget_kept();
        }
        let startup = &self.workspace.startup;
        if startup_before == StartupStatus::Loading && startup.mode == StartupMode::Switch {
            match startup.status {
                StartupStatus::Ready => super::inspect::search::resume_after_switch(self),
                StartupStatus::Error => super::inspect::search::drop_after_switch(self),
                StartupStatus::Idle | StartupStatus::Loading => {}
            }
        }
        let current = self.files.current_path.clone();
        self.workspace.note_refresh_directory(&current);
        self.settle_repository_refresh();
    }

    /// 清掉上一个仓库的目录、选择、预览、搜索和侧栏内容。
    /// 换仓库还在走时侧栏先清空，读完摘要（同步以后）再绑定新仓库；缺失、空库和启动以后的直接绑定。
    fn reset_repository_content(&mut self) {
        self.files.reset_for_repository();
        super::admin::forget_file_import(self);
        self.library.clear();
        self.continues.clear();
        self.operations.clear();
        self.tags.clear();
        self.gather.clear();
        self.inspect.clear();
        self.detail_asks.void();
        self.inspect.reset_search();
        self.admin.cache = None;
        self.player.disarm_preview_audio();
        if self.page == ShellPage::SelectedFile {
            self.page = ShellPage::FileList;
        }
        self.sync_repository_header();
        if self.workspace.startup.status == StartupStatus::Loading {
            self.sidebar.bind_repository(None, false);
        } else {
            self.bind_sidebar_repository();
        }
        if matches!(self.page, ShellPage::Settings | ShellPage::SettingsError)
            && let Some(repo_id) = self.workspace.active_repo_id.clone()
        {
            self.admin
                .push_effect(super::admin::AdminEffect::LoadCache { repo_id });
        }
    }

    /// 壳层上的仓库名称和 id 跟着活动仓库；列表空了回到空库页。
    fn sync_repository_header(&mut self) {
        self.repository_id = self.workspace.active_repo_id.clone();
        if let Some(repository) = self.workspace.active_repository() {
            self.repository_name = repository.name.clone();
        } else if self.workspace.main_region() == MainRegion::EmptyRepository {
            self.page = ShellPage::EmptyRepository;
            self.repository_id = None;
            self.repository_name = "默认资源库".into();
        }
    }

    /// 同一个仓库刷新时在后台重读侧栏（目录树、智能文件夹、播放集）、
    /// 仓库动作和硬链接候选。
    fn reload_repository_side_data(&mut self, repo_id: &str) {
        let panel = self.workspace.panel;
        self.sidebar.refresh_after_structure(repo_id, panel);
        self.admin.queue_actions(Some(repo_id.to_string()));
        self.files.check_hardlinks(repo_id);
        self.files.check_organize_plans(repo_id);
    }

    /// 同仓库刷新读完摘要：非静默地重读当前目录（任务弹层是「读取目录」）。智能文件夹视图没有目录可读、
    /// 文件正在变更时读不了，直接收尾。
    fn begin_refresh_directory(&mut self) {
        let Some(directory) = self.workspace.begin_refresh_directory() else {
            return;
        };
        let context = FileContext::from_model(self);
        if context.smart_folder || !self.files.request_refresh_read(&context, &directory) {
            eprintln!("Nana 刷新资源库不重读目录：智能文件夹视图或文件正在变更");
            self.workspace.finish_refresh();
        }
    }

    /// 同仓库刷新在等目录：目录不再在读时收尾。读当前目录失败、又不是根目录时，先退回根目录再读一次。
    fn settle_repository_refresh(&mut self) {
        if self.workspace.refresh_stage() != Some(RefreshStage::Directory) || self.files.loading {
            return;
        }
        if !self.files.error.is_empty() && self.workspace.fall_back_to_root() {
            let context = FileContext::from_model(self);
            if self.files.request_refresh_read(&context, "") {
                return;
            }
        }
        self.workspace.finish_refresh();
    }
}
