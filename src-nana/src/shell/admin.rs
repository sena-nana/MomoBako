//! 设置、插件、日志、任务和仓库动作的状态。
//!
//! 覆盖设置页、插件管理、来源登录、系统日志、任务弹层、拓展页和仓库动作面板。
//! 消息在 `admin_reduce` 里归约，副作用由 `dispatch::admin` 交给领域服务。

use super::plugin_ui::PluginUis;
use std::collections::BTreeMap;

use crate::backend::services::repository::{
    ApiDesignSnapshot, CacheSnapshot, PluginConfigSnapshot, PluginHookExecutionRecord,
    PluginManifest, RepositoryAction, RepositorySummary, SystemLogRecord, SystemLogWriteRequest,
};
use crate::backend::services::runtime::ExternalApiConnectionStatus;

use super::player::PlayerMessage;
use super::{ShellMessage, ShellViewModel, WorkspacePanel};

pub(crate) mod support;
mod time;
pub(crate) use time::iso8601_from_unix_ms;
mod actions_view;
pub(crate) mod api;
pub(crate) mod bind;
mod downloader;
pub(crate) mod icons;
mod logs_state;
mod logs_view;
mod marks;
mod office;
mod plugin_card;
mod plugins_state;
mod plugins_view;
mod reduce;
mod settings_state;
mod settings_view;
pub(crate) mod source_download;
mod source_page;
pub(crate) mod source_provision;
pub(crate) mod source_target;
mod source_target_view;
pub(crate) mod style;
mod tool_native;
mod tools;
mod ui_choice;
mod view;

pub(crate) use actions_view::{ActionsSignals, ActionsView, actions_panel};
pub(crate) use logs_state::{LogsSignals, LogsView};
#[cfg(test)]
pub(crate) use logs_view::LIST_FLOOR as LOG_LIST_FLOOR;
pub(crate) use logs_view::logs_panel;
pub(crate) use plugins_state::{PluginPanelSignals, PluginPanelView};
pub(crate) use plugins_view::delete_dialog as plugin_delete_dialog;
pub(crate) use reduce::{
    clear_logs, config_loaded, follow_repository, logs_loaded, open_panel, open_settings_page,
    reduce, set_theme, settings_loaded, settings_saved, settle_directory_open,
};
pub(crate) use reduce::{save_settings_draft, settings_values};
pub(crate) use settings_state::{SettingsSignals, SettingsView};
pub(crate) use settings_view::settings_page;
pub(crate) use source_provision::SourceAuthState;
pub use source_provision::SourceStep;
pub(crate) use source_target_view::target_dialog as download_target_dialog;
pub(crate) use tool_native::{
    arm_tool_file_import, begin_tool_file_import, drop_tool_file_import, eagle_import_report,
    note_file_import_settled, note_import_settled as note_eagle_import_settled,
};
pub(crate) use tools::{ToolsSignals, active_page as active_tool_page, extensions_page};
#[cfg(test)]
pub(crate) use ui_choice::tile_choices;
pub(crate) use view::{TaskPopoverView, task_fill_targets, task_panel};

#[cfg(test)]
mod settings_tests;
#[cfg(test)]
mod tests;

