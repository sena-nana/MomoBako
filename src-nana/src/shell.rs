//! MomoBako 原生应用壳层和页面 ViewModel。
//!
//! 壳层只描述稳定的导航、状态和主内容层级；仓库、插件和任务服务通过
//! `ShellViewModel` 注入文本状态，避免把领域服务直接耦合到 Nana 控件树。

use crate::backend::services::repository::{
    AssetDetail, FileBrowserEntry, FileBrowserSnapshot, FilePreviewSourceResponse, PlaylistDetail,
    PlaylistPlayerContribution, PlaylistSummary, PluginConfigSnapshot, RepositorySnapshot,
    RepositorySummary, SystemLogPage, TaskProgressSnapshot,
};
use crate::settings::ApplicationSettings;

#[cfg(any(test, feature = "acceptance"))]
mod acceptance;
mod files;
mod system_media;
mod workspace_dialogs;
pub(crate) use system_media::{poll as poll_media_keys, sync as sync_media_session};
mod admin_fields;
mod command_palette;
pub(crate) mod commands;
mod entry_actions;
mod inspect_shortcuts;
mod palette;
mod pointer_gesture;
mod progress_fill;
mod sidebar_resize;
pub use pointer_gesture::observe_live_pointer;
pub(crate) use pointer_gesture::{note_routed_input, tick_external_folder_hover};
pub use sidebar_resize::note_sidebar_resize;
mod files_selection_box;
mod files_view;
mod thumbs;
pub(crate) use context_menu::{
    dismiss_context_menus_on_scroll, focus_loss_messages, window_resize_messages,
};
pub(crate) use files_view::load_more_if_sentinel_near;
pub(crate) use input::pointer_leave_message;
mod inspect;
mod inspect_asmr;
mod inspect_library;
pub(crate) use inspect_asmr::{AsmrMessage, asmr_playlist_path};
pub(crate) mod admin;
pub(crate) mod audio_decode;
mod inspect_metadata_view;
mod inspect_search_view;
mod inspect_view;
pub(crate) mod player;
pub(crate) mod search_collate;
#[cfg(any(test, feature = "acceptance"))]
pub use acceptance::gap_models as acceptance_gap_models;
pub use admin::{AdminMessage, SourceStep, ToolPageEntry};
pub mod host_events;
pub(crate) mod input;
pub(crate) mod library;
mod playback_prep;
mod player_view;
mod sidebar;
mod sidebar_view;
pub use playback_prep::SourcePrep;
pub(crate) mod inspect_lyrics;
mod listening_progress;
pub(crate) use inspect::support::is_video_extension;
mod context_menu;
mod focus_return;
mod menu_focus;
pub(crate) mod repo_operation;
pub(crate) mod tree_sync;
mod view_requests;
mod workspace;
pub(crate) mod workspace_refresh;
pub(crate) use files::ProtocolFolderTree;
pub use files::{
    BatchChange, BatchMessage, BatchOutcome, EnsuredThumbnail, FileRow, FilesEffect, FilesMessage,
    HardlinkPrompt, RenameMessage, RenameOutcome, VirtualQuery, display_mode_path,
};
pub(crate) use inspect::NativeLoad;
pub(crate) use inspect::archive_entry_loaded;
pub(crate) use inspect::native_preview::load as load_native_preview;
pub(crate) use inspect::native_preview::preview_archive_entry;
pub(crate) use inspect::poll_timers;
#[cfg(test)]
pub(crate) use inspect::support::preview_media_session;
pub(crate) use inspect::support::{MediaParts, preview_media_parts};
pub use inspect::{
    DateBound, HistoryStep, InspectEffect, InspectMessage, NumberBound, SearchRequestDraft,
    SearchRow, prepare_text,
};
pub(crate) use inspect_view::wants_preview_texture;
pub use player::PreviewPcm;
pub(crate) use sidebar::escape_layer;
pub use sidebar::{
    FolderMutation, GapMessage, ShortcutId, SidebarEffect, SidebarFolder, SidebarMessage,
    SidebarPlaylist, SidebarSmartFolder, SidebarTree, SmartFolderChange, SmartFolderOutcome,
    SmartFolderResult,
};
pub(crate) use thumbs::{
    ThumbnailFrame, decode_preview_pixels, decode_thumbnail_file, thumbnail_slot,
};
pub use workspace::{
    DeleteMode, LibraryCategory, MainRegion, StartupStatus, SyncCounts, WorkspaceEffect,
    WorkspacePanel, WorkspaceRepository, WorkspaceState, last_repository_path, sidebar_prefs_path,
};

