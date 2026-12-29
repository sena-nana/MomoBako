//! 文件浏览与变更状态（文件表面的 ViewModel）。
//!
//! 管目录读取、选择、文件变更、复制目标和硬链接候选确认。这里放列表行、对话框、服务请求、消息和状态本身，
//! 归约按功能分在子模块：
//! - `shell/files/reduce.rs`：壳层入口、消息分派和 Escape 分层；
//! - `shell/files/browse.rs`：读目录、分页和静默重读；
//! - `shell/files/selection.rs`：单击、双击、右键和框选的选择规则；
//! - `shell/files/batch.rs`：多选时批量改标签和评分；
//! - `shell/files/navigate.rs`：键盘移动选择、全选、取消选择和要先确认的删除；
//! - `shell/files/mutation.rs`：变更守卫、对话框提交和变更结果；
//! - `shell/files/hardlink.rs`：硬链接候选的读取、确认和跳过；
//! - `shell/files/thumbnail.rs`：缩略图的空闲预取、尺寸写回和自定义缩略图；
//! - `shell/files/covers.rs`：搜索结果行的封面；
//! - `shell/files/ensure.rs`：浏览时逐条请后端生成还没有的缩略图；
//! - `shell/files/virtual_prefetch.rs`：来源目录还有下一页时，空闲后再读下一页，只生成缩略图、不画进列表；
//! - `shell/files/display.rs`：素材展示方式和它的持久化；
//! - `shell/files/whole_folder.rs`：代表整个文件夹的条目按文件夹移动、改名和删除，以及改回普通文件夹；
//! - `shell/files/sort.rs`：排序字段、方向和换排序以后的重读；
//! - `shell/files/operation.rs`：任务弹层「仓库操作」行上属于文件表面的部分。
//!
//! 框选手势、修饰键、系统对话框、拖放手势和缩略图解码不在这里完成。

use crate::backend::services::repository::{
    AssetGroup, AssetSummary, EagleLibraryImportSummary, ExpectedEntry, FileBrowserEntry,
    FileBrowserSnapshot, FileTreeNode, LinkChangePreviewRequest, OperationRequest, WorkFolder,
};

use super::repo_operation::OperationRequests;
use super::workspace::{LibraryCategory, WorkspacePanel};

pub(super) mod batch;
mod browse;
pub(in crate::shell) mod content;
mod covers;
mod display;
mod ensure;
mod grouping;
mod hardlink;
mod held;
mod kind_view;
mod library_rows;
mod manual_group;
mod menu_branch;
mod mutation;
mod navigate;
mod operation;
pub(super) mod organize;
mod reduce;
pub(super) mod rename_batch;
pub(super) mod replaced;
mod row_list;
mod selection;
mod sort;
pub(super) mod source_edit;
mod thumbnail;
mod virtual_prefetch;
mod whole_folder;

pub(crate) mod local_time;

use browse::{BrowsePending, ImportFollowup};
use operation::FilesOperation;

pub use batch::{BatchChange, BatchMessage, BatchOutcome};
pub(super) use batch::{NotePlace, undone, write_batch, write_fields};
#[cfg(test)]
pub(super) use content::tests as content_tests;
pub use content::{ContentPage, RowContent, VirtualQuery};
pub use display::{DisplayMode, ThumbnailScale, display_mode_path};
pub use ensure::EnsuredThumbnail;
pub(in crate::shell) use grouping::{Folded, fold};
pub use hardlink::HardlinkPrompt;
pub(crate) use hardlink::hardlink_label;
pub(in crate::shell) use kind_view::progress;
pub(super) use library_rows::LibraryRows;
pub(in crate::shell) use manual_group::{GroupOffer, is_manual_key};
pub use menu_branch::BranchSource;
pub(crate) use menu_branch::MenuBranch;
pub(super) use navigate::next_slot;
pub use navigate::{MoveStep, NavigationKey};
pub(super) use operation::{FileOperation, ReadProgress};
pub use organize::{OrganizeEffect, OrganizeMessage};
pub use reduce::FilesLayer;
pub(super) use reduce::{follow_selection, leave_preview, note_detail, note_saved, reduce};
pub use rename_batch::{RenameMessage, RenameOutcome};
pub(super) use row_list::{ListedVersion, RowList};
pub use sort::{FileSort, SortField};