/// 插件配置、安装、日志筛选、任务弹层、来源登录和仓库动作消息。
#[derive(Clone, Debug)]
pub enum AdminMessage {
    SetKeyword(String),
    SetEnabled {
        plugin_id: String,
        enabled: bool,
    },
    RequestDelete(String),
    CancelDelete,
    ConfirmDelete,
    ToggleSettings(String),
    RoutePlugin(String),
    /// 选项或勾选的字段值，选了就提交。
    ConfigInput {
        plugin_id: String,
        key: String,
        text: String,
        checked: Option<bool>,
    },
    /// 单行字段的草稿，回车或失焦时提交（[`AdminMessage::CommitDraft`]）。
    FieldDraft {
        plugin_id: String,
        key: String,
        value: String,
    },
    /// JSON 字段的草稿，失焦时提交。
    JsonDraft {
        plugin_id: String,
        key: String,
        value: String,
    },
    /// 单行字段回车，单行和 JSON 字段失焦：草稿和现在的值不同才提交。
    CommitDraft {
        plugin_id: String,
        key: String,
    },
    ResetConfig {
        plugin_id: String,
        key: String,
    },
    ChooseArchive,
    RefreshPlugins,
    InstallArchive(Option<String>),
    PluginsReplaced(Result<Vec<PluginManifest>, String>),
    /// 插件自带的界面装好了。`request` 是发起时的编号。
    PluginUisLoaded {
        request: u64,
        result: Result<PluginUis, String>,
    },
    OpenDataDirectory(String),
    DataDirectoryFinished {
        name: String,
        result: Result<String, String>,
    },
    HooksLoaded(Result<Vec<PluginHookExecutionRecord>, String>),
    CacheLoaded(Result<CacheSnapshot, String>),
    ApiDesignLoaded(Result<ApiDesignSnapshot, String>),
    /// 设置页一次读完的四份数据。任何一份失败，整批都不写入。资源库的缓存占用另走 [`Self::CacheLoaded`]。
    SettingsBundleLoaded {
        plugins: Result<Vec<PluginManifest>, String>,
        hooks: Result<Vec<PluginHookExecutionRecord>, String>,
        api: Result<ApiDesignSnapshot, String>,
        external: Result<ExternalApiConnectionStatus, String>,
    },
    SetCornerStyle(String),
    SetCornerRadius(String),
    CopyExternal {
        label: String,
        value: String,
    },
    ExportExternal,
    CompleteExport(Option<String>),
    WriteFinished(Result<(), String>),
    SetAudioPlayer(Option<String>),
    ToggleLogLevel(String),
    ToggleLogKind(String),
    SetLogPlugin(String),
    SetLogRepo(String),
    SetLogSearch(String),
    ResetLogFilters,
    SetLogPaused(bool),
    /// 展开或收起一条日志的上下文。
    ToggleLogContext(String),
    /// 清空系统日志的结果。成功直接把手上的日志清空，不再重读。
    LogsCleared(Result<(), String>),
    ToggleTaskPopover,
    /// 弹层头部的关闭按钮和弹层外的点击层。Escape 走全局的 [`crate::shell::escape_layer`]。
    CloseTaskPopover,
    /// 任务弹层开了或关了（框架发的 `PopoverToggled`）。
    TaskPopoverToggled(bool),
    /// 取消一个排队或运行中的后台任务。仓库操作行和已经在取消的任务不发请求。
    CancelTask(String),
    SelectAction(String),
    RunAction(Option<String>),
    /// 启用或停用选中的动作。结果由 `ActionChanged` 带回。
    SetActionEnabled(bool),
    ActionsLoaded {
        repo_id: String,
        result: Result<Vec<RepositoryAction>, String>,
    },
    ActionRunFinished {
        result: Result<RepositoryAction, String>,
    },
    /// 启停保存完了，带回这个动作现在的样子。
    ActionChanged {
        repo_id: String,
        result: Result<RepositoryAction, String>,
    },
    SetToolPages(Vec<ToolPageEntry>),
    SelectToolPage(String),
    /// API Playground 上的输入和请求。
    Api(api::ApiMessage),
    /// 文件右键里能直接调用的插件动作。
    CallFilePlugin {
        plugin_id: String,
        method: String,
        payload: serde_json::Value,
        repository_id: Option<String>,
    },
    /// 文件插件动作（清理缓存、重新获取播放资源）结束。成功刷新资源库，失败写到文件错误。
    FilePluginFinished {
        method: String,
        result: Result<serde_json::Value, String>,
    },
    /// 来源下载结束（到本地或到其他资源库）：插件交回的结果和导入时跳过的同名文件，带着开始时的下载回来
    /// （`shell/admin/source_download.rs`）。
    DownloadFinished {
        run: source_download::DownloadRun,
        result: Result<source_download::DownloadOutcome, String>,
    },
    /// 宿主写系统日志的结果。写不进去时只记标准错误。
    LogsWritten(Result<(), String>),
    /// 文件右键里的「下载到其他资源库」：一个候选直接下载，几个候选弹出「选择目标资源库」（`shell/admin/source_target.rs`）。
    BeginRepositoryDownload(source_target::RepositoryDownload),
    /// 「选择目标资源库」里点了一个资源库。
    ChooseDownloadRepository(String),
    /// 「选择目标资源库」的取消、点外面和 Escape。
    CancelDownloadRepository,
    /// 文件右键里的「创建播放列表」：在本地建来源歌单对应的播放集，再把目录加进去。
    CreateSourcePlaylist {
        playlist: super::entry_actions::SourcePlaylist,
        repository_id: Option<String>,
    },
    /// 来源播放集建好、目录加进去了，或者哪一步失败了。
    SourcePlaylistFinished(Result<(), String>),
    /// 来源登录：连接新账号或重新登录。`repo_id` 为空是连接新账号。
    BeginSourceAuth {
        plugin_id: String,
        repo_id: Option<String>,
    },
    /// 来源登录：查询仓库登录状态。
    CheckSourceAuth {
        plugin_id: String,
        repo_id: String,
    },
    /// 来源登录：退出仓库账号，仓库和缓存保留。
    ClearSourceAuth {
        plugin_id: String,
        repo_id: String,
    },
    /// 来源登录：取消扫码会话。
    CancelSourceAuth,
    /// 来源登录：检查扫码结果，成功后创建或更新仓库。
    PollSourceAuth {
        plugin_id: String,
    },
    /// 来源登录：排队选择缓存目录。取消时不改。
    ChooseSourceCache,
    /// 来源缓存目录对话框的结果。
    SetSourceCachePath(String),
    /// Eagle 导入页：排队选择 EagleLibrary 目录。取消或失败不改页面上的路径。
    ChooseEagleLibrary,
    /// 系统文件夹对话框交回的 EagleLibrary 目录。空白不写入。
    SetEagleLibraryPath(String),
    /// 用页面上已经选中的目录提交 Eagle 导入。没有路径时不调用协议。
    RunEagleImport(String),
    /// 来源登录流程里一步结束。
    SourceStepFinished {
        step: SourceStep,
        result: Result<serde_json::Value, String>,
    },
    /// 来源资源库建好了（或建失败）。
    SourceRepositoryCreated {
        name: String,
        result: Result<RepositorySummary, String>,
    },
    /// 来源资源库的后台同步结束。
    SourceRepositorySynced {
        repo_id: String,
        result: Result<(), String>,
    },
    /// 下载服务设置里的「刷新」：再读一次 `downloader.getRuntimeStatus`。
    RefreshDownloaderStatus,
    /// 下载服务运行状态回来了。
    DownloaderStatusLoaded(Result<serde_json::Value, String>),
    /// Office 转换设置里的「刷新」：再读一次 `officeConvert.getRuntimeStatus`。
    RefreshOfficeStatus,
    /// 资源库缓存清理的下拉框换了资源库。空字符串是「选择资源库」。
    SelectOfficeRepository(String),
    /// 「运行自检」：`officeConvert.runRuntimeSelfCheck`。
    RunOfficeSelfCheck,
    /// 「关闭守护进程」：`officeConvert.shutdownDaemon`。没在运行时不调用。
    ShutdownOfficeDaemon,
    /// 「清理缓存」：`officeConvert.clearPreviewCache`。没选资源库时不调用。
    ClearOfficeCache,
    /// Office 转换设置页的插件调用回来了。
    OfficeCallFinished {
        call: OfficeCall,
        result: Result<serde_json::Value, String>,
    },
}