/// Nana Runtime 传递给应用状态的壳层交互消息。
pub enum ShellMessage {
    /// 打开设置页：读设置包和应用设置，设置页每次打开都读。
    OpenSettings,
    /// 带代次的仓库摘要结果：启动和换仓库的第 3 步，或者同一个仓库刷新时的读摘要。代次不对的丢掉。
    RepositorySnapshotLoaded {
        generation: u64,
        result: Result<RepositorySnapshot, String>,
    },
    FileBrowserLoaded(Result<FileBrowserSnapshot, String>),
    /// 来源目录下一页读回来了，只用来生成缩略图，不替换文件列表。
    VirtualThumbnailPage {
        repo_id: String,
        path: String,
        trash: bool,
        offset: usize,
        result: Result<FileBrowserSnapshot, String>,
    },
    /// 缩略图解码结果。像素由宿主上传，归约只留下原始宽高。
    ThumbnailPixels(Vec<ThumbnailFrame>),
    SelectFile {
        path: String,
        asset_id: Option<String>,
    },
    OpenDirectory(String),
    AssetDetailLoaded(Result<AssetDetail, String>),
    /// 同一个仓库刷新以后重读的素材详情。失败只记日志，不改页面。
    RefreshAssetLoaded(Result<AssetDetail, String>),
    PreviewPixelsLoaded {
        source: FilePreviewSourceResponse,
        pixels: Result<PreviewPixels, String>,
    },
    PluginConfigLoaded(Result<PluginConfigSnapshot, String>),
    LogsLoaded(Result<SystemLogPage, String>),
    ClearLogs,
    /// 删除播放集以后这个仓库的整份播放集列表。
    PlaylistsLoaded {
        repo_id: String,
        result: Result<Vec<PlaylistSummary>, String>,
    },
    /// 新建播放集的结果：成功时是整份列表和新建出来、要接着点开的播放集。
    PlaylistCreated {
        repo_id: String,
        result: Result<(Vec<PlaylistSummary>, Option<String>), String>,
    },
    PlaylistPlayersLoaded(Result<Vec<PlaylistPlayerContribution>, String>),
    NewPlaylistNameChanged(String),
    SelectPlaylistPlayer(String),
    OpenPlaylistDialog,
    ClosePlaylistDialog,
    CreatePlaylist,
    PlaylistDetailLoaded(Result<PlaylistDetail, String>),
    RemovePlaylistItem {
        playlist_id: String,
        item_id: String,
    },
    SettingsLoaded(Result<(ApplicationSettings, Option<String>), String>),
    SettingsThemeChanged(String),
    SettingsSaved(Result<ApplicationSettings, String>),
    /// 宿主观察到的运行中任务（排队、运行、取消中），整份换上。
    TaskProgressLoaded(Vec<TaskProgressSnapshot>),
    WindowAction(WindowAction),
    /// 托盘菜单选中的动作，宿主直接操作窗口，不进归约。
    Tray(crate::tray::TrayAction),
    /// 带代次的仓库列表结果。代次不匹配时保留当前启动步骤。
    WorkspaceListLoaded {
        generation: u64,
        result: Result<Vec<RepositorySummary>, String>,
    },
    /// 带代次的同步结果：启动、换仓库和同一个仓库的刷新都先同步资源库。成功时带同步写回的计数，首屏启动日志用。
    RepositorySynced {
        generation: u64,
        result: Result<workspace::SyncCounts, String>,
    },
    ToggleSidebar,
    StartupRetry,
    MissingRefresh,
    MissingChoosePath,
    MissingPathChanged(String),
    MissingSubmitPath,
    /// 重定向的结果：成功时是更新以后的仓库摘要。
    MissingRelocateFinished(Result<RepositorySummary, String>),
    MissingOpenDelete,
    MissingCloseDelete,
    MissingConfirmDelete(DeleteMode),
    MissingDeleteFinished(Result<(), String>),
    MissingOpenSourceSettings,
    SelectWorkspaceRepository(String),
    SetWorkspacePanel(WorkspacePanel),
    /// 侧栏导航。具体分支在 `sidebar::reduce_message` 里归约。
    Sidebar(sidebar::SidebarMessage),
    /// 文件浏览和变更。具体分支在 `files::reduce_message` 里归约。
    Files(files::FilesMessage),
    /// 预览、元数据和搜索。具体分支在 `inspect::reduce_message` 里归约。
    Inspect(inspect::InspectMessage),
    /// 命令面板的开合，和命令要视图做的事，见 `commands.rs`。
    Command(commands::CommandMessage),
    /// ASMR 作品队列、播放列表和补全候选。具体分支在 `inspect_asmr` 里归约。
    Asmr(inspect_asmr::AsmrMessage),
    /// 播放列表成员、下载、回退、会话和播放条。具体分支在 `player::reduce_message` 里归约。
    Player(player::PlayerMessage),
    /// 设置、插件、日志、任务和仓库动作。具体分支在 `admin::reduce_message` 里归约。
    Admin(admin::AdminMessage),
    /// 拖放、外部打开和关闭确认。具体分支在 `input::reduce_message` 里归约。
    Input(input::InputMessage),
    /// 日志广播和资源库结构更新。具体分支在 `host_events::reduce_message` 里归约。
    Host(host_events::HostMessage),
    /// 结构更新后的静默仓库列表和摘要。具体分支在 `workspace_refresh::reduce_message` 里归约。
    SilentWorkspace(workspace_refresh::SilentMessage),
    /// 刷新文件夹树时的同步和重读结果。具体分支在 `tree_sync::reduce_message` 里归约。
    TreeSync(tree_sync::TreeSyncMessage),
    /// 一次访问记录（`record_entry_access`）的结果：成功时是后端写下的访问时间，见 `library.rs`。
    EntryAccessRecorded {
        repo_id: String,
        path: String,
        result: Result<String, String>,
    },
}

