//! 命令表：快捷键和命令面板共用的一份动作。
//!
//! 一条命令是「名字、分类、快捷键、现在能不能用、用了发哪些消息」。快捷键（[`shortcut_messages`]）和
//! 命令面板（`command_palette.rs`）都从这张表取，两边的条件和结果不会各写一份。命令只发已有的
//! 壳层消息，归约时各域照常再检查一次条件。
//!
//! 快捷键在运行时路由完一个按键以后才看：控件自己处理掉的不再管；有对话框、弹层或菜单开着、输入法
//! 正在组合时都不触发；焦点在输入框里时只留带 Ctrl 的全局几条，编辑用的键还给输入框。会改文件和
//! 选择的键（方向键、Enter、Delete、Ctrl+A 等）只在焦点没有落在别的区域时生效。

use nana_ui::runtime::{
    CONTEXT_IME_COMPOSING, CONTEXT_MODAL, CONTEXT_TEXT_INPUT, RuntimeDocument, StableNodeId,
};
use nana_ui::{InputPayload, KeyInput, KeyState};
use nana_ui_core::KeyContext;

use super::archive_page::{self, ArchiveMessage};
use super::files::{
    DisplayMode, FileContext, FileDialog, FilesMessage, MoveStep, NavigationKey, ThumbnailScale,
};
use super::files_view::{GROUP_CARD, preview_on_screen};
use super::image_view;
use super::inspect::search::finder::FinderMessage;
use super::library_views::LibraryViewMessage;
use super::operations::{OperationMessage, operation_message};
use super::sidebar::{ShortcutId, SidebarMessage, parent_path};
use super::view_part_overlay::OverlayKey;
use super::workspace::{MainRegion, StartupStatus, WorkspacePanel};
use super::{ShellMessage, ShellViewModel, escape_layer};

/// 放大、缩小缩略图一次改多少。
const SCALE_STEP: f32 = 0.2;

/// 命令面板的开合和界面请求。
#[derive(Clone, Debug, Default)]
pub struct CommandState {
    pub(crate) palette_open: bool,
    /// 要把焦点放进全局搜索框的次数。视图比上次多就放一次（`view_requests.rs`）。
    pub(crate) search_focus: u64,
    /// 要把焦点从搜索框里放掉的次数。
    pub(crate) search_blur: u64,
}

/// 命令自己的消息。别的命令直接发各域已有的消息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandMessage {
    OpenPalette,
    ClosePalette,
    /// 焦点放进标题栏的全局搜索框。
    FocusSearch,
}

/// 一条命令。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Palette,
    Search,
    Filter,
    GoAll,
    GoUncategorized,
    GoUntagged,
    GoRecent,
    GoContinue,
    GoTrash,
    GoOperations,
    GoParent,
    GoActions,
    GoExtensions,
    GoLogs,
    GoSettings,
    ToggleSidebar,
    ToggleDetail,
    ShowAdaptive,
    ShowMasonry,
    ShowTimeline,
    ShowModular,
    ShowGrid,
    ShowList,
    EnlargeThumbnails,
    ShrinkThumbnails,
    Refresh,
    CreateFile,
    CreateFolder,
    OpenSelected,
    Rename,
    CopyTo,
    Delete,
    Restore,
    SelectAll,
    ClearSelection,
    Undo,
    Redo,
}

impl Command {
    /// 面板里的先后：常用的在前，跳转其次，视图和其余在后。
    pub(crate) const ALL: [Self; 37] = [
        Self::Palette,
        Self::Search,
        Self::Filter,
        Self::OpenSelected,
        Self::Rename,
        Self::CopyTo,
        Self::Delete,
        Self::Restore,
        Self::SelectAll,
        Self::ClearSelection,
        Self::Undo,
        Self::Redo,
        Self::CreateFile,
        Self::CreateFolder,
        Self::Refresh,
        Self::GoParent,
        Self::GoAll,
        Self::GoUncategorized,
        Self::GoUntagged,
        Self::GoRecent,
        Self::GoContinue,
        Self::GoTrash,
        Self::GoOperations,
        Self::GoActions,
        Self::GoExtensions,
        Self::GoLogs,
        Self::GoSettings,
        Self::ToggleSidebar,
        Self::ToggleDetail,
        Self::ShowAdaptive,
        Self::ShowMasonry,
        Self::ShowTimeline,
        Self::ShowModular,
        Self::EnlargeThumbnails,
        Self::ShrinkThumbnails,
        Self::ShowGrid,
        Self::ShowList,
    ];