/// 插件调用从哪来。登录结果和文件菜单结果不能混在一起。
#[derive(Clone, Debug, PartialEq)]
pub enum PluginCallOrigin {
    /// 来源登录流程里的一步。
    SourceAuth(SourceStep),
    FileMenu,
    /// 来源下载到本地：结果回 [`AdminMessage::DownloadFinished`]。
    Download(source_download::DownloadRun),
    /// API Playground 的插件调用。
    Playground,
    /// ASMR「抓取候选」：结果交回 ASMR 候选区，按这里记的仓库和素材认是哪个文件的。
    AsmrLookup {
        repo_id: String,
        asset_id: String,
    },
    /// 下载服务设置页的运行状态。结果回 [`AdminMessage::DownloaderStatusLoaded`]。
    DownloaderStatus,
    /// Office 转换设置页。结果回 [`AdminMessage::OfficeCallFinished`]。
    OfficeConvert(OfficeCall),
}

/// Office 转换设置页上的一次插件调用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfficeCall {
    /// `officeConvert.getRuntimeStatus`。
    Status,
    /// `officeConvert.runRuntimeSelfCheck`。
    SelfCheck,
    /// `officeConvert.shutdownDaemon`。
    Shutdown,
    /// `officeConvert.clearPreviewCache`。
    ClearCache,
}