/// 已解码的 RGBA 预览帧；解码在服务任务中完成，窗口线程只负责上传 GPU 纹理。
#[derive(Clone, Debug)]
pub struct PreviewPixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// 宿主无关的窗口生命周期动作。
#[derive(Clone, Copy, Debug)]
pub enum WindowAction {
    Minimize,
    ToggleMaximize,
    Close,
}

/// 主内容页面的可观察状态。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum ShellPage {
    /// 服务尚未返回仓库结构。
    #[default]
    Loading,
    /// 当前仓库没有可展示文件。
    EmptyRepository,
    /// 仓库服务返回可向用户解释的错误。
    Error,
    /// 展示文件列表。
    FileList,
    /// 展示当前选中的文件及预览入口。
    SelectedFile,
    /// 当前仓库的播放列表。
    Playlists,
    /// 插件原生设置贡献页。
    PluginSettings,
    /// 任务中心有正在运行的任务。
    TaskRunning,
    /// 播放会话正在使用统一宿主控制器。
    PlaybackRunning,
    /// 任务已请求取消但 worker 尚未退出。
    TaskCancelling,
    /// 当前资源存在同步冲突。
    Conflict,
    /// 编辑器存在尚未保存的内容。
    UnsavedEdit,
    /// 应用设置页。
    Settings,
    /// 设置校验失败，保留用户输入并阻止写入。
    SettingsError,
    /// 系统日志页。
    Logs,
}