/// 列表行。合并键是 `kind:path`，避免同名文件和文件夹互相覆盖。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FileRow {
    pub path: String,
    pub name: String,
    pub kind: String,
    /// 素材类型（`contributes.libraryKind.id`）。文件夹和认不出的文件没有。
    pub asset_kind: Option<String>,
    /// 成组素材的归属：专辑、系列这些。同组成员的 `key` 相同。
    pub asset_group: Option<AssetGroup>,
    /// 这一条代表的整个文件夹。`path` 是里面的主文件，移动、改名和删除用文件夹的路径。
    pub work_folder: Option<WorkFolder>,
    pub asset_id: Option<String>,
    pub is_virtual: bool,
    /// 来源条目已经落在本机的文件。打开和定位优先用它，不拼仓库根。
    pub local_absolute_path: Option<String>,
    pub thumbnail_path: Option<String>,
    pub hardlink_state: Option<String>,
    pub extension: Option<String>,
    /// 元数据或解码后的原始宽高。卡片排版不直接用它：文件夹保持正方形，文件要等缩略图画出来
    /// （`texture_ready`）才用解码出的尺寸，见 `shell/files_view/cards.rs`。
    pub pixel_width: u32,
    pub pixel_height: u32,
    /// 宿主已经为这条缩略图登记了纹理（或者这一帧就登记）。宿主卸掉纹理时回到假，卡片画类型图标。
    pub texture_ready: bool,
    /// 元数据色板，最多五枚 `#RRGGBB`。
    pub palette: Vec<String>,
    /// 字节数；没有时为 0。
    pub size_bytes: i64,
    /// 列表里的大小文案。空字符串表示目录没有单独的大小。
    pub size_label: String,
    /// 修改时间原文。空字符串在详情里写成「未记录」。
    pub modified_at: String,
    pub tags: Vec<String>,
    /// 这条还出现在哪些目录（含自身路径）。元数据「多归属位置」读这一份：
    /// 继续加载会换掉上一页目录快照，智能文件夹结果也不在那一页里。
    pub alias_paths: Vec<String>,
    pub thumbnail_custom: bool,
    pub provider_id: Option<String>,
    /// 条目在来源里的标识（单曲是歌曲标识，歌单目录是歌单标识）。来源载荷和元数据里没有条目自己那一种标识时，
    /// 来源条目动作退回用它（`entry_actions::source_number`）。
    pub provider_item_id: Option<String>,
    pub source_payload: Option<serde_json::Value>,
    pub metadata: std::collections::BTreeMap<String, serde_json::Value>,
    /// 从 Eagle 迁来的带密码文件夹的提示。空字符串表示没有保护。
    pub protected_tip: String,
    /// 查询结果里的行内容是后取的，见 `files/content.rs`；别处的一直是读全的。
    pub content: RowContent,
}

/// 右键菜单锚点。坐标来自次级按键。
#[derive(Clone, Debug)]
pub(super) struct EntryMenu {
    pub path: String,
    pub x: f32,
    pub y: f32,
}

/// 带密码的文件夹写什么提示。没有保护时是空的，有保护却没写提示时用默认的一句。
fn protected_tip(entry: &FileBrowserEntry) -> String {
    entry
        .folder_metadata
        .as_ref()
        .filter(|folder| folder.protected)
        .map(|folder| {
            folder
                .password_tip
                .clone()
                .filter(|tip| !tip.trim().is_empty())
                .unwrap_or_else(|| "Eagle 迁移提示".into())
        })
        .unwrap_or_default()
}

impl FileRow {
    pub fn from_entry(entry: &FileBrowserEntry) -> Self {
        let stated = (
            metadata_u32(&entry.metadata, "width"),
            metadata_u32(&entry.metadata, "height"),
        );
        let (pixel_width, pixel_height) = if stated.0 > 0 && stated.1 > 0 {
            stated
        } else {
            entry.thumbnail_size.unwrap_or(stated)
        };
        Self {
            path: entry.path.clone(),
            name: entry.name.clone(),
            kind: entry.kind.clone(),
            asset_kind: entry.asset_kind.clone(),
            asset_group: entry.asset_group.clone(),
            work_folder: entry.work_folder.clone(),
            asset_id: entry.asset_id.clone(),
            is_virtual: entry.is_virtual,
            local_absolute_path: entry.local_absolute_path.clone(),
            thumbnail_path: entry.thumbnail_path.clone(),
            hardlink_state: entry.hardlink_state.clone(),
            extension: entry.extension.clone(),
            pixel_width,
            pixel_height,
            texture_ready: false,
            palette: super::palette::from_metadata_map(&entry.metadata),
            size_bytes: entry.size_bytes.unwrap_or(0),
            size_label: entry.size_label.clone().unwrap_or_default(),
            modified_at: entry.modified_at.clone().unwrap_or_default(),
            tags: entry.tags.clone(),
            alias_paths: entry.alias_paths.clone(),
            thumbnail_custom: entry.thumbnail_custom,
            provider_id: entry.provider_id.clone(),
            provider_item_id: entry.provider_item_id.clone(),
            source_payload: entry.source_payload.clone(),
            metadata: entry.metadata.clone(),
            protected_tip: protected_tip(entry),
            content: RowContent::Ready,
        }
    }