pub use super::repo_operation::OperationProgress;

/// 拓展页左侧的一个工具页。内置的三个由 Nana 画，其它的画插件自带的界面。
#[derive(Clone, Debug, PartialEq)]
pub struct ToolPageEntry {
    pub id: String,
    pub label: String,
    pub plugin_id: String,
    pub plugin_name: String,
    pub description: String,
    pub native: bool,
}

#[derive(Clone, Debug)]
pub enum AdminEffect {
    LoadSettingsBundle,
    /// 读指定资源库的缓存占用。
    LoadCache {
        repo_id: String,
    },
    /// 读最近 200 条系统日志。每次切到日志面板都读。
    LoadLogs,
    /// 清空系统日志的持久化文件，结果回 [`AdminMessage::LogsCleared`]。
    ClearLogs,
    /// 读设置目录里的应用设置（主题、缓存上限、关闭行为）。打开设置页时读一次。
    LoadAppSettings,
    /// 读插件登记的播放器类型和自带的界面。插件列表换新以后读。
    LoadPlaylistPlayers,
    Install(String),
    DeletePlugin(String),
    SetEnabled {
        plugin_id: String,
        enabled: bool,
    },
    SetConfig {
        plugin_id: String,
        key: String,
        value: serde_json::Value,
    },
    DeleteConfig {
        plugin_id: String,
        key: String,
    },
    /// 一次改几个设置：`set` 写入，`remove` 恢复默认。
    UpdateConfig {
        plugin_id: String,
        set: BTreeMap<String, serde_json::Value>,
        remove: Vec<String>,
    },
    LoadConfig(String),
    OpenDataDirectory {
        plugin_id: String,
        name: String,
    },
    /// 取消排队或运行中的后台任务。结果由任务观察线程把状态改成取消中以后刷回弹层。
    CancelTask(String),
    LoadActions {
        repo_id: String,
    },
    RunAction {
        repo_id: String,
        action_id: String,
        paths: Vec<String>,
    },
    SetActionEnabled {
        repo_id: String,
        action_id: String,
        enabled: bool,
    },
    PersistCorners,
    /// 主题改动后立即写设置文件。
    SaveSettings,
    CopyText(String),
    RequestOpenDialog,
    RequestSaveDialog {
        content: String,
    },
    WriteFile {
        path: String,
        bytes: Vec<u8>,
    },
    /// 调用插件方法。来源登录可带仓库；文件动作带上当前仓库。
    CallPlugin {
        plugin_id: String,
        method: String,
        payload: serde_json::Value,
        repository_id: Option<String>,
        origin: PluginCallOrigin,
    },
    /// 建来源歌单对应的播放集（已经有就不建），再把目录加进去。
    CreateSourcePlaylist {
        repo_id: String,
        playlist_id: String,
        name: String,
        player_type_id: String,
        path: String,
    },
    /// 来源下载到其他资源库：调用插件（载荷里已经写好目标），把下载回来的文件导入目标资源库的 `parent_path`
    /// （没有这个文件夹时先在目标资源库下建）并同步它。插件、来源资源库和目标资源库都在 `run` 里，结果回
    /// [`AdminMessage::DownloadFinished`]。
    DownloadToRepository {
        run: source_download::DownloadRun,
        payload: serde_json::Value,
        parent_path: Option<String>,
    },
    /// 写系统日志（来源下载里失败的条目这类要留给「日志」页的记录），结果回 [`AdminMessage::LogsWritten`]。
    WriteLogs(Vec<SystemLogWriteRequest>),
    /// 来源登录成功后更新已有仓库的后端配置。
    UpdateBackendConfig {
        repo_id: String,
        backend_config: serde_json::Value,
        step: SourceStep,
    },
    /// 需要本地缓存的来源仓库写入缓存目录，并迁移旧缓存。
    ConfigureSourceCache {
        repo_id: String,
        path: String,
        step: SourceStep,
    },
    /// 跳过首次同步创建来源仓库。
    CreateSourceRepository {
        repo_id: String,
        name: String,
        path: String,
        backend_plugin_id: String,
        backend_config: serde_json::Value,
    },
    /// 后台同步来源仓库，完成后刷新仓库列表。
    SyncRepository {
        repo_id: String,
    },
    /// API Playground 发出的外部 HTTP 请求。
    HttpRequest(api::HttpRequest),
}