    /// 名字、分类和写在面板上的快捷键（没有时为空串）。
    pub(crate) fn describe(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Palette => ("打开命令面板", "视图", "Ctrl+K"),
            Self::Search => ("搜索名字、标签、颜色", "搜索", "Ctrl+F"),
            Self::Filter => ("更多搜索条件", "搜索", "Ctrl+Shift+F"),
            Self::GoAll => ("前往全部", "前往", ""),
            Self::GoUncategorized => ("前往未分类", "前往", ""),
            Self::GoUntagged => ("前往未标签", "前往", ""),
            Self::GoRecent => ("前往最近使用", "前往", ""),
            Self::GoContinue => ("前往继续", "前往", ""),
            Self::GoTrash => ("前往回收站", "前往", ""),
            Self::GoOperations => ("前往最近做过的事", "前往", ""),
            Self::GoParent => ("前往上级目录", "前往", "Backspace"),
            Self::GoActions => ("前往仓库动作", "前往", ""),
            Self::GoExtensions => ("前往拓展", "前往", ""),
            Self::GoLogs => ("前往日志", "前往", ""),
            Self::GoSettings => ("打开设置", "前往", "Ctrl+,"),
            Self::ToggleSidebar => ("显示或隐藏侧边栏", "视图", "Ctrl+B"),
            Self::ToggleDetail => ("显示或隐藏详情", "视图", "Ctrl+I"),
            Self::ShowAdaptive => ("按自适应展示", "视图", "Ctrl+1"),
            Self::ShowMasonry => ("按瀑布流展示", "视图", "Ctrl+2"),
            Self::ShowTimeline => ("按段落展示", "视图", "Ctrl+5"),
            Self::ShowModular => ("按版面展示", "视图", "Ctrl+6"),
            Self::EnlargeThumbnails => ("放大缩略图", "视图", "Ctrl+="),
            Self::ShrinkThumbnails => ("缩小缩略图", "视图", "Ctrl+-"),
            Self::ShowGrid => ("按网格展示", "视图", "Ctrl+3"),
            Self::ShowList => ("按列表展示", "视图", "Ctrl+4"),
            Self::Refresh => ("同步并刷新资源库", "资源库", "F5"),
            Self::CreateFile => ("新建文件", "文件", "Ctrl+N"),
            Self::CreateFolder => ("新建文件夹", "文件", "Ctrl+Shift+N"),
            Self::OpenSelected => ("打开选中项", "文件", "Enter"),
            Self::Rename => ("重命名", "文件", "F2"),
            Self::CopyTo => ("复制到…", "文件", ""),
            Self::Delete => ("删除选中项", "文件", "Delete"),
            Self::Restore => ("还原选中项", "文件", ""),
            Self::SelectAll => ("全选", "文件", "Ctrl+A"),
            Self::ClearSelection => ("取消选择", "文件", "Esc"),
            Self::Undo => ("撤销", "资源库", "Ctrl+Z"),
            Self::Redo => ("重做", "资源库", "Ctrl+Shift+Z"),
        }
    }

    /// 面板条目的稳定编号。
    pub(crate) fn id(self) -> String {
        format!("{self:?}")
    }

    /// 现在能用时给出要发的消息，不能用时为 `None`。
    pub(crate) fn messages(self, model: &ShellViewModel) -> Option<Vec<ShellMessage>> {
        let workspace = &model.workspace;
        if workspace.startup.status != StartupStatus::Ready {
            return None;
        }
        let command = |message| Some(vec![ShellMessage::Command(message)]);
        match self {
            Self::Palette => return command(CommandMessage::OpenPalette),
            Self::GoSettings => return Some(vec![ShellMessage::OpenSettings]),
            Self::GoLogs => {
                return Some(vec![ShellMessage::SetWorkspacePanel(WorkspacePanel::Logs)]);
            }
            Self::GoExtensions => {
                return Some(vec![ShellMessage::SetWorkspacePanel(
                    WorkspacePanel::Extensions,
                )]);
            }
            Self::ToggleSidebar => return Some(vec![ShellMessage::ToggleSidebar]),
            _ => {}
        }
        if workspace.main_region() != MainRegion::HasRepository {
            return None;
        }
        let files = &model.files;
        let ctx = FileContext::from_model(model);
        let browsing = browsing(model);
        let file = |message| vec![ShellMessage::Files(message)];
        let sidebar = |message| vec![ShellMessage::Sidebar(message)];
        let shortcut = |id| Some(sidebar(SidebarMessage::SelectShortcut(id)));
        let operation = |message| {
            let idle = model.operations.idle() && !files.mutating && !files.batch_busy();
            idle.then(|| vec![operation_message(message)])
        };
        let display = |mode| browsing.then(|| file(FilesMessage::SetDisplayMode(mode)));
        let scale = |step| {
            let next = ThumbnailScale::new(files.thumbnail_scale.get() + step);
            (browsing && !files.layout().is_list() && next != files.thumbnail_scale)
                .then(|| file(FilesMessage::SetThumbnailScale(next)))
        };
        let dialog = |allowed: bool, dialog| {
            (browsing && allowed).then(|| file(FilesMessage::OpenDialog(dialog)))
        };
        match self {
            Self::Search => command(CommandMessage::FocusSearch),
            Self::Filter => Some(vec![ShellMessage::Finder(FinderMessage::OpenMore)]),
            Self::GoAll => shortcut(ShortcutId::All),
            Self::GoUncategorized => shortcut(ShortcutId::Uncategorized),
            Self::GoUntagged => shortcut(ShortcutId::Untagged),
            Self::GoRecent => shortcut(ShortcutId::Recent),
            Self::GoContinue => shortcut(ShortcutId::Continue),
            Self::GoTrash => shortcut(ShortcutId::Trash),
            Self::GoParent if browsing && model.library_views.opened().is_some() => {
                Some(vec![ShellMessage::LibraryView(
                    LibraryViewMessage::CloseGroup,
                )])
            }
            Self::GoParent if browsing && archive_page::steps_up(model) => {
                Some(vec![archive_page::archive_message(ArchiveMessage::Back)])
            }
            Self::GoParent => (browsing && !ctx.is_virtual() && !files.current_path.is_empty())
                .then(|| file(FilesMessage::OpenPath(parent_path(&files.current_path)))),
            Self::GoOperations => Some(vec![ShellMessage::SetWorkspacePanel(
                WorkspacePanel::Operations,
            )]),
            Self::GoActions => Some(vec![ShellMessage::SetWorkspacePanel(
                WorkspacePanel::Actions,
            )]),
            Self::ToggleDetail => browsing.then(|| file(FilesMessage::ToggleDetail)),
            Self::ShowAdaptive => display(DisplayMode::Adaptive),
            Self::ShowMasonry => display(DisplayMode::Masonry),
            Self::ShowTimeline => display(DisplayMode::Timeline),
            Self::ShowModular => display(DisplayMode::Modular),
            Self::EnlargeThumbnails => scale(SCALE_STEP),
            Self::ShrinkThumbnails => scale(-SCALE_STEP),
            Self::ShowGrid => display(DisplayMode::Grid),
            Self::ShowList => display(DisplayMode::List),
            Self::Refresh => Some(sidebar(SidebarMessage::RefreshFolderTree)),
            Self::CreateFile => dialog(files.can_create(&ctx), FileDialog::CreateFile),
            Self::CreateFolder => {
                (browsing && files.can_create(&ctx)).then(|| file(FilesMessage::CreateFolderHere))
            }
            Self::OpenSelected if browsing && model.library_views.selected_group().is_some() => {
                model.library_views.selected_group().map(|group| {
                    vec![ShellMessage::LibraryView(LibraryViewMessage::OpenGroup {
                        group_id: group.group_id.clone(),
                        select_all: false,
                    })]
                })
            }
            // 折成一张卡片的组打开主选中的那个成员，和双击卡片一样。
            Self::OpenSelected => (browsing && !ctx.trash)
                .then(|| files.single_card(&ctx))
                .flatten()
                .map(|path| file(FilesMessage::OpenRow(path))),
            Self::Rename => dialog(files.can_rename(&ctx), FileDialog::Rename),
            Self::CopyTo => dialog(files.can_transfer(&ctx), FileDialog::Copy),
            Self::Delete => {
                (browsing && files.can_delete(&ctx)).then(|| file(FilesMessage::RequestDelete))
            }
            Self::Restore => {
                (browsing && files.can_restore(&ctx)).then(|| file(FilesMessage::RestoreSelected))
            }
            Self::SelectAll => (browsing && !files.listed_rows(&ctx).is_empty())
                .then(|| file(FilesMessage::SelectAll)),
            Self::ClearSelection => (browsing && !files.selected_paths().is_empty())
                .then(|| file(FilesMessage::ClearSelection)),
            Self::Undo => operation(OperationMessage::Undo),
            Self::Redo => operation(OperationMessage::Redo),
            _ => None,
        }
    }

    /// 只在文件列表里有意义的键：焦点落在侧栏、标题栏这些别处时不触发。
    fn needs_file_focus(self) -> bool {
        matches!(
            self,
            Self::OpenSelected | Self::Delete | Self::SelectAll | Self::GoParent | Self::Rename
        )
    }

    /// 焦点在输入框里也能用。
    fn works_while_typing(self) -> bool {
        matches!(
            self,
            Self::Palette | Self::Search | Self::Filter | Self::GoSettings | Self::ToggleSidebar
        )
    }

    /// 按下的键对应哪条命令。Ctrl 和 Command 等同。
    fn from_key(key: &KeyInput) -> Option<Self> {
        let modifiers = key.modifiers;
        if modifiers.alt {
            return None;
        }
        let logical = key.logical.0.to_lowercase();
        let command = modifiers.control || modifiers.meta;
        Some(match (command, modifiers.shift, logical.as_str()) {
            (true, false, "k") => Self::Palette,
            (true, false, "f") => Self::Search,
            (true, true, "f") => Self::Filter,
            (true, false, ",") => Self::GoSettings,
            (true, false, "b") => Self::ToggleSidebar,
            (true, false, "i") => Self::ToggleDetail,
            (true, false, "1") => Self::ShowAdaptive,
            (true, false, "2") => Self::ShowMasonry,
            (true, false, "3") => Self::ShowGrid,
            (true, false, "4") => Self::ShowList,
            (true, false, "5") => Self::ShowTimeline,
            (true, false, "6") => Self::ShowModular,
            (true, _, "=" | "+") => Self::EnlargeThumbnails,
            (true, false, "-") => Self::ShrinkThumbnails,
            (true, false, "n") => Self::CreateFile,
            (true, true, "n") => Self::CreateFolder,
            (true, false, "a") => Self::SelectAll,
            (true, false, "z") => Self::Undo,
            (true, true, "z") | (true, false, "y") => Self::Redo,
            (false, false, "f5") => Self::Refresh,
            (false, false, "f2") => Self::Rename,
            (false, false, "delete") => Self::Delete,
            (false, false, "enter") => Self::OpenSelected,
            (false, false, "escape") => Self::ClearSelection,
            (false, false, "backspace") => Self::GoParent,
            _ => return None,
        })
    }
}