/// 壳层所需的宿主无关页面状态。
#[derive(Clone, Debug)]
pub struct ShellViewModel {
    pub page: ShellPage,
    pub repository_name: String,
    pub repository_id: Option<String>,
    pub selected_path: Option<String>,
    pub dirty: bool,
    pub browser_entries: Vec<FileBrowserEntry>,
    pub current_directory: String,
    pub preview_token: Option<String>,
    pub preview_pixels: Option<PreviewPixels>,
    pub selected_playlist_id: Option<String>,
    pub new_playlist_name: String,
    pub playlist_players: Vec<PlaylistPlayerContribution>,
    pub selected_new_playlist_player_type_id: Option<String>,
    pub playlist_dialog_open: bool,
    /// 新建播放集的请求在途：对话框留着，「创建」禁用，处理中不能关（等创建返回才关）。
    pub playlist_creating: bool,
    /// 新建播放集失败的原因，写在对话框里；重新打开或再次提交时清掉。
    pub playlist_dialog_error: String,
    pub playlist_item_ids: Vec<String>,
    pub playlist_item_status: String,
    /// 运行中的任务，任务弹层和侧栏「任务」的计数读它。
    pub task_progress: Vec<TaskProgressSnapshot>,
    pub settings: ApplicationSettings,
    /// 标记 `for_page` 造出的验收模型。界面和产品窗口共用同一套表面。
    pub acceptance_scene: bool,
    pub workspace: WorkspaceState,
    pub sidebar: sidebar::SidebarState,
    /// 当前资源库摘要里的素材：侧栏快捷方式的计数和访问记录的当场更新，见 `library.rs`。
    pub library: library::LibraryAssets,
    pub files: files::FilesState,
    pub inspect: inspect::InspectState,
    pub asmr: inspect_asmr::AsmrUi,
    pub player: player::PlayerState,
    pub admin: admin::AdminState,
    pub input: input::InputState,
    /// 启动页和任务弹层进度条填充的宽度过渡，见 `progress_fill.rs`。
    pub fills: progress_fill::ProgressFills,
    /// 全局状态区：最近一次失败和它的来源，见 `status.rs`。
    pub status: status::StatusState,
    /// 文件夹树的「刷新」：同步仓库再刷新工作区，见 `tree_sync.rs`。
    pub tree_sync: tree_sync::TreeSyncState,
    /// 命令面板和快捷键的状态，见 `commands.rs`。
    pub commands: commands::CommandState,
    /// 任务弹层的「仓库操作」行，见 `repo_operation.rs`。
    pub operation: repo_operation::RepositoryOperation,
    /// 右键菜单打开时记下的滚动偏移。同一份菜单下偏移变了就关掉，见 `context_menu.rs`。
    pub(crate) context_menu_scroll: Option<context_menu::MenuScrollSnapshot>,
    /// 上次见到的窗口逻辑像素尺寸。变了才关右键菜单，见 `context_menu.rs`。
    pub(crate) context_menu_window: Option<(i32, i32)>,
    /// 窗口逻辑宽。唯一按窗口宽度切换的断点在播放条，见 [`NARROW_VIEWPORT_PX`]。
    pub viewport_width: f32,
    /// 对话框、弹层或打开文件夹之后，手势松开时要重建树。
    pub surface_dirty: bool,
    /// 状态版本：每次归约加一，归约之外改了界面要读的状态、标脏时也加一。视图据此判断上次整体
    /// 同步之后状态有没有变过，整块重挂的内容按它决定要不要重挂。
    pub(crate) revision: u64,
    /// `prepare` 里产生的目录浏览。这一帧就要提交，不能等下一次 `update`。
    pub(crate) staged_browses: Vec<sidebar::SidebarEffect>,
    /// ASMR 收听进度的节流记号，见 `listening_progress.rs`。
    pub(crate) listening: listening_progress::Gate,
}

impl Default for ShellViewModel {
    fn default() -> Self {
        Self {
            page: ShellPage::default(),
            repository_name: "默认资源库".into(),
            repository_id: None,
            selected_path: None,
            dirty: false,
            browser_entries: Vec::new(),
            current_directory: String::new(),
            preview_token: None,
            preview_pixels: None,
            selected_playlist_id: None,
            new_playlist_name: String::new(),
            playlist_players: Vec::new(),
            selected_new_playlist_player_type_id: None,
            playlist_dialog_open: false,
            playlist_creating: false,
            playlist_dialog_error: String::new(),
            playlist_item_ids: Vec::new(),
            playlist_item_status: String::new(),
            task_progress: Vec::new(),
            settings: ApplicationSettings::default(),
            acceptance_scene: false,
            workspace: WorkspaceState::default(),
            sidebar: sidebar::SidebarState::default(),
            library: library::LibraryAssets::default(),
            files: files::FilesState::default(),
            inspect: inspect::InspectState::default(),
            asmr: inspect_asmr::AsmrUi::default(),
            player: player::PlayerState::default(),
            admin: admin::AdminState::default(),
            input: input::InputState::default(),
            fills: progress_fill::ProgressFills::default(),
            status: status::StatusState::default(),
            tree_sync: tree_sync::TreeSyncState::default(),
            commands: commands::CommandState::default(),
            operation: repo_operation::RepositoryOperation::default(),
            context_menu_scroll: None,
            context_menu_window: None,
            viewport_width: DEFAULT_VIEWPORT_PX,
            surface_dirty: false,
            revision: 0,
            staged_browses: Vec::new(),
            listening: listening_progress::Gate::default(),
        }
    }
}

/// 主窗口默认逻辑宽，和窗口描述符的初始尺寸一致。
pub const DEFAULT_VIEWPORT_PX: f32 = 1200.0;
/// 窄屏断点：窗口不超过这个宽度时，播放条改成三行。
pub const NARROW_VIEWPORT_PX: f32 = 1120.0;

impl ShellViewModel {
    /// 创建某一页面的验收模型，并挂上和产品窗口相同的表面。
    #[cfg(any(test, feature = "acceptance"))]
    pub fn for_page(page: ShellPage) -> Self {
        let mut model = Self {
            page,
            acceptance_scene: true,
            ..Self::default()
        };
        acceptance::seed(&mut model);
        model
    }