/// 文件导入工具页这次在等的导入：文件夹或 ZIP。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToolFileImport {
    Folder,
    Zip,
}

#[derive(Clone, Debug)]
pub struct AdminState {
    pub plugins: Vec<PluginManifest>,
    /// 启用插件自带的界面，插件列表换新以后在后台重装。
    pub(crate) plugin_uis: PluginUis,
    /// 最近一次要求装载界面的编号，更早的结果回来就丢掉。
    pub(crate) plugin_uis_request: u64,
    pub keyword: String,
    pub pending_delete: Option<String>,
    pub active_settings_plugin_id: Option<String>,
    pub config_snapshots: BTreeMap<String, PluginConfigSnapshot>,
    pub json_drafts: BTreeMap<String, BTreeMap<String, String>>,
    /// 单行字段的未提交草稿。快照更新后清掉。
    pub field_drafts: BTreeMap<String, BTreeMap<String, String>>,
    pub action_message: String,
    pub action_error: String,
    /// 设置页数据读取失败的原因。
    pub load_error: String,
    pub hook_executions: Vec<PluginHookExecutionRecord>,
    pub managing: bool,
    pub loading_settings: bool,
    pending_notice: Option<String>,
    pending_failure: Option<String>,
    /// 插件「打开目录」查到了目录、等宿主打开：(目录, 插件名)。打开的结果由 `settle_directory_open` 写上。
    pending_directory: Option<(String, String)>,
    /// 应用设置在内存和设置文件之间的同步：保存一次只写一个，晚到的读写结果不盖掉刚改的值。
    pub(crate) settings_sync: crate::settings::SettingsSync,
    /// 来源认证页的会话、缓存目录和提示。换插件或收起设置时重置。
    pub source_auth: SourceAuthState,
    /// 下载服务设置页的 aria2 运行状态。收起设置或换插件时清空。
    pub(crate) downloader: downloader::DownloaderRuntime,
    /// Office 转换设置页的运行状态、自检和缓存清理。收起设置或换插件时清空。
    pub(crate) office: office::OfficeRuntime,
    /// 最近一次仓库列表的完整摘要。来源认证页要读登录状态和本地缓存路径。
    pub repository_summaries: Vec<RepositorySummary>,
    pub logs: Vec<SystemLogRecord>,
    /// 在读历史日志。
    pub logs_loading: bool,
    /// 在清空系统日志：「清空日志」禁用并换成加载图标。
    pub logs_clearing: bool,
    pub log_levels: Vec<String>,
    pub log_kinds: Vec<String>,
    pub log_plugin_id: String,
    pub log_repo_id: String,
    pub log_search: String,
    pub log_paused: bool,
    pub log_would_scroll: bool,
    log_signature: String,
    /// 展开了上下文的日志。
    pub log_context_open: std::collections::BTreeSet<String>,
    pub popover_open: bool,
    /// 开着的「选择目标资源库」：等着的下载和候选。
    pub(crate) download_target: Option<source_target::TargetPick>,
    pub actions: Vec<RepositoryAction>,
    pub active_action_id: Option<String>,
    pub actions_loading: bool,
    pub actions_running: bool,
    pub actions_error: String,
    actions_repo_id: Option<String>,
    pub tool_pages: Vec<ToolPageEntry>,
    pub active_tool_page_id: Option<String>,
    /// Eagle 导入页选中的 EagleLibrary 目录。空字符串表示还没选，页面显示「尚未选择」。
    pub eagle_library_path: String,
    /// 最近一次 Eagle 导入响应里真有文件数、目录数和警告时的结果。没有返回、失败或缺字段时不画结果卡。
    pub eagle_import: Option<super::files::EagleImportReport>,
    /// 工具页这次 Eagle 导入还没回来。复制按钮在这期间写「处理中...」。
    pub eagle_importing: bool,
    /// 这次提交真正交给协议的目标目录。空表示根目录或没有路径，成功时不写完成提示。
    eagle_pending_directory: String,
    /// 这次提交的模式，`copy` 或 `move`。
    eagle_pending_mode: String,
    /// 导入成功且有真实目标目录时的提示。失败、取消、没路径时为空。
    pub eagle_notice: String,
    /// 文件导入工具页点了按钮、系统选择器还没交回路径。
    file_import_armed: Option<ToolFileImport>,
    /// 文件导入工具页这次导入已经提交、协议还没回来。
    file_import_busy: Option<ToolFileImport>,
    /// 文件导入工具页的完成提示。失败、取消和不是从这一页开始的导入为空。
    file_import_notice: String,
    pub api: api::ApiState,
    pub corner_style: String,
    pub corner_radius: f64,
    pub external: Option<ExternalApiConnectionStatus>,
    pub external_message: String,
    pub external_error: String,
    pub cache: Option<CacheSnapshot>,
    pub api_design: Option<ApiDesignSnapshot>,
    pub backends: Vec<support::BackendCount>,
    effects: Vec<AdminEffect>,
}