    /// 分类视图的一行来自仓库摘要。摘要里没有元数据，色板和尺寸等详情读回再补。
    pub(super) fn from_asset(asset: &AssetSummary) -> Self {
        let extension = {
            let extension = asset.extension.trim();
            (!extension.is_empty()).then(|| extension.to_ascii_lowercase())
        };
        Self::from_entry(&FileBrowserEntry {
            work_folder: asset.work_folder.clone(),
            thumbnail_size: None,
            asset_kind: None,
            asset_group: None,
            path: asset.path.clone(),
            name: asset.filename.clone(),
            kind: "file".into(),
            extension,
            size_bytes: Some(asset.size_bytes),
            size_label: Some(asset.size_label.clone()),
            modified_at: Some(asset.modified_at.clone()),
            asset_id: Some(asset.asset_id.clone()),
            status: Some(asset.status.clone()),
            thumbnail_path: asset.thumbnail_path.clone(),
            thumbnail_custom: false,
            hardlink_group_id: asset.hardlink_group_id.clone(),
            hardlink_state: asset.hardlink_state.clone(),
            tags: asset.tags.clone(),
            alias_paths: vec![asset.path.clone()],
            folder_metadata: None,
            // 段落布局按它分段；摘要里没有别的元数据。
            metadata: asset
                .added_to_library_at
                .iter()
                .map(|at| ("addedToLibraryAt".to_string(), at.clone().into()))
                .collect(),
            is_virtual: asset.is_virtual,
            provider_id: asset.provider_id.clone(),
            provider_item_id: asset.provider_item_id.clone(),
            source_payload: asset.source_payload.clone(),
            local_absolute_path: asset.local_absolute_path.clone(),
        })
    }

    pub fn key(&self) -> String {
        format!("{}:{}", self.kind, self.path)
    }

    /// 显示标题：文件去掉末尾的扩展名（不分大小写），目录保留原名。
    /// 压缩包里的写全名，什么格式都有，一眼看得出来；代表整个文件夹的写文件夹的名字。
    pub fn display_title(&self) -> String {
        if self.work_folder.is_some() || super::archive_page::is_inside(&self.path) {
            return self.name.clone();
        }
        entry_display_title(&self.kind, &self.name, self.extension.as_deref())
    }
}

/// 页头和列表共用的标题。
///
/// 目录保留原名。文件只在名称以条目扩展名结尾时去掉这一段，扩展名空着时不从文件名里猜。
pub(crate) fn entry_display_title(kind: &str, name: &str, extension: Option<&str>) -> String {
    let name = name.trim();
    if kind == "directory" {
        return name.to_string();
    }
    let Some(extension) = extension.map(str::trim).filter(|ext| !ext.is_empty()) else {
        return name.to_string();
    };
    let suffix = format!(".{}", extension.to_lowercase());
    if name.to_lowercase().ends_with(&suffix) && name.len() >= suffix.len() {
        name[..name.len() - suffix.len()].to_string()
    } else {
        name.to_string()
    }
}

fn metadata_u32(
    metadata: &std::collections::BTreeMap<String, serde_json::Value>,
    key: &str,
) -> u32 {
    match metadata.get(key) {
        Some(serde_json::Value::Number(number)) => {
            number.as_u64().unwrap_or(0).min(u32::MAX as u64) as u32
        }
        Some(serde_json::Value::String(text)) => text.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

/// 点击行时的选择方式，由点下去时按着的修饰键决定（`input::HeldModifiers`）。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SelectionMode {
    #[default]
    Replace,
    Toggle,
    Range,
}

/// 文件表面的对话框。删除不弹框，回收站和普通删除只用请求里的 mode 区分。
/// 新建文件夹走侧栏文件夹对话框，移动走拖放，都不在这里。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FileDialog {
    #[default]
    Closed,
    /// 在当前目录建空文件。
    CreateFile,
    Rename,
    /// 多选时按模板改名。
    RenameBatch,
    /// 按模板整理。
    Organize,
    /// 整理没做完要问、做完了要说。
    OrganizePlan,
    Copy,
    /// 移到别的文件夹，路径的写法和复制一样。
    Move,
    /// 从压缩包里取出来放在哪，写法同上。
    TakeTo,
    Import,
    ImportArchive,
    ImportEagle,
    Hardlink,
}

/// 当前仓库和面板决定哪些变更允许发生。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileContext {
    pub repo_id: Option<String>,
    pub writable: bool,
    pub missing: bool,
    pub trash: bool,
    pub smart_folder: bool,
    pub category_virtual: bool,
    /// 目录列表能按字段排。来源插件自己分页的资源库按来源顺序给，不能排。
    pub sortable: bool,
}

impl FileContext {
    pub(crate) fn from_model(model: &super::ShellViewModel) -> Self {
        let repository = model.workspace.active_repository();
        Self {
            repo_id: model.workspace.active_repo_id.clone(),
            // 压缩包里的东西不能改，只能取出来。
            writable: super::archive_page::inside(model).is_none()
                && repository
                    .is_some_and(|item| repository_is_writable(&item.status, &item.capabilities)),
            missing: model.navigation_locked(),
            trash: model.workspace.panel == WorkspacePanel::Trash,
            smart_folder: model.workspace.panel == WorkspacePanel::SmartFolder,
            category_virtual: model.workspace.panel == WorkspacePanel::Files
                && model.workspace.library_category != LibraryCategory::All,
            sortable: repository.is_some_and(|item| {
                item.capabilities
                    .iter()
                    .any(|capability| capability == "localRootPath")
            }),
        }
    }

    pub(super) fn is_virtual(&self) -> bool {
        self.smart_folder || self.category_virtual
    }
}

/// 仓库可写：状态不是 missing，且能力里有 `write`。
pub fn repository_is_writable(status: &str, capabilities: &[String]) -> bool {
    status != "missing" && capabilities.iter().any(|capability| capability == "write")
}