/// 正在看文件列表：文件、回收站或智能文件夹面板，而且没有打开预览页。
fn browsing(model: &ShellViewModel) -> bool {
    matches!(
        model.workspace.panel,
        WorkspacePanel::Files | WorkspacePanel::Trash | WorkspacePanel::SmartFolder
    ) && !super::files_view::previewing(model)
        && matches!(
            model.page,
            super::ShellPage::FileList | super::ShellPage::SelectedFile
        )
}

/// 焦点在哪：决定哪些快捷键能用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FocusPlace {
    /// 没有焦点，或者焦点在文件列里不在卡片上的控件。
    Files,
    /// 在一张文件卡片上。
    Card,
    /// 在别的区域。
    Elsewhere,
}

/// 运行时路由完一个按键以后，它对应的快捷键要发的消息。
///
/// `consumed` 是控件已经处理掉。例外是卡片上的 Enter：框架把它当成点了一下卡片（只选中），打开要在
/// 这里补上。
pub(crate) fn shortcut_messages(
    model: &ShellViewModel,
    document: &RuntimeDocument,
    payload: &InputPayload,
    consumed: bool,
) -> Vec<ShellMessage> {
    let InputPayload::Key(key) = payload else {
        return Vec::new();
    };
    let overlay = OverlayKey::of(model);
    if key.state != KeyState::Pressed || overlay.is_some_and(|key| key != OverlayKey::ImageFull) {
        return Vec::new();
    }
    let context = document
        .context()
        .document_key_context(document.document(), KeyContext::default());
    if context.contains(CONTEXT_MODAL) || context.contains(CONTEXT_IME_COMPOSING) {
        return Vec::new();
    }
    let typing = context.contains(CONTEXT_TEXT_INPUT);
    if let Some(message) = finder_key(model, document, key) {
        return vec![ShellMessage::Finder(message)];
    }
    if !typing && !consumed {
        if !in_sidebar_tree(document) {
            if let Some(step) = image_view::arrow_step(model, key) {
                return vec![step];
            }
        }
        // 上面没有能关的一层时，Escape 从预览回到列表。
        let leaves = key.logical.0.as_ref() == "Escape" && !key.repeat;
        if leaves && preview_on_screen(model) && escape_layer(model).is_none() {
            return vec![ShellMessage::Files(FilesMessage::ExitPreview)];
        }
    }
    if overlay.is_some() {
        return Vec::new();
    }
    let place = focus_place(document);
    if let Some(step) = move_step(key) {
        let free = !typing && !consumed && place != FocusPlace::Elsewhere;
        return if free && browsing(model) {
            vec![ShellMessage::Files(FilesMessage::MoveSelection(step))]
        } else {
            Vec::new()
        };
    }
    let Some(command) = Command::from_key(key).filter(|_| !key.repeat) else {
        return Vec::new();
    };
    // 有能关的一层时 Escape 先关那一层，选择留着。
    if command == Command::ClearSelection && escape_layer(model).is_some() {
        return Vec::new();
    }
    let opens_card = command == Command::OpenSelected && place == FocusPlace::Card;
    if (consumed && !opens_card)
        || (typing && !command.works_while_typing())
        || (command.needs_file_focus() && place == FocusPlace::Elsewhere)
    {
        return Vec::new();
    }
    command.messages(model).unwrap_or_default()
}