impl Default for AdminState {
    fn default() -> Self {
        Self {
            plugins: Vec::new(),
            plugin_uis: PluginUis::default(),
            plugin_uis_request: 0,
            keyword: String::new(),
            pending_delete: None,
            active_settings_plugin_id: None,
            config_snapshots: BTreeMap::new(),
            json_drafts: BTreeMap::new(),
            field_drafts: BTreeMap::new(),
            action_message: String::new(),
            action_error: String::new(),
            load_error: String::new(),
            hook_executions: Vec::new(),
            managing: false,
            loading_settings: false,
            pending_notice: None,
            pending_failure: None,
            pending_directory: None,
            settings_sync: crate::settings::SettingsSync::default(),
            source_auth: SourceAuthState::default(),
            downloader: downloader::DownloaderRuntime::default(),
            office: office::OfficeRuntime::default(),
            repository_summaries: Vec::new(),
            logs: Vec::new(),
            logs_loading: false,
            logs_clearing: false,
            log_levels: Vec::new(),
            log_kinds: Vec::new(),
            log_plugin_id: String::new(),
            log_repo_id: String::new(),
            log_search: String::new(),
            log_paused: false,
            log_would_scroll: false,
            log_signature: String::new(),
            log_context_open: std::collections::BTreeSet::new(),
            popover_open: false,
            download_target: None,
            actions: Vec::new(),
            active_action_id: None,
            actions_loading: false,
            actions_running: false,
            actions_error: String::new(),
            actions_repo_id: None,
            tool_pages: Vec::new(),
            active_tool_page_id: None,
            eagle_library_path: String::new(),
            eagle_import: None,
            eagle_importing: false,
            eagle_pending_directory: String::new(),
            eagle_pending_mode: String::new(),
            eagle_notice: String::new(),
            file_import_armed: None,
            file_import_busy: None,
            file_import_notice: String::new(),
            api: api::ApiState::default(),
            corner_style: support::default_corner_style().into(),
            corner_radius: support::DEFAULT_CORNER_RADIUS,
            external: None,
            external_message: String::new(),
            external_error: String::new(),
            cache: None,
            api_design: None,
            backends: Vec::new(),
            effects: Vec::new(),
        }
    }
}