/// 警告行：类型和说明。说明依次取原因、素材 id、来源 id，都没有时写细节 JSON。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EagleImportWarning {
    pub kind: String,
    pub text: String,
}

/// Eagle 导入结果卡：九项计数来自导入摘要；警告最多列前 20 条，条数是全部警告数。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EagleImportReport {
    pub summary: EagleLibraryImportSummary,
    pub warning_count: usize,
    pub warnings: Vec<EagleImportWarning>,
}

/// 归约后交给宿主的服务请求。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FilesEffect {
    /// 改来源以前看会改成什么样。
    PreviewSource {
        request: LinkChangePreviewRequest,
        ask: u64,
    },
    Browse {
        repo_id: String,
        path: String,
        trash: bool,
        offset: usize,
        limit: usize,
        append: bool,
    },
    CreateDirectory {
        repo_id: String,
        parent: Option<String>,
        name: String,
    },
    CreateFile {
        repo_id: String,
        parent: Option<String>,
        name: String,
    },
    Rename {
        repo_id: String,
        path: String,
        new_name: String,
        expected: Vec<ExpectedEntry>,
    },
    /// 路径和新名字。
    RenameBatch {
        repo_id: String,
        items: Vec<(String, String)>,
        expected: Vec<ExpectedEntry>,
    },
    /// 撤销或重做一件事。`moves_files` 是会不会动到文件，只改元数据的不用播放器放开。
    ApplyOperation {
        request: OperationRequest,
        moves_files: bool,
    },
    Organize(OrganizeEffect),
    Copy {
        repo_id: String,
        sources: Vec<String>,
        parent: Option<String>,
        expected: Vec<ExpectedEntry>,
    },
    Move {
        repo_id: String,
        sources: Vec<String>,
        parent: String,
        expected: Vec<ExpectedEntry>,
    },
    ImportEagle {
        repo_id: String,
        parent: Option<String>,
        library_path: String,
        mode: String,
    },
    Delete {
        repo_id: String,
        paths: Vec<String>,
        mode: Option<String>,
        expected: Vec<ExpectedEntry>,
    },
    MutateTrash {
        repo_id: String,
        action: String,
        paths: Vec<String>,
    },
    /// 复制以后读候选。`epoch` 是请求时候选列表的版本，结果按它认过期（见 `shell/files/hardlink.rs`）。
    LoadHardlinks {
        repo_id: String,
        epoch: u64,
    },
    /// 结构更新静默重读候选。不打开对话框，失败不写入页面错误。
    RefreshHardlinks {
        repo_id: String,
        epoch: u64,
    },
    /// 启动和换仓库后在后台查一次候选，确认以后也用它重读。失败只记日志。
    CheckHardlinks {
        repo_id: String,
        epoch: u64,
    },
    ConfirmHardlink {
        repo_id: String,
        candidate_id: String,
    },
    LoadAsset {
        repo_id: String,
        asset_id: String,
    },
    /// 按编号读查询结果里条目的内容，见 `shell/files/content.rs`。
    LoadContent {
        repo_id: String,
        folder: String,
        asset_ids: Vec<String>,
    },
    /// 给一批素材加减标签或设评分。
    BatchMetadata {
        repo_id: String,
        asset_ids: Vec<String>,
        change: BatchChange,
    },
    PersistDisplayMode,
    /// 读取目录里还没解码的缩略图文件。
    DecodeThumbnails {
        paths: Vec<String>,
    },
    /// 浏览时给还没有缩略图的条目要一张。
    /// `source_url` 为空是本地文件的 `ensure`；有值是来源封面的 `save + sourceUrl`，地址必须是条目上的真实 http(s)。
    /// 一次只有一条在途，结果回来再排下一条（`shell/files/ensure.rs`）。
    EnsureThumbnail {
        repo_id: String,
        path: String,
        source_url: Option<String>,
    },
    /// 来源目录还有下一页时，空闲后再读这一页，只为生成缩略图，不画进列表。
    PrefetchVirtualPage {
        repo_id: String,
        path: String,
        trash: bool,
        offset: usize,
        limit: usize,
    },
    /// 作品信息或候选上的「保存封面」：`thumbnails:ensure` 的 `save + sourceUrl`。
    /// 地址是条目或候选上已有的 http(s)，不走浏览队列，免得和逐条生成抢在途标记。
    SaveCover {
        repo_id: String,
        path: String,
        source_url: String,
        /// 用户自己粘贴的地址，不是元数据、来源或候选带来的。
        pasted: bool,
    },
    /// 保存、清除或刷新一条自定义缩略图。字节只在剪贴板 data URL 时带上。
    MutateThumbnail {
        repo_id: String,
        path: String,
        kind: String,
        action: String,
        source_path: Option<String>,
        image_bytes: Option<Vec<u8>>,
    },
    /// 写入系统剪贴板，例如元数据里的来源链接。
    CopyText(String),
}

/// 复制、移动、删除协议 JSON 里的文件夹树。
///
/// `current_path` 用来认出分类视图路径对不上。没有 `tree` 时不构造。
#[derive(Clone, Debug)]
pub struct ProtocolFolderTree {
    pub repo_id: String,
    pub current_path: String,
    /// 快照是回收站时为真，用来和在途读取对上。
    pub trash: bool,
    pub nodes: Vec<FileTreeNode>,
}

