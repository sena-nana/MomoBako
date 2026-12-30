//! MomoBako 原生应用壳层和页面 ViewModel。
//!
//! 壳层只描述稳定的导航、状态和主内容层级；仓库、插件和任务服务通过
//! `ShellViewModel` 注入文本状态，避免把领域服务直接耦合到 Nana 控件树。

use crate::backend::services::repository::{
    AssetDetail, FileBrowserSnapshot, FilePreviewSourceResponse, PlaylistDetail,
    PlaylistPlayerContribution, PlaylistSummary, PluginConfigSnapshot, RepositorySnapshot,
    RepositorySummary, SystemLogPage, TaskProgressSnapshot,
};
use crate::settings::ApplicationSettings;

#[cfg(any(test, feature = "acceptance"))]
mod acceptance;
mod files;
pub(crate) mod page_track;
mod system_media;
mod workspace_dialogs;
pub(crate) use system_media::{poll as poll_media_keys, sync as sync_media_session};
mod admin_fields;
mod command_palette;
pub(crate) mod commands;
mod drag_look;
mod entry_actions;
mod focus_ring;
mod inspect_shortcuts;
mod palette;
mod pointer_gesture;
#[cfg(test)]
mod preview_fixture;
mod progress_fill;
mod sidebar_resize;
pub use pointer_gesture::observe_live_pointer;
pub(crate) use pointer_gesture::{note_routed_input, tick_external_folder_hover};
pub use sidebar_resize::note_sidebar_resize;
mod files_selection_box;
mod files_view;
mod finder_view;
mod thumbs;
pub(crate) use context_menu::{
    dismiss_context_menus_on_scroll, focus_loss_messages, window_resize_messages,
};
pub(crate) use files_view::load_more_if_sentinel_near;
pub(crate) use input::pointer_leave_message;
mod asset_key;
pub(crate) mod completion;
mod detail_asks;
pub(crate) mod group_list;
pub(crate) mod image_view;
mod inspect;
mod inspect_library;
pub(crate) use completion::CompletionMessage;
pub(crate) mod admin;
pub(crate) mod audio_decode;
mod inspect_metadata_view;
mod inspect_search_view;
mod inspect_view;
pub(crate) mod media_formats;
pub(crate) mod player;
pub(crate) mod search_collate;
#[cfg(test)]
pub(crate) use acceptance::scene as acceptance_scene;
#[cfg(any(test, feature = "acceptance"))]
pub use acceptance::{
    answer_books as acceptance_answer_books, gap_models as acceptance_gap_models,
};
pub use admin::{AdminMessage, SourceStep, ToolPageEntry};
pub use plugin_ui::PluginUiMessage;
#[cfg(any(test, feature = "acceptance"))]
pub use plugin_ui::PluginUis;
pub mod host_events;
pub(crate) mod input;
pub(crate) mod launch_page;
pub(crate) mod library;
mod library_kind;
pub(crate) mod library_views;
pub(crate) mod media_page;
mod playback_prep;
mod player_view;
pub(crate) mod plugin_ui;
mod sidebar;
mod sidebar_view;
pub use playback_prep::SourcePrep;
pub(crate) mod archive_page;
mod beside;
pub(crate) mod clients;
pub(crate) mod collections;
mod context_menu;
pub(crate) mod continue_list;
pub(crate) mod design_page;
pub(crate) mod duplicates;
mod focus_return;
pub(crate) mod font_page;
pub(crate) mod gather;
pub(crate) mod inspect_lyrics;
mod menu_focus;
pub(crate) mod model_page;
pub(crate) mod motion;
pub(crate) mod operations;
mod playback_progress;
pub(crate) mod read_page;
pub(crate) mod repo_operation;
mod scroll_anchor;
pub(crate) mod tags;
pub(crate) mod tree_sync;
mod view_requests;
pub(crate) mod watch;
pub(crate) mod watch_page;
pub(crate) mod waveform;
pub(crate) mod work_page;
mod workspace;
pub(crate) mod workspace_refresh;
#[cfg(windows)]
pub(crate) use commands::run_command;
pub(crate) use commands::{Command, KeyCombo, global_keys_wanted, note_global_keys};
pub use conditions::editor::EditorMessage;
pub(crate) use files::ProtocolFolderTree;
pub(crate) use files::local_time::clock;
pub(crate) use files::source_edit::SourceEditMessage;
pub use files::{
    BatchChange, BatchMessage, BatchOutcome, ContentPage, DisplayMode, EnsuredThumbnail, FileRow,
    FilesEffect, FilesMessage, OrganizeEffect, OrganizeMessage, RenameMessage, RenameOutcome,
    VirtualQuery, display_mode_path,
};
pub(crate) use inspect::NativeLoad;
pub(crate) use inspect::awaiting_stream_frame;
pub(crate) use inspect::native_preview::load as load_native_preview;
pub(crate) use inspect::poll_timers;
pub(crate) use inspect::rgba_png_data_url;
pub use inspect::search::FacetJob;
pub use inspect::search::finder::FinderMessage;
pub(crate) use inspect::search::load_facets;
#[cfg(test)]
pub(crate) use inspect::support::preview_media_session;
pub(crate) use inspect::support::{MediaParts, preview_media_parts};
pub use inspect::{
    HistoryStep, InspectEffect, InspectMessage, SearchPage, SearchRow, prepare_text,
};
pub(crate) use inspect_view::wants_preview_texture;
pub use player::PreviewPcm;
pub(crate) use pointer_gesture::mounted_entries;
pub(crate) use sidebar::escape_layer;
pub use sidebar::{
    FolderMutation, GapMessage, ShortcutId, SidebarEffect, SidebarFolder, SidebarMessage,
    SidebarPlaylist, SidebarSmartFolder, SidebarTree, SmartFolderChange, SmartFolderOutcome,
    SmartFolderResult,
};
pub(crate) use thumbs::{
    PREVIEW_MAX_EDGE, ThumbnailFrame, decode_preview_pixels, decode_thumbnail_file, fit_texture,
    plugin_preview_pixels, rasterize_svg_for_thumbnail, thumbnail_slot,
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
    /// 继续加载的下一页。列表已经不等下一页时丢掉，不当成新的首页换掉整份列表。
    FilePageLoaded(Result<FileBrowserSnapshot, String>),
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
    /// 派发层读回第 `ask` 次要的素材详情；后来又要过别的，这一份就不用了。
    AssetDetailRead {
        ask: u64,
        result: Result<AssetDetail, String>,
    },
    /// 第 `ask` 次的读取没能派出去；写进文件列，不换成错误页。
    AssetDetailUnsent {
        ask: u64,
        error: String,
    },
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
    /// 打开以后的后台同步做完了，成功时带内容有没有变。
    QuietSynced {
        token: u64,
        result: Result<bool, String>,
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
    /// 侧栏导航。具体分支在 `sidebar::reduce` 里归约。
    Sidebar(sidebar::SidebarMessage),
    /// 文件浏览和变更。具体分支在 `files::reduce` 里归约。
    Files(files::FilesMessage),
    /// 专辑、时间线这些库类型视图。具体分支在 `library_views::reduce` 里归约。
    LibraryView(library_views::LibraryViewMessage),
    /// 预览、元数据和搜索。具体分支在 `inspect::reduce` 里归约。
    Inspect(inspect::InspectMessage),
    /// 命令面板的开合，和命令要视图做的事，见 `commands.rs`。
    Command(commands::CommandMessage),
    /// 标题栏的搜索框，见 `inspect/search/finder.rs`。
    Finder(inspect::search::finder::FinderMessage),
    /// 改一条条件，搜索框和智能文件夹共用。
    Conditions(conditions::editor::EditorMessage),
    /// 补全候选和封面。具体分支在 `completion` 里归约。
    Completion(completion::CompletionMessage),
    /// 预览页的同组列表，见 `group_list.rs`。
    Group(group_list::GroupMessage),
    /// 正在放的那一轨的波形，见 `waveform.rs`。
    Waveform(waveform::WaveMessage),
    /// 预览页里看图的缩放、切换和全屏，见 `image_view.rs`。
    ImageView(image_view::ImageViewMessage),
    /// 动图的播放，见 `motion.rs`。
    Motion(motion::MotionMessage),
    /// 书的预览页：列页、取页、翻页，见 `read_page.rs`。
    Read(read_page::ReadMessage),
    /// 字体的预览页：打开字体、样张和字表，见 `font_page.rs`。
    Font(font_page::FontMessage),
    /// 3D 模型的预览页：打开、转动和放大，见 `model_page.rs`。
    Model(model_page::ModelMessage),
    /// 设计稿的图层、画板、字体和前几稿，见 `design_page.rs`。
    Design(design_page::DesignMessage),
    /// 游戏、软件和项目的那一页，见 `launch_page.rs`。
    Launch(launch_page::LaunchMessage),
    /// 打开压缩包看里面、输密码、取出来，见 `archive_page.rs`。
    Archive(archive_page::ArchiveMessage),
    /// 「继续」列表和播放进度，见 `continue_list.rs`。
    Continue(continue_list::ContinueMessage),
    /// 连着的程序，见 `clients.rs`。
    Clients(clients::ClientsMessage),
    /// 撤销、重做和「最近做过的事」，见 `operations.rs`。
    Operation(operations::OperationMessage),
    /// 标签页和旧名字，见 `tags.rs`。
    Tags(tags::TagsMessage),
    /// 「重复的」，见 `duplicates.rs`。
    Duplicate(duplicates::DuplicateMessage),
    /// 把东西收进资源库，见 `gather.rs`。
    Gather(gather::GatherMessage),
    /// 文件夹自己会做的事，见 `watch.rs`。
    Watch(watch::WatchMessage),
    /// 合集，和文件夹的说明、图标、颜色，见 `collections.rs`。
    Collections(collections::CollectionMessage),
    Lookup(lookup::LookupMessage),
    /// 复制、拖出、用什么打开和导出，见 `take.rs`。
    Take(take::TakeMessage),
    /// 播放列表成员、下载、回退、会话和播放条。具体分支在 `player::reduce` 里归约。
    Player(player::PlayerMessage),
    /// 设置、插件、日志、任务和仓库动作。具体分支在 `admin::reduce` 里归约。
    Admin(admin::AdminMessage),
    /// 插件自带界面的事件、数据和改动确认。具体分支在 `plugin_ui::reduce` 里归约。
    PluginUi(PluginUiMessage),
    /// 拖放、外部打开和关闭确认。具体分支在 `input::reduce` 里归约。
    Input(input::InputMessage),
    /// 日志广播和资源库结构更新。具体分支在 `host_events::reduce` 里归约。
    Host(host_events::HostMessage),
    /// 结构更新后的静默仓库列表和摘要。具体分支在 `workspace_refresh::reduce` 里归约。
    SilentWorkspace(workspace_refresh::SilentMessage),
    /// 刷新文件夹树时的同步和重读结果。具体分支在 `tree_sync::reduce` 里归约。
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
    /// 原图的宽高：缩小过的大图和放大重画的 SVG 才和像素不一样，这时记在这里。
    pub natural: Option<(u32, u32)>,
}

impl PreviewPixels {
    /// 原图的宽高。
    pub fn natural_size(&self) -> (u32, u32) {
        self.natural.unwrap_or((self.width, self.height))
    }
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
    /// 快捷键页，从设置页或命令面板进。
    Keys,
    /// 系统日志页。
    Logs,
}

impl ShellPage {
    /// 主区被设置或快捷键页占着：不看工作区面板。
    pub(crate) fn covers_workspace(&self) -> bool {
        matches!(self, Self::Settings | Self::SettingsError | Self::Keys)
    }
}

/// 壳层所需的宿主无关页面状态。
#[derive(Clone, Debug)]
pub struct ShellViewModel {
    pub page: ShellPage,
    pub repository_name: String,
    pub repository_id: Option<String>,
    pub dirty: bool,
    pub new_playlist_name: String,
    pub playlist_players: Vec<PlaylistPlayerContribution>,
    pub selected_new_playlist_player_type_id: Option<String>,
    pub playlist_dialog_open: bool,
    /// 新建播放集的请求在途：对话框留着，「创建」禁用，处理中不能关（等创建返回才关）。
    pub playlist_creating: bool,
    /// 新建播放集失败的原因，写在对话框里；重新打开或再次提交时清掉。
    pub playlist_dialog_error: String,
    /// 运行中的任务，任务弹层和侧栏「任务」的计数读它。
    pub task_progress: Vec<TaskProgressSnapshot>,
    pub settings: ApplicationSettings,
    /// 标记 `for_page` 造出的验收模型。界面和产品窗口共用同一套表面。
    pub acceptance_scene: bool,
    pub workspace: WorkspaceState,
    pub sidebar: sidebar::SidebarState,
    /// 当前资源库摘要里的素材：侧栏快捷方式的计数和访问记录的当场更新，见 `library.rs`。
    pub library: library::LibraryAssets,
    /// 没看完、没听完、没读完的条目，见 `continue_list.rs`。
    pub continues: continue_list::ContinueState,
    /// 连着的外部程序和配对码。
    pub clients: clients::ClientsState,
    /// 撤销、重做和「最近做过的事」，见 `operations.rs`。
    pub operations: operations::OperationsState,
    /// 标签页，见 `tags.rs`。
    pub(crate) tags: tags::TagsState,
    /// 改到一半的来源网址，按选中的哪几项记，换资源库也留着，见 `files/source_edit.rs`。
    pub(in crate::shell) source_edits: files::source_edit::SourceEdits,
    /// 「重复的」，见 `duplicates.rs`。
    pub duplicates: duplicates::DuplicatesState,
    /// 收进来的，见 `gather.rs`。
    pub gather: gather::GatherState,
    /// 正看着的文件夹自己会做的事，见 `watch.rs`。
    pub watch: watch::WatchState,
    /// 合集，和文件夹的说明、图标、颜色，见 `collections.rs`。
    pub collections: collections::CollectionsState,
    pub files: files::FilesState,
    /// 按库类型浏览当前文件夹：专辑、时间线这些，见 `library_views.rs`。
    pub library_views: library_views::LibraryViewsState,
    pub inspect: inspect::InspectState,
    /// 正在改的那一条条件。
    pub conditions: conditions::editor::EditorState,
    /// 预览页里正在看的素材的同组成员，见 `group_list.rs`。
    pub group_list: group_list::GroupListState,
    /// 作品页上正在放的那一轨的波形，见 `waveform.rs`。
    pub waveform: waveform::WaveformState,
    /// 作品页跟着播放器走到哪了，见 `work_page.rs`。
    pub page_track: page_track::PageTrackState,
    /// 预览页里看图的缩放和全屏，见 `image_view.rs`。
    pub image_view: image_view::ImageViewState,
    /// 正在放的动图，见 `motion.rs`。
    pub motion: motion::MotionState,
    /// 书的预览页开着哪一本、看到第几页，见 `read_page.rs`。
    pub read: read_page::ReadState,
    /// 字体的预览页，见 `font_page.rs`。
    pub fonts: font_page::FontState,
    /// 3D 模型的预览页，见 `model_page.rs`。
    pub models: model_page::ModelState,
    /// 正在看的素材提到的别的文件，见 `beside.rs`。
    pub(crate) beside: beside::BesideState,
    /// 正在看的设计稿，见 `design_page.rs`。
    pub designs: design_page::DesignState,
    /// 正在看的游戏、软件或项目，见 `launch_page.rs`。
    pub launch: launch_page::LaunchState,
    /// 正在看的压缩包，见 `archive_page.rs`。
    pub archives: archive_page::ArchiveState,
    /// 素材详情读到第几份。
    pub(crate) detail_asks: detail_asks::DetailAsks,
    pub completion: completion::CompletionState,
    /// 联网查信息。
    pub(crate) lookup: lookup::LookupState,
    /// 正在备的、正在导的和它们的浮层。
    pub(crate) take: take::TakeState,
    pub player: player::PlayerState,
    pub admin: admin::AdminState,
    /// 开着的插件界面，见 `plugin_ui/session.rs`。
    pub(crate) plugin_ui: plugin_ui::UiSessions,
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
    /// 播放进度的节流记号和在途的写入，见 `playback_progress.rs`。
    pub(crate) progress_gate: playback_progress::Gate,
}

impl Default for ShellViewModel {
    fn default() -> Self {
        Self {
            page: ShellPage::default(),
            repository_name: "默认资源库".into(),
            repository_id: None,
            dirty: false,
            new_playlist_name: String::new(),
            playlist_players: Vec::new(),
            selected_new_playlist_player_type_id: None,
            playlist_dialog_open: false,
            playlist_creating: false,
            playlist_dialog_error: String::new(),
            task_progress: Vec::new(),
            settings: ApplicationSettings::default(),
            acceptance_scene: false,
            workspace: WorkspaceState::default(),
            sidebar: sidebar::SidebarState::default(),
            library: library::LibraryAssets::default(),
            continues: continue_list::ContinueState::default(),
            clients: clients::ClientsState::default(),
            operations: operations::OperationsState::default(),
            tags: tags::TagsState::default(),
            source_edits: Default::default(),
            duplicates: duplicates::DuplicatesState::default(),
            gather: gather::GatherState::default(),
            watch: watch::WatchState::default(),
            collections: collections::CollectionsState::default(),
            files: files::FilesState::default(),
            library_views: library_views::LibraryViewsState::default(),
            inspect: inspect::InspectState::default(),
            conditions: conditions::editor::EditorState::default(),
            group_list: group_list::GroupListState::default(),
            waveform: waveform::WaveformState::default(),
            page_track: page_track::PageTrackState::default(),
            image_view: image_view::ImageViewState::default(),
            motion: motion::MotionState::default(),
            read: read_page::ReadState::default(),
            fonts: font_page::FontState::default(),
            models: model_page::ModelState::default(),
            beside: beside::BesideState::default(),
            designs: design_page::DesignState::default(),
            launch: launch_page::LaunchState::default(),
            archives: archive_page::ArchiveState::default(),
            detail_asks: detail_asks::DetailAsks::default(),
            completion: completion::CompletionState::default(),
            lookup: lookup::LookupState::default(),
            take: take::TakeState::default(),
            player: player::PlayerState::default(),
            admin: admin::AdminState::default(),
            plugin_ui: plugin_ui::UiSessions::default(),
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
            progress_gate: playback_progress::Gate::default(),
        }
    }
}

/// 主窗口默认逻辑宽，和窗口描述符的初始尺寸一致。
pub const DEFAULT_VIEWPORT_PX: f32 = 1200.0;
/// 更多条件开着时，窗口宽每变这么多就重算一行放几个取值。
const FACET_REFLOW_PX: f32 = 80.0;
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

    /// 宿主报告窗口逻辑宽。跨过 1120px 断点、或者开着的更多条件要重排时标记重建，返回要不要重建。
    pub fn set_viewport_width(&mut self, width: f32) -> bool {
        if !width.is_finite() || width <= 0.0 {
            eprintln!("Nana 窗口宽度无效，保持 {}：{width}", self.viewport_width);
            return false;
        }
        let crossed = self.narrow_viewport() != (width <= NARROW_VIEWPORT_PX);
        // 更多条件一行放几个取值按窗口宽算，宽度每变一档重排一次。
        let step = |width: f32| (width / FACET_REFLOW_PX) as u32;
        let reflow = self.inspect.filter_bar_open && step(width) != step(self.viewport_width);
        self.viewport_width = width;
        if crossed || reflow {
            self.mark_surface_dirty();
        }
        crossed || reflow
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
        let panel_before = self.workspace.panel;
        self.workspace.holding = workspace::replaced::holds(self);
        reduce::dispatch(self, message);
        if panel_before == WorkspacePanel::Duplicates && self.workspace.panel != panel_before {
            self.files.forget_wanted_thumbnails();
        }
        workspace::replaced::settle(self);
        if settings_before != workspace::SettingsWait::Bundle
            && self.workspace.startup.settings == workspace::SettingsWait::Bundle
        {
            // 首屏启动在离开启动页之前读完设置包：插件、API 设计和外部连接。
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
        player::yield_files::settle(self);
        self.settle_sidebar_dialogs();
        inspect::search::facets::settle(self);
        conditions::editor::settle(self);
        tree_sync::settle(self);
        library_views::settle(self);
        media_page::settle(self);
        archive_page::settle(self);
        files::replaced::settle(self);
        // 刚选中的、对话框刚拿起的，记下各是哪一件（`shell/files/held.rs`）。
        let context = files::FileContext::from_model(self);
        self.files.settle_held(&context);
        // 查询结果里正在看的和选中的，没有内容就去读（`shell/files/content.rs`）。
        let looking = self.inspect.open_path().map(str::to_string);
        self.files
            .settle_content(self.workspace.active_repo_id.as_deref(), looking.as_deref());
        take::settle_counts(self);
        let busy = looking.is_some() || self.player.wants_playing;
        if self.files.take_progress_moved(busy) && self.sidebar.shown_result().is_some() {
            self.sidebar.requery_quietly();
        }
        // 列表换过或者上一条生成结果回来了：给下一条还没有缩略图的条目排生成或来源封面（`shell/files/ensure.rs`）。
        self.files
            .settle_thumbnail_ensure(self.workspace.active_repo_id.as_deref());
        // 同一次归约里先后开始的操作，照开始的先后交给槽位：文件和侧栏的在前，换仓库的在后。
        self.operation.apply(&mut self.files.operation);
        self.operation.apply(&mut self.sidebar.operation);
        self.operation.apply(&mut self.workspace.operation);
        page_track::settle(self);
        group_list::settle(self);
        watch::settle(self);
        collections::settle(self);
        tags::settle(self);
        waveform::settle(self);
        motion::settle(self);
        image_view::settle(self);
        read_page::settle(self);
        font_page::settle(self);
        model_page::settle(self);
        design_page::settle(self);
        launch_page::settle(self);
        kind_view::settle(self);
        plugin_ui::settle(self);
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
                expected: Vec::new(),
            },
            sidebar::FolderMutation::Delete {
                repo_id,
                path,
                mode,
            } => files::FilesEffect::Delete {
                repo_id,
                paths: vec![path],
                mode: Some(mode.as_str().into()),
                expected: Vec::new(),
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
}

mod conditions;
mod field_bind;
mod field_labels;
mod hot;
mod interaction;
mod kind_view;
mod library_badge;
mod library_fields;
mod library_summary;
pub(crate) mod lookup;
mod reduce;
mod remount_state;
mod render;
mod route_admin;
mod route_clients;
mod route_continue;
mod route_empty;
mod route_files;
mod route_home;
mod route_missing;
mod route_playlists;
mod route_search;
mod route_settings;
mod route_startup;
mod row_sync;
mod share_bar;
mod shell_tint;
mod startup_view;
pub(crate) mod status;
pub(crate) mod take;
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
#[cfg(any(test, feature = "acceptance"))]
pub(crate) use view_host::settle_registered;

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
mod same_asset_tests;
#[cfg(test)]
mod search_flow_tests;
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