impl AdminState {
    pub fn take_effects(&mut self) -> Vec<AdminEffect> {
        std::mem::take(&mut self.effects)
    }

    /// 排一个副作用。只给本模块和来源认证流程用。
    pub(crate) fn push_effect(&mut self, effect: AdminEffect) {
        self.effects.push(effect);
    }

    /// 缺文件时用平台默认圆角，不立刻写回。
    pub fn load_default_file(&mut self) {
        let (style, radius) = support::read_corners(&support::corners_path());
        self.corner_style = style;
        self.corner_radius = radius;
    }

    pub fn load_corners_file(&mut self, path: &std::path::Path) {
        let (style, radius) = support::read_corners(path);
        self.corner_style = style;
        self.corner_radius = radius;
    }

    pub(crate) fn save_corners_file(&self) {
        support::write_corners(
            &support::corners_path(),
            &self.corner_style,
            self.corner_radius,
        );
    }

    fn reset_action(&mut self) {
        self.action_message.clear();
        self.action_error.clear();
    }

    fn remember_outcome(&mut self, success: &str, failure: &str) {
        self.pending_notice = Some(success.into());
        self.pending_failure = Some(failure.into());
    }

    fn apply_success(&mut self) {
        if let Some(notice) = self.pending_notice.take() {
            self.action_message = notice;
        }
        self.pending_failure = None;
    }

    /// 写失败文案。先用全局错误，空了才用这一步的兜底文案。
    fn apply_failure(&mut self, error: &str) {
        self.pending_notice = None;
        let fallback = self.pending_failure.take().unwrap_or_default();
        self.action_error = if error.is_empty() {
            fallback
        } else {
            error.to_string()
        };
    }

    pub fn note_backends(&mut self, repositories: &[RepositorySummary]) {
        self.backends = support::backend_counts(repositories);
        self.repository_summaries = repositories.to_vec();
    }

    pub fn queue_actions(&mut self, repo_id: Option<String>) {
        let Some(repo_id) = repo_id.filter(|id| !id.trim().is_empty()) else {
            self.actions.clear();
            self.active_action_id = None;
            self.actions_loading = false;
            self.actions_repo_id = None;
            return;
        };
        self.actions_loading = true;
        self.actions_error.clear();
        self.actions_repo_id = Some(repo_id.clone());
        self.effects.push(AdminEffect::LoadActions { repo_id });
    }

    pub fn begin_settings_load(&mut self) {
        self.loading_settings = true;
        self.effects.push(AdminEffect::LoadSettingsBundle);
    }

    /// 换上新的插件列表，并按清单里的工具页声明重排拓展页工具。
    fn store_plugins(&mut self, plugins: Vec<PluginManifest>) {
        self.plugins = plugins;
        let pages = support::tool_pages_from_plugins(&self.plugins);
        self.active_tool_page_id =
            support::apply_tool_page_selection(&pages, self.active_tool_page_id.as_deref());
        self.tool_pages = pages;
    }

    fn sync_json_drafts(&mut self, plugin_id: &str) {
        let Some(plugin) = self
            .plugins
            .iter()
            .find(|plugin| plugin.plugin_id == plugin_id)
            .cloned()
        else {
            return;
        };
        let Some(snapshot) = self.config_snapshots.get(plugin_id) else {
            return;
        };
        let mut drafts = self.json_drafts.remove(plugin_id).unwrap_or_default();
        for field in support::settings_fields(&plugin) {
            if field.field_type != "json" {
                continue;
            }
            let value = snapshot
                .values
                .get(&field.key)
                .cloned()
                .or(field.default_value);
            drafts.insert(
                field.key,
                value
                    .map(|item| support::json_draft_text(&item))
                    .unwrap_or_default(),
            );
        }
        self.json_drafts.insert(plugin_id.to_string(), drafts);
        self.field_drafts.remove(plugin_id);
    }