    /// 宿主报告窗口逻辑宽。跨过 1120px 断点时标记重建，返回是否跨过。
    pub fn set_viewport_width(&mut self, width: f32) -> bool {
        if !width.is_finite() || width <= 0.0 {
            eprintln!("Nana 窗口宽度无效，保持 {}：{width}", self.viewport_width);
            return false;
        }
        let crossed = self.narrow_viewport() != (width <= NARROW_VIEWPORT_PX);
        self.viewport_width = width;
        if crossed {
            self.mark_surface_dirty();
        }
        crossed
    }

    /// 归约之外改了界面要读的状态：标脏，并让状态版本加一，整块重挂的内容随后按新状态重挂。
    pub(crate) fn mark_surface_dirty(&mut self) {
        self.surface_dirty = true;
        self.revision = self.revision.wrapping_add(1);
    }

    /// 窗口是否落在窄屏断点内。
    pub fn narrow_viewport(&self) -> bool {
        self.viewport_width <= NARROW_VIEWPORT_PX
    }

    /// 把一份播放集详情写到页面字段上：选中的编号、排序用的条目编号、未就绪说明。不改播放队列。
    fn write_open_playlist_fields(&mut self, detail: &PlaylistDetail) {
        self.selected_playlist_id = Some(detail.playlist.playlist_id.clone());
        self.playlist_item_ids = detail
            .items
            .iter()
            .map(|item| item.playlist_item_id.clone())
            .collect();
        self.playlist_item_status = detail
            .items
            .iter()
            .filter(|item| item.status != "ready")
            .map(|item| {
                format!(
                    "{}: {}",
                    item.filename,
                    item.status_reason
                        .clone()
                        .unwrap_or_else(|| item.status.clone())
                )
            })
            .collect::<Vec<_>>()
            .join(" · ");
    }

    /// 在 ViewModel 边界集中处理导航和页面动作，避免控件闭包直接修改领域状态。
    pub fn reduce(&mut self, message: ShellMessage) {
        self.revision = self.revision.wrapping_add(1);
        let (before, seq, started) = (
            status::Activity::of(self),
            self.status.seq(),
            status::starts_operation(&message),
        );
        let startup_before = self.workspace.startup.status;
        let settings_before = self.workspace.startup.settings;
        let active_before = self.workspace.active_repo_id.clone();
        self.reduce_inner(message);
        if settings_before != workspace::SettingsWait::Bundle
            && self.workspace.startup.settings == workspace::SettingsWait::Bundle
        {
            // 首屏启动在离开启动页之前读完设置包：插件、钩子记录、API 设计和外部连接。
            // 没有仓库、仓库丢失的启动也读，添加资源库的来源列表要用插件清单。换仓库不读。
            // 设置包和随后的播放器类型都回来才结束启动（`admin_reduce::apply_bundle`、`PlaylistPlayersLoaded`）。
            self.admin.begin_settings_load();
        }
        let launch = self.workspace.startup.mode == workspace::StartupMode::Launch;
        if startup_before != StartupStatus::Ready
            && self.workspace.startup.status == StartupStatus::Ready
            && launch
        {
            self.settle_launch();
        }
        self.settle_workspace(&active_before, startup_before);
        self.flush_folder_mutations();
        self.settle_sidebar_dialogs();
        tree_sync::settle(self);
        // 列表换过或者上一条生成结果回来了：给下一条还没有缩略图的条目排生成或来源封面（`shell/files/ensure.rs`）。
        self.files
            .settle_thumbnail_ensure(self.workspace.active_repo_id.as_deref());
        // 同一次归约里先后开始的操作，照开始的先后交给槽位：文件和侧栏的在前，换仓库的在后。
        self.operation.apply(&mut self.files.operation);
        self.operation.apply(&mut self.sidebar.operation);
        self.operation.apply(&mut self.workspace.operation);
        self.settle_status(&before, seq, started);
        self.follow_fills();
    }

    fn flush_folder_mutations(&mut self) {
        let Some(mutation) = self.sidebar.take_folder_mutation() else {
            return;
        };
        let effect = match mutation {
            sidebar::FolderMutation::Create {
                repo_id,
                parent,
                name,
            } => files::FilesEffect::CreateDirectory {
                repo_id,
                parent: (!parent.is_empty()).then_some(parent),
                name,
            },
            sidebar::FolderMutation::Rename {
                repo_id,
                path,
                name,
            } => files::FilesEffect::Rename {
                repo_id,
                path,
                new_name: name,
            },
            sidebar::FolderMutation::Delete {
                repo_id,
                path,
                mode,
            } => files::FilesEffect::Delete {
                repo_id,
                paths: vec![path],
                mode: Some(mode.as_str().into()),
            },
        };
        self.files.enqueue(effect);
    }