/// 焦点在搜索框里时，上下键在建议里走，空着按退格去掉最后一条条件。
///
/// 按键已经路由完，但输入框刚发的改字消息还没归约，`text` 仍是按下之前的字：删掉最后一个字的那一下
/// 不会连着去掉条件。按住不放的退格也不算。
fn finder_key(
    model: &ShellViewModel,
    document: &RuntimeDocument,
    key: &KeyInput,
) -> Option<FinderMessage> {
    let modifiers = key.modifiers;
    let context = document.context();
    let focused = context.world().focused(document.document())?;
    let finder = &model.inspect.search_ui.finder;
    if modifiers.control
        || modifiers.meta
        || modifiers.alt
        || !finder.open
        || context.assembly_path(focused)?.rsplit('/').next() != Some("global-search")
    {
        return None;
    }
    match key.logical.0.as_ref() {
        "ArrowDown" => Some(FinderMessage::Move(1)),
        "ArrowUp" => Some(FinderMessage::Move(-1)),
        "Backspace" if finder.text.is_empty() && !key.repeat => Some(FinderMessage::RemoveLast),
        _ => None,
    }
}

/// 方向键、Home 和 End 移动选择；按着 Shift 时归约读到修饰键，扩成一段。
fn move_step(key: &KeyInput) -> Option<MoveStep> {
    if key.modifiers.control || key.modifiers.meta || key.modifiers.alt {
        return None;
    }
    let direction = match key.logical.0.as_ref() {
        "ArrowUp" => NavigationKey::Up,
        "ArrowDown" => NavigationKey::Down,
        "ArrowLeft" => NavigationKey::Left,
        "ArrowRight" => NavigationKey::Right,
        "Home" => NavigationKey::First,
        "End" => NavigationKey::Last,
        _ => return None,
    };
    Some(MoveStep {
        direction,
        extend: key.modifiers.shift,
    })
}