/// 文件表面消息。壳层只保留一个 `ShellMessage::Files`。
#[derive(Clone, Debug)]
pub enum FilesMessage {
    SetDisplayMode(DisplayMode),
    /// 换缩略图大小。
    SetThumbnailScale(ThumbnailScale),
    /// 换文件列表的排序。
    SetSort(FileSort),
    /// 重读库类型视图没读出来的内容。
    RetryLibraryView,
    /// 单击一行。选择方式按点下去时的修饰键：Shift 范围、Ctrl / Meta 切换，否则替换。
    ActivateRow(String),
    /// 键盘移动选择，移到的那一行露出来并聚焦。
    MoveSelection(MoveStep),
    SelectAll,
    ClearSelection,
    /// 状态条和 Delete 键的删除：回收站里的彻底删除第一次只等确认。
    RequestDelete,
    /// 从卡片上给这一个文件加标签：选中它，详情里打开标签菜单。
    TagEntry(String),
    /// 从卡片上直接播放；一组时依次放组里的。
    PlayEntry(String),
    /// 多选时的批量编辑。
    Batch(BatchMessage),
    /// 改选中几项的来源网址，见 `source_edit.rs`。
    SourceEdit(source_edit::SourceEditMessage),
    /// 批量重命名，见 `shell/files/rename_batch.rs`。
    RenameBatch(RenameMessage),
    /// 按模板整理，见 `shell/files/organize.rs`。
    Organize(OrganizeMessage),
    /// 显示或隐藏右侧详情。
    ToggleDetail,
    /// 双击：目录进入，文件打开预览。
    OpenRow(String),
    /// 预览页「返回」。只收起预览，不重读目录。
    ExitPreview,
    OpenEntryMenu {
        path: String,
        x: f32,
        y: f32,
    },
    CloseEntryMenu,
    /// 指针或键盘焦点进出了右键菜单里的分组（含它的子菜单），子菜单跟着展开或收起。
    MenuBranchChanged {
        branch: String,
        source: BranchSource,
        inside: bool,
    },
    /// 需要二次确认的菜单项第一次被点：只变成待确认，菜单不关。
    ArmMenuConfirm(String),
    /// 列表区内容宽度变了。瀑布流按新宽度重新分列。
    ListResized(f32),
    /// 选一个类型视图（「插件/界面」的编号）。
    SetView(String),
    /// 打开或关上标签菜单。
    ToggleTagMenu,
    /// 标签菜单开了或关了（框架发的 `PopoverToggled`）。
    TagMenuToggled(bool),
    /// 标签菜单里新建标签的输入。
    SetTagDraft(String),
    /// 复制一段文字到系统剪贴板。
    CopyText(String),
    /// 把输入的新标签加进草稿。
    SubmitTagDraft(String),
    /// 「刷新缩略图」：请后端按源文件重新生成这一条的缩略图。
    RefreshThumbnail(String),
    OpenPath(String),
    LoadMore,
    OpenDialog(FileDialog),
    OpenEagle(String),
    /// 导入菜单开了或关了（框架发的 `PopoverToggled`）。
    ImportMenuToggled(bool),
    ToggleEagleImport,
    /// 在当前目录里新建文件夹：打开侧栏的文件夹对话框。
    CreateFolderHere,
    DraftChanged(String),
    CloseDialog,
    SubmitDialog,
    DeleteSelected,
    RestoreSelected,
    RestoreAll,
    EmptyTrash,
    SkipHardlink,
    ConfirmHardlink,
    /// 新建、重命名和回收站变更的结果。`repo_id` 是提交时的资源库，换了资源库就丢掉。
    MutationSnapshot {
        repo_id: String,
        result: Result<FileBrowserSnapshot, String>,
        created_name: Option<String>,
    },
    /// 协议任务结束。`folder_tree` 是复制、移动、删除结果里的文件夹树；没有树时是 `None`，侧栏不动。
    ProtocolFinished {
        repo_id: String,
        result: Result<(), String>,
        reload: bool,
        hardlinks: bool,
        folder_tree: Option<ProtocolFolderTree>,
    },
    /// Eagle 导入长任务返回：成功时是结果卡，失败时是原因。
    EagleImportSettled {
        repo_id: String,
        result: Result<EagleImportReport, String>,
    },
    /// 复制以后读到的候选。`epoch` 是请求时候选列表的版本，比现在旧的结果丢掉。
    HardlinksLoaded {
        epoch: u64,
        result: Result<Vec<HardlinkPrompt>, String>,
    },
    /// 静默刷新结果。只替换候选，不改对话框和页面错误。
    HardlinksRefreshed {
        epoch: u64,
        result: Result<Vec<HardlinkPrompt>, String>,
    },
    /// 启动和换仓库后查到的候选：换掉列表，没有别的对话框时有候选就弹出确认。
    HardlinksChecked {
        epoch: u64,
        result: Result<Vec<HardlinkPrompt>, String>,
    },
    /// 确认硬链接的结果：成功时是确认掉的候选。`repo_id` 是确认时的仓库。
    HardlinkConfirmed {
        repo_id: String,
        result: Result<String, String>,
    },
    /// 查询结果的一批内容。`repo_id` 是请求时的资源库。
    ContentLoaded {
        repo_id: String,
        result: Result<ContentPage, String>,
    },
    NoteError(String),
    /// 缩略图已经写入。路径是缓存文件，用来重新解码纹理。`repo_id` 是请求时的仓库。
    ThumbnailSaved {
        repo_id: String,
        path: String,
        thumbnail_path: Option<String>,
        custom: bool,
    },
    /// 浏览时生成缩略图的结果。`repo_id` 是请求时的仓库，已经换了仓库的结果不写回。
    ThumbnailEnsured {
        repo_id: String,
        path: String,
        result: Result<EnsuredThumbnail, String>,
    },
    /// 外部文件拖到文件列上：悬停、放下或离开。能不能放、放进哪个仓库由归约按当时的 ViewModel 决定。
    HostDrop(nana_ui::runtime::FileDropEvent),
}