    /// 启动页进度条的目标百分比交给填充过渡（`progress_fill.rs`），任务弹层各行的也一样。
    fn follow_fills(&mut self) {
        self.fills
            .set_startup(f32::from(self.workspace.startup.percent));
        self.follow_task_fills();
    }

    /// 任务弹层各行进度条的目标宽度交给填充过渡（`.progress-bar__fill` 的宽度过渡）。归约以后、准备帧里仓库操作行
    /// 往上爬或收起以后都要调。
    pub(crate) fn follow_task_fills(&mut self) {
        let targets = admin::task_fill_targets(self);
        self.fills.set_rows(&targets);
    }

    fn reduce_inner(&mut self, message: ShellMessage) {
        let Some(message) = commands::reduce_message(self, message) else {
            return;
        };
        let Some(message) = input::reduce_message(self, message) else {
            return;
        };
        let Some(message) = player::reduce_message(self, message) else {
            return;
        };
        let Some(message) = sidebar::reduce_message(self, message) else {
            return;
        };
        let Some(message) = files::reduce_message(self, message) else {
            return;
        };
        let Some(message) = inspect::reduce_message(self, message) else {
            return;
        };
        let Some(message) = inspect_asmr::reduce_message(self, message) else {
            return;
        };
        let Some(message) = admin::reduce_message(self, message) else {
            return;
        };
        let Some(message) = host_events::reduce_message(self, message) else {
            return;
        };
        let Some(message) = workspace_refresh::reduce_message(self, message) else {
            return;
        };
        let Some(message) = tree_sync::reduce_message(self, message) else {
            return;
        };
        match message {
            ShellMessage::WorkspaceListLoaded { generation, result } => {
                self.apply_loaded_repositories(Some(generation), result);
            }
            ShellMessage::RepositorySnapshotLoaded { generation, result } => {
                self.apply_repository_snapshot(generation, result)
            }
            ShellMessage::FileBrowserLoaded(Ok(browser)) => self.apply_file_browser(browser),
            ShellMessage::ThumbnailPixels(frames) => {
                self.files.note_thumbnail_sizes(&frames);
            }
            ShellMessage::FileBrowserLoaded(Err(error)) => self.note_file_browser_failed(error),
            ShellMessage::VirtualThumbnailPage {
                repo_id,
                path,
                trash,
                offset,
                result,
            } => {
                self.files
                    .note_virtual_thumbnail_page(&repo_id, &path, trash, offset, result);
            }
            ShellMessage::SelectFile { path, asset_id } => {
                self.page = ShellPage::SelectedFile;
                self.player.disarm_preview_audio();
                self.inspect.begin_selection(&path);
                inspect_view::seed_preview_facts(self, &path);
                if !files_view::previewing(self) {
                    inspect_view::seed_detail_card_editor(self, &path);
                }
                self.selected_path = Some(path);
                self.preview_token = None;
                self.preview_pixels = None;
                if let (Some(repo_id), Some(asset_id)) = (self.repository_id.clone(), asset_id) {
                    self.inspect
                        .push_effect(InspectEffect::LoadAsset { repo_id, asset_id });
                }
            }
            ShellMessage::OpenDirectory(path) => {
                self.page = ShellPage::FileList;
                self.player.disarm_preview_audio();
                self.selected_path = None;
                self.preview_token = None;
                self.preview_pixels = None;
                self.inspect.clear();
                if let Some(repo_id) = self.repository_id.clone() {
                    self.files.push_effect(FilesEffect::Browse {
                        repo_id,
                        path,
                        trash: false,
                        offset: 0,
                        limit: 200,
                        append: false,
                    });
                }
            }
            ShellMessage::AssetDetailLoaded(Ok(detail)) => {
                self.page = ShellPage::SelectedFile;
                self.selected_path = Some(detail.summary.path.clone());
                // 单击只在右侧详情里看：不读预览内容，不准备播放源，也不记访问。
                let preview = self.files.preview_open(Some(detail.summary.path.as_str()));
                self.inspect.note_selected_detail(&detail, preview);
                // 预览页头的四行读预览中的条目，不读当前素材详情。
                // 详情可以写下缩略图和元数据，类型、大小、硬链接和修改时间仍按列表或播放集条目填回去。
                let path = detail.summary.path.clone();
                inspect_view::seed_preview_facts(self, &path);
                if !preview {
                    inspect_view::seed_detail_card_editor(self, &path);
                }
                if let Some(session) = self.inspect.media_session().cloned() {
                    self.player.adopt_session(session);
                }
            }
            ShellMessage::AssetDetailLoaded(Err(error)) => {
                self.status.fail(
                    status::FailureSource::Asset,
                    format!("无法读取文件元数据：{error}"),
                );
                self.page = ShellPage::Error;
                self.inspect.note_detail_error(&error);
            }
            ShellMessage::PreviewPixelsLoaded { source, pixels } => {
                // 预览源准备好时后端已经写下访问时间（`prepare_preview_file_source`），这里当场改「最近使用」。
                if !source.token.is_empty() {
                    self.note_entry_access(
                        &source.repo_id,
                        &source.path,
                        &admin::support::now_iso8601(),
                    );
                }
                let pixels_ok = pixels.is_ok();
                let error_text = pixels.as_ref().err().cloned();
                if !self
                    .inspect
                    .note_pixels(&source.path, pixels_ok, error_text.as_deref())
                {
                    return;
                }
                self.page = ShellPage::SelectedFile;
                self.preview_token = Some(source.token);
                self.preview_pixels = pixels.ok();
            }
            ShellMessage::PlaylistsLoaded {
                repo_id,
                result: Ok(playlists),
            } => {
                self.apply_playlist_list(&repo_id, &playlists, None);
            }
            ShellMessage::PlaylistsLoaded {
                result: Err(error), ..
            } => {
                eprintln!("Nana 播放集删除失败：{error}");
                self.status.fail(
                    status::FailureSource::Playlist,
                    format!("播放集操作失败：{error}"),
                );
            }
            ShellMessage::PlaylistCreated { repo_id, result } => {
                self.note_playlist_created(&repo_id, result)
            }
            ShellMessage::PlaylistPlayersLoaded(Ok(mut players)) => {
                // 按名称的 zh-CN 顺序排，新建播放集默认选第一项。
                players.sort_by(|left, right| {
                    search_collate::compare_zh(&left.label, &right.label)
                        .then_with(|| left.player_type_id.cmp(&right.player_type_id))
                });
                self.playlist_players = players;
                if self.selected_new_playlist_player_type_id.is_none() {
                    self.selected_new_playlist_player_type_id = self
                        .playlist_players
                        .first()
                        .map(|player| player.player_type_id.clone());
                }
                self.workspace.note_players_loaded();
            }
            ShellMessage::PlaylistPlayersLoaded(Err(error)) => {
                self.status.fail(
                    status::FailureSource::Playlist,
                    format!("无法读取播放器类型：{error}"),
                );
                self.workspace.note_players_loaded();
            }
            ShellMessage::NewPlaylistNameChanged(value) => {
                self.new_playlist_name = value;
            }
            ShellMessage::SelectPlaylistPlayer(player_type_id) => {
                self.selected_new_playlist_player_type_id = Some(player_type_id);
            }
            ShellMessage::OpenPlaylistDialog => self.open_playlist_dialog(),
            ShellMessage::ClosePlaylistDialog => self.close_playlist_dialog(),
            ShellMessage::CreatePlaylist => self.submit_playlist_dialog(),
            ShellMessage::PlaylistDetailLoaded(Ok(detail)) => {
                if self
                    .sidebar
                    .bound_repo_id()
                    .is_some_and(|repo_id| repo_id != detail.playlist.repo_id.as_str())
                {
                    eprintln!("Nana 忽略过期的播放集详情：{}", detail.playlist.playlist_id);
                    return;
                }
                self.write_open_playlist_fields(&detail);
            }
            ShellMessage::PlaylistDetailLoaded(Err(error)) => {
                eprintln!("Nana 播放集详情读取或条目修改失败：{error}");
                self.status.fail(
                    status::FailureSource::Playlist,
                    format!("播放集操作失败：{error}"),
                );
            }
            ShellMessage::RemovePlaylistItem {
                playlist_id,
                item_id,
            } => {
                if let Some(repo_id) = self.repository_id.clone() {
                    self.player.push_effect(player::PlayerEffect::RemoveItem(
                        crate::backend::services::repository::PlaylistItemRemoveRequest {
                            repo_id,
                            playlist_id,
                            playlist_item_id: item_id,
                        },
                    ));
                }
            }
            ShellMessage::OpenSettings
            | ShellMessage::PluginConfigLoaded(_)
            | ShellMessage::LogsLoaded(_)
            | ShellMessage::ClearLogs
            | ShellMessage::SettingsLoaded(_)
            | ShellMessage::SettingsThemeChanged(_)
            | ShellMessage::SettingsSaved(_)
            | ShellMessage::TaskProgressLoaded(_)
            | ShellMessage::Admin(_) => {}
            ShellMessage::WindowAction(_) | ShellMessage::Tray(_) => {}
            ShellMessage::RepositorySynced { generation, result } => {
                self.note_repository_synced(generation, result)
            }
            ShellMessage::ToggleSidebar => self.workspace.toggle_sidebar(),
            ShellMessage::StartupRetry => {
                self.workspace.retry_startup();
            }
            ShellMessage::MissingRefresh => self.workspace.refresh_missing(),
            ShellMessage::MissingChoosePath => input::begin_relocate_dialog(self),
            ShellMessage::MissingPathChanged(value) => self.workspace.set_path_draft(value),
            ShellMessage::MissingSubmitPath => self.workspace.submit_missing_path(),
            ShellMessage::MissingRelocateFinished(result) => {
                self.workspace.note_relocate_finished(result)
            }
            ShellMessage::MissingOpenDelete => self.workspace.open_delete_dialog(),
            ShellMessage::MissingCloseDelete => self.workspace.close_delete_dialog(),
            ShellMessage::MissingConfirmDelete(mode) => {
                self.workspace.confirm_delete(mode);
            }
            // 删掉当前仓库以后换到下一个（或回到空库），壳层上的内容在归约结束时随活动仓库一起清掉。
            ShellMessage::MissingDeleteFinished(result) => {
                self.workspace.note_delete_finished(result)
            }
            ShellMessage::MissingOpenSourceSettings => {
                if let Some(plugin_id) = self.workspace.open_source_settings() {
                    admin::open_settings_page(self, Some(&plugin_id));
                }
            }
            ShellMessage::SelectWorkspaceRepository(repo_id) => {
                self.select_workspace_repository(&repo_id)
            }
            // 选面板就是去首页的这个面板：设置页上点「拓展」「日志」「动作」或在标题栏搜索都离开设置页
            // （从设置页切面板或打开搜索都先回到工作区）。
            ShellMessage::SetWorkspacePanel(panel) => {
                self.workspace.panel = panel;
                self.leave_settings_page();
            }
            ShellMessage::Sidebar(_) => {}
            ShellMessage::Files(_) => {}
            ShellMessage::Inspect(_) => {}
            ShellMessage::Player(_) => {}
            ShellMessage::Input(_) => {}
            ShellMessage::Command(_) => {}
            ShellMessage::Host(_) => {}
            ShellMessage::SilentWorkspace(_) => {}
            ShellMessage::TreeSync(_) => {}
            ShellMessage::Asmr(_) => {}
            ShellMessage::EntryAccessRecorded {
                repo_id,
                path,
                result,
            } => self.note_access_recorded(&repo_id, &path, result),
            ShellMessage::RefreshAssetLoaded(result) => self.note_refresh_asset(result),
        }
    }
}

mod field_bind;
mod field_labels;
mod hot;
mod interaction;
mod library_fields;
mod remount_state;
mod render;
mod route_admin;
mod route_empty;
mod route_files;
mod route_home;
mod route_missing;
mod route_playlists;
mod route_search;
mod route_settings;
mod route_startup;
mod row_sync;
mod shell_tint;
mod startup_view;
pub(crate) mod status;
mod title_bar;
mod view_host;
mod view_part;
mod view_part_overlay;
mod view_part_primary;
mod view_part_sidebar;
mod workbench;
mod workspace_flow;
#[cfg(any(test, feature = "acceptance"))]
pub use interaction::commit_interaction;
pub(crate) use interaction::window_action_commands;
pub(crate) use view_host::ShellView;
pub use view_host::mount_shell;

#[cfg(test)]
mod data_load_tests;
#[cfg(test)]
mod disabled_fade_tests;
#[cfg(test)]
mod escape_tests;
#[cfg(test)]
mod frame_timing_tests;
#[cfg(test)]
mod operation_row_tests;
#[cfg(test)]
mod startup_log_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod thumbnail_host_tests;
#[cfg(test)]
pub(crate) mod view_harness;
#[cfg(test)]
mod workspace_switch_tests;