fn focus_place(document: &RuntimeDocument) -> FocusPlace {
    let context = document.context();
    let Some(focused) = context.world().focused(document.document()) else {
        return FocusPlace::Files;
    };
    let Some(path) = context.assembly_path(focused) else {
        return FocusPlace::Elsewhere;
    };
    if on_card(document, focused) || path.split('/').any(|part| part.starts_with(GROUP_CARD)) {
        FocusPlace::Card
    } else if path.split('/').any(|part| part == "file-browser-card") {
        // 页头和状态条上的按钮：方向键、Enter 归它们自己；没处理掉的才轮到列表。
        FocusPlace::Files
    } else {
        FocusPlace::Elsewhere
    }
}

/// 焦点在侧栏的文件夹树或智能文件夹树上：左右键是展开和收起，不切素材。
fn in_sidebar_tree(document: &RuntimeDocument) -> bool {
    let context = document.context();
    context
        .world()
        .focused(document.document())
        .and_then(|node| context.assembly_path(node))
        .is_some_and(|path| {
            path.split('/')
                .any(|part| matches!(part, "folder-tree" | "smart-tree"))
        })
}

/// `node` 是不是一张挂着的文件卡片。
pub(crate) fn on_card(document: &RuntimeDocument, node: StableNodeId) -> bool {
    super::pointer_gesture::cards(document)
        .iter()
        .any(|(id, _, _)| *id == node)
}

/// 命令消息的归约。
pub(super) fn reduce(model: &mut ShellViewModel, message: CommandMessage) {
    match message {
        CommandMessage::OpenPalette => {
            if OverlayKey::of(model).is_some() {
                eprintln!("Nana 还有别的浮层开着，不打开命令面板");
            } else {
                model.commands.palette_open = true;
            }
        }
        CommandMessage::ClosePalette => model.commands.palette_open = false,
        CommandMessage::FocusSearch => model.commands.search_focus += 1,
    }
}

#[cfg(test)]
mod tests;