/// 目录条目、选择、对话框和进行中的变更。
#[derive(Clone, Debug, Default)]
pub struct FilesState {
    pub(super) display_mode: DisplayMode,
    /// 每种类型记住的视图，和展示方式一起存，见 `files/kind_view.rs`。
    pub(super) views: std::collections::BTreeMap<String, String>,
    /// 现在只看的那一种类型。
    pub(super) view_kind: Option<String>,
    view: Option<kind_view::ActiveView>,
    /// 缩略图大小。列表模式不用。
    pub(super) thumbnail_scale: ThumbnailScale,
    pub(super) sort: FileSort,
    pub(super) rows: RowList,
    pub(super) virtual_rows: RowList,
    /// `virtual_rows` 是第几份查询结果。
    virtual_seq: u64,
    /// `virtual_rows` 的内容读到哪了。
    content: content::ContentQueue,
    /// 分类视图正在显示的素材。从仓库摘要筛出来，当前目录的 `rows` 留着，回到「全部」不用再读。
    pub(super) category_rows: RowList,
    /// 库类型视图开着时，`category_rows` 是它的行，见 `files/library_rows.rs`。
    pub(super) library_rows: LibraryRows,
    /// 正在进行的变更属于哪个资源库，每次归约收尾时记下。
    mutating_repo: Option<String>,
    /// 变更没做完就切走了的资源库。切回来时接着锁住，等结果回来。
    left_running: std::collections::BTreeSet<String>,
    /// 文件夹自己的行没有跟着别处的改动更新，露出来以前要重读。
    pub(super) rows_stale: bool,
    pub(super) current_path: String,
    /// 已经画出来的目录（路径，是否回收站）。侧栏点文件夹会先改 `current_path`，
    /// 静默重读认的是这一份。`None` 表示还没有目录快照，第一次读取要显示「正在读取目录」。
    shown_directory: Option<(String, bool)>,
    /// 列着的目录读回来时用的排序，见 [`FilesState::restore_order`]。
    pub(super) shown_sort: Option<crate::backend::services::repository::SearchSort>,
    pub(super) total_entries: usize,
    pub(super) has_more: bool,
    /// 这一段滚动已经为底部哨兵发过续读。列表长出新行，或滚离哨兵以后清掉。
    scroll_page_armed: bool,
    pub(super) trash: bool,
    pub(super) loading: bool,
    pub(super) loading_more: bool,
    pub(super) error: String,
    pub(super) mutating: bool,
    /// 多选还原成功后不采用变更快照，改为清空选择并非静默重读回收站。
    reload_trash_on_success: bool,
    /// 刚采用的目录快照里的文件夹树（仓库 id，节点）。壳层取走后写入侧栏；没有树时不放。
    adopted_tree: Option<(String, Vec<FileTreeNode>)>,
    pub(super) selected: Vec<String>,
    pub(super) primary: Option<String>,
    pub(super) anchor: Option<String>,
    /// 选着的和对话框里的各是哪一件，见 `shell/files/held.rs`。
    held: held::HeldEntries,
    /// 预览页开着，只选了它这一个文件，不带上同组的：删除和改名只管正在看的。
    previewing_alone: bool,
    /// 彻底删除在等第二次确认时的选择。选择变了就作废。
    delete_armed: Option<Vec<String>>,
    /// 多选时的批量编辑，见 `shell/files/batch.rs`。
    pub(super) batch: batch::BatchEdit,
    pub(super) rename_batch: rename_batch::RenameBatch,
    pub(super) organize: organize::OrganizeState,
    /// 键盘移动过几次选择，见 `view_requests.rs`。
    reveal_seq: u64,
    /// 右侧详情收起了。和展示方式一起存。
    pub(super) detail_hidden: bool,
    pub(super) dialog: FileDialog,
    /// 对任务弹层「仓库操作」行的请求，归约结束时交给壳层的槽位。
    pub(super) operation: OperationRequests,
    operation_kind: Option<FilesOperation>,
    prefetch_due_ms: Option<u64>,
    prefetch_clock: u64,
    /// 文档里还有缩略图节点引用的缩略图文件（视口和前后预留的行、详情卡片、播放条）。宿主每次文档变了
    /// 以后报一次；还没报过（没有视图）时为 `None`，预取不按它筛。
    mounted_thumbnails: Option<std::collections::HashSet<String>>,
    /// `mounted_thumbnails` 每变一次加一，宿主据此决定这一帧要不要回收纹理。
    mounted_version: u64,
    /// 已经请求解码、还没送回像素的缩略图文件。解码失败的留在这里，不反复重试。
    decode_requested: std::collections::HashSet<String>,
    /// 搜索结果行的封面文件，值是有没有纹理。
    search_covers: std::collections::HashMap<String, bool>,
    /// 缩略图文件路径到取样色板。元数据没有色板时，详情预览和预览页用这一份。
    sampled_palettes: std::collections::HashMap<String, Vec<String>>,
    /// 浏览时生成缩略图的队列：排过哪些、在途的是哪条、列表换过没有（`shell/files/ensure.rs`）。
    ensure: ensure::EnsureQueue,
    /// 换上新列表时大小或修改时间变了的文件，归约收尾时处理（`shell/files/replaced.rs`）。
    replaced: std::collections::HashSet<String>,
    /// 来源目录下一页的缩略图预取。不画进列表，见 `shell/files/virtual_prefetch.rs`。
    virtual_page: virtual_prefetch::VirtualPagePrefetch,
    pub(super) name_draft: String,
    /// 新建文件对话框里的名字。建成或关掉对话框才清空，失败时留着。
    pub(super) create_name: String,
    pub(super) target_draft: String,
    pub(super) import_draft: String,
    pub(super) eagle_mode: String,
    /// 文件菜单点了复制或剪切，等壳层去排队和「选择目录」同一套文件夹对话框。
    pub(super) eagle_menu_mode: Option<String>,
    /// 导入菜单是否展开。从文件夹、ZIP 和 Eagle 只在展开后出现。
    pub(super) import_open: bool,
    /// Eagle 的复制和剪切。收在「从 Eagle 导入」下面。
    pub(super) eagle_open: bool,
    pub(super) rename_path: Option<String>,
    /// 这次重命名的新名字。成功快照里同名的那一条变成选择。
    rename_select: Option<String>,
    copy_sources: Vec<String>,
    hardlinks: Vec<HardlinkPrompt>,
    skipped_hardlinks: Vec<String>,
    /// 候选列表的版本：确认结果回来、换仓库时加一，之前发出的读取回来时已经过期，见 `shell/files/hardlink.rs`。
    hardlink_epoch: u64,
    /// 确认结果回来以后在重读候选：确认框的按钮禁用，读回来（或读失败）才放开。
    pub(super) hardlink_rereading: bool,
    pending: Option<BrowsePending>,
    /// 导入提交时记下的改选。协议成功并排下重读以后挪到那次读取上，目录快照对上才用。
    import_followup: Option<ImportFollowup>,
    /// 这次拖放移动成功以后怎么改选：被移走的路径，和目标目录。失败就丢掉，不改选择。
    move_reselect: Option<(Vec<String>, String)>,
    /// 多选删除的路径。成功且当前列表里有文件夹时，另读侧栏树。
    multi_delete_paths: Option<Vec<String>>,
    /// 移走或多项删除成功后要另读的侧栏树仓库。壳层取走后发一次目录树读取。
    folder_tree_reread: Option<String>,
    /// 这次复制成功以后怎么改选：来源路径，和复制进去的目录。失败就丢掉，不改选择。
    copy_reselect: Option<(Vec<String>, String)>,
    effects: Vec<FilesEffect>,
    pub(super) entry_menu: Option<EntryMenu>,
    /// 单击选中、还没打开预览的文件。选中和预览分开：
    /// 单击只在右侧详情里看，双击或「预览」才进入预览页。
    pub(super) select_only: Option<String>,
    /// 单击发起、还没回来的素材读取。回来时保持「只选中」；别处发起的读取回来就进入预览。
    pub(in crate::shell) click_load: Option<String>,
    /// 同一个文件在 `click_load` 之外还排着几次单击的读取。
    pub(super) click_again: usize,
    /// 右键菜单里指针和焦点各自所在的分组（「缩略图」「加入播放列表」），据此展开子菜单。
    pub(super) menu_branch: MenuBranch,
    /// 右键菜单里等第二次点击确认的那一项（回收站的「彻底删除」）。
    pub(super) menu_pending: Option<String>,
    /// 列表区内容的实际宽度，瀑布流按它定列数。还没有布局回报时为 `None`。
    pub(super) list_width: Option<f32>,
    /// 已经读回的素材详情的素材 id。空字符串表示还没有。详情卡只在和条目的素材 id 相同
    /// 时叠下面那份元数据，不改列表行。
    detail_asset_id: String,
    /// 上面这份详情的元数据。同键后来的盖住先前的，和 `Object.fromEntries` 一样。
    detail_metadata: std::collections::BTreeMap<String, serde_json::Value>,
}