    fn note_log_scroll(&mut self) {
        let signature = self
            .filtered_logs()
            .iter()
            .map(|record| record.id.clone())
            .collect::<Vec<_>>()
            .join("|");
        if !signature.is_empty() && signature != self.log_signature {
            self.log_would_scroll = !self.log_paused;
        }
        self.log_signature = signature;
    }

    /// 按 id 合并一条实时日志，时间再 id 降序，最多保留 500 条。
    pub(super) fn merge_log(&mut self, record: SystemLogRecord) {
        if let Some(slot) = self.logs.iter_mut().find(|item| item.id == record.id) {
            *slot = record;
        } else {
            self.logs.push(record);
        }
        sort_logs(&mut self.logs);
        self.logs.truncate(500);
        self.note_log_scroll();
    }

    /// 切到日志面板：读最近 200 条历史日志。
    pub(super) fn begin_logs_load(&mut self) {
        self.logs_loading = true;
        self.effects.push(AdminEffect::LoadLogs);
    }

    /// 历史日志读回：整份换掉，按时间再 id 降序。
    pub(super) fn replace_logs(&mut self, mut records: Vec<SystemLogRecord>) {
        sort_logs(&mut records);
        self.logs = records;
        self.note_log_scroll();
    }

    pub fn filtered_logs(&self) -> Vec<SystemLogRecord> {
        support::filtered_logs(
            &self.logs,
            &self.log_levels,
            &self.log_kinds,
            &self.log_plugin_id,
            &self.log_repo_id,
            &self.log_search,
        )
    }

    pub fn grouped_plugins(&self) -> Vec<(String, Vec<String>)> {
        support::grouped_plugin_ids(&self.plugins, &self.keyword, &self.hook_executions)
    }
}

/// 日志按时间再 id 降序。
fn sort_logs(records: &mut [SystemLogRecord]) {
    records.sort_by(|left, right| {
        right
            .timestamp
            .cmp(&left.timestamp)
            .then_with(|| right.id.cmp(&left.id))
    });
}

impl ShellViewModel {
    /// 日志面板在追踪模式下让日志列表跟随末尾：新记录进来滚到底，暂停后停在原位。
    /// 日志列表定高，跟随才有效果；不定高的列表不会出现滚动。
    pub(super) fn admin_logs_follow_end(&self) -> bool {
        self.admin_workspace_visible(WorkspacePanel::Logs)
            && self.admin.log_would_scroll
            && !self.admin.log_paused
    }

    /// 首页的日志、拓展和动作面板在显示：启动完成、不在设置页，主区有仓库或者还没有资源库（这几个面板
    /// 不要求仓库；资源库丢失时主区是缺失页）。和主区路由（`RouteKey::of`）同一口径。
    pub(super) fn admin_workspace_visible(&self, panel: WorkspacePanel) -> bool {
        self.workspace.startup.status == super::StartupStatus::Ready
            && !matches!(
                self.page,
                super::ShellPage::Settings | super::ShellPage::SettingsError
            )
            && matches!(
                self.workspace.main_region(),
                super::MainRegion::HasRepository | super::MainRegion::EmptyRepository
            )
            && self.workspace.panel == panel
    }

    /// 任务弹层的行：仓库操作加运行中的任务，按更新时间降序。侧栏「任务」的计数也是这些行的个数，
    /// 仓库操作只有一个槽位，见 `repo_operation.rs`。
    pub(crate) fn task_rows(&self) -> Vec<support::PopoverRow> {
        support::popover_rows(&self.task_progress, self.operation.shown())
    }

    pub(crate) fn set_audio_preference(&mut self, plugin_id: Option<String>) {
        let plugin_id = plugin_id.and_then(|value| {
            let value = value.trim().to_string();
            (!value.is_empty()).then_some(value)
        });
        self.reduce(ShellMessage::Player(PlayerMessage::SetPreference {
            capability_id: super::player::AUDIO_CAPABILITY.into(),
            plugin_id,
        }));
    }
}