impl FilesState {
    /// 排着还没交出去的副作用。
    pub(in crate::shell) fn queued_effects(&self) -> &[FilesEffect] {
        &self.effects
    }

    pub fn take_effects(&mut self) -> Vec<FilesEffect> {
        std::mem::take(&mut self.effects)
    }

    pub(super) fn push_effect(&mut self, effect: FilesEffect) {
        self.effects.push(effect);
    }

    /// 取走这次采用的文件夹树。没有则侧栏保持原样。
    pub(in crate::shell) fn take_adopted_tree(&mut self) -> Option<(String, Vec<FileTreeNode>)> {
        self.adopted_tree.take()
    }

    /// 取走移走或多项删除之后要另读的侧栏树仓库。没有则不发读取。
    pub(in crate::shell) fn take_folder_tree_reread(&mut self) -> Option<String> {
        self.folder_tree_reread.take()
    }

    pub fn entry_names(&self) -> Vec<String> {
        self.rows.iter().map(|row| row.name.clone()).collect()
    }

    /// 现在画出来的行，不复制。智能文件夹是查询结果；分类视图是摘要筛出来的素材；其余是当前目录。
    pub(super) fn listed_rows(&self, ctx: &FileContext) -> Vec<&FileRow> {
        if ctx.smart_folder {
            self.virtual_rows
                .iter()
                .filter(|row| self.in_view(row))
                .collect()
        } else if ctx.category_virtual {
            self.category_rows.iter().collect()
        } else if ctx.trash {
            self.rows.iter().collect()
        } else {
            match self.library_rows {
                LibraryRows::Off => self.rows.iter().collect(),
                LibraryRows::Files => self.category_rows.iter().collect(),
                LibraryRows::Hidden => Vec::new(),
            }
        }
    }

    /// [`Self::listed_rows`] 现在是第几版。一样时除了缩略图没变过，用不着缩略图的接着用上次算的。
    pub(super) fn listed_version(&self, ctx: &FileContext) -> ListedVersion {
        let rows = if ctx.smart_folder {
            &self.virtual_rows
        } else if ctx.category_virtual || (!ctx.trash && self.library_rows != LibraryRows::Off) {
            &self.category_rows
        } else {
            &self.rows
        };
        ListedVersion {
            facts: rows.facts(),
            hidden: self.library_rows == LibraryRows::Hidden,
            view: ctx.smart_folder.then(|| self.view_version()).flatten(),
        }
    }

    /// [`Self::listed_rows`] 的拥有副本，选择和菜单拿去用。
    pub(super) fn visible_rows(&self, ctx: &FileContext) -> Vec<FileRow> {
        self.listed_rows(ctx).into_iter().cloned().collect()
    }

    /// 当前列表里这条的虚拟标记和本机绝对路径。不在列表里时是 `None`。
    pub(crate) fn host_facts(&self, ctx: &FileContext, path: &str) -> Option<HostFacts> {
        let mut rows = self.listed_rows(ctx).into_iter();
        let row = rows.find(|row| row.path == path)?;
        Some(HostFacts {
            is_virtual: row.is_virtual,
            local: row.local_absolute_path.clone(),
            unread: row.blank(),
        })
    }
}

/// 列表里一个条目打开、定位时要知道的。
pub(crate) struct HostFacts {
    pub(crate) is_virtual: bool,
    pub(crate) local: Option<String>,
    /// 内容还没读到，`local` 空着不等于没有。
    pub(crate) unread: bool,
}

/// 规整仓库相对路径：去空白、反斜杠转正斜杠、去掉首尾斜杠。
pub(in crate::shell) fn normalize_path(path: &str) -> String {
    path.trim().replace('\\', "/").trim_matches('/').to_string()
}

/// 要读的目录：同 [`normalize_path`]，留着压缩包最外层末尾的 `//`。
pub(in crate::shell) fn directory_path(path: &str) -> String {
    match path.trim().strip_suffix("//") {
        Some(archive) => format!("{}//", normalize_path(archive)),
        None => normalize_path(path),
    }
}

impl FilesState {
    /// 列表滚到选中的那一条。
    pub(in crate::shell) fn bring_into_view(&mut self) {
        self.reveal_seq += 1;
    }

    /// 列表上已经是这个目录（回收站和普通目录分开认）。还没有快照时不是。
    pub(crate) fn shows_directory(&self, path: &str, trash: bool) -> bool {
        self.shown_directory
            .as_ref()
            .is_some_and(|(shown, shown_trash)| {
                *shown_trash == trash && shown == &directory_path(path)
            })
    }

    /// 当前列表的条数。静默重读同一层时用来不把已经续读出来的条目读少。
    pub(crate) fn listed_count(&self) -> usize {
        self.rows.len()
    }
}

/// 变更请求里的父目录：根目录写成 `None`。
/// 正看着的文件夹，最外层是空的。
pub(super) fn here(model: &super::ShellViewModel) -> Option<String> {
    parent_path(&model.files.current_path)
}

fn parent_path(path: &str) -> Option<String> {
    let path = normalize_path(path);
    if path.is_empty() { None } else { Some(path) }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod mount_tests;
#[cfg(test)]
mod rename_tests;
#[cfg(test)]
mod select_tests;
#[cfg(test)]
mod ui_tests;
#[cfg(test)]
mod virtual_tests;
