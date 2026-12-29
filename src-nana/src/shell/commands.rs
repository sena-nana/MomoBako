//! 命令：快捷键、命令面板和菜单共用的一份动作。
//!
//! 编号、名字、默认按键和焦点范围在 `commands/table.rs`，现在能不能用、用了发哪些消息在
//! [`Command::messages`]。快捷键（[`shortcut_messages`]）、命令面板（`command_palette.rs`）、右键菜单和
//! 添加菜单都从这里取，条件、名字和结果不会各写一份。用户改过的按键见 `commands/bindings.rs`，改键的
//! 页面见 `commands/keys_page.rs`。命令只发已有的壳层消息，归约时各域照常再检查一次条件。
//!
//! 快捷键在运行时路由完一个按键以后才看：控件自己处理掉的不再管；有对话框、弹层或菜单开着、输入法
//! 正在组合时都不触发；焦点在输入框里时只留带 Ctrl 的全局几条，编辑用的键还给输入框。会改文件和
//! 选择的键（方向键、Enter、Delete、Ctrl+A 等）只在焦点没有落在别的区域时生效。

use nana_ui::runtime::{
    CONTEXT_IME_COMPOSING, CONTEXT_MODAL, CONTEXT_TEXT_INPUT, RuntimeDocument, StableNodeId,
};
use nana_ui::{InputPayload, KeyInput, KeyState};
use nana_ui_core::KeyContext;

mod bindings;
mod keys;
pub(crate) mod keys_page;
mod table;

pub(crate) use bindings::{
    cancel_capture, escape_cancels, global_keys_wanted, key_text, note_global_keys, report_problems,
};
pub use keys::KeyCombo;
pub use table::Command;
pub(crate) use table::TABLE;

use bindings::{Capture, capturing};
use table::Scope;

use super::archive_page::{self, ArchiveMessage};
use super::collections::members::MembersMessage;
use super::collections::{CollectionMessage, collection_message, order};
use super::files::{
    DisplayMode, FileContext, FileDialog, FilesMessage, MoveStep, NavigationKey, ThumbnailScale,
};
use super::files_view::{GROUP_CARD, preview_on_screen};
use super::gather::{self, GatherMessage, gather_message};
use super::image_view;
use super::inspect::search::finder::FinderMessage;
use super::library_views::LibraryViewMessage;
use super::operations::{OperationMessage, operation_message};
use super::sidebar::{ShortcutId, SidebarMessage, parent_path};
use super::take::{self, ExportMessage, TakeMessage};
use super::view_part_overlay::OverlayKey;
use super::workspace::{MainRegion, StartupStatus, WorkspacePanel};
use super::{ShellMessage, ShellPage, ShellViewModel, escape_layer};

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
    /// 正在换哪条命令的按键。离开快捷键页就不算数，读它走 [`bindings::capturing`]。
    capture: Option<Capture>,
    /// 没登记给系统的全局按键和原因。
    global_troubles: Vec<(Command, String)>,
}

/// 命令自己的消息。别的命令直接发各域已有的消息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandMessage {
    OpenPalette,
    ClosePalette,
    /// 焦点放进标题栏的全局搜索框。
    FocusSearch,
    /// 打开快捷键页。
    OpenKeys,
    /// 在别的软件里按了全局按键。
    Run(Command),
    /// 点了一条命令的按键，等着按新的。
    CaptureKey(Command),
    /// 等着的时候按下了一个键。
    KeyPressed(KeyCombo),
    /// 改过的按键全部恢复原样。
    RestoreKeys,
}

/// 程序不在前台时按下全局按键要发的消息。
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn run_command(command: Command) -> ShellMessage {
    ShellMessage::Command(CommandMessage::Run(command))
}

impl Command {
    /// 写在菜单和命令面板里的名字。回收站里的删除是彻底删除。
    pub(crate) fn label(self, model: &ShellViewModel) -> &'static str {
        if self == Self::Delete && model.workspace.panel == WorkspacePanel::Trash {
            "彻底删除"
        } else {
            self.entry().label
        }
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
            Self::GoKeys => return command(CommandMessage::OpenKeys),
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
        let collect = |message| vec![gather_message(message)];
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
        // 画着封面时文件看不见，改文件的命令都不能用。
        let picking = browsing && !model.library_views.shows_groups();
        let dialog = |allowed: bool, dialog| {
            (browsing && allowed).then(|| file(FilesMessage::OpenDialog(dialog)))
        };
        let taking = |message| take::can_take(model).then(|| vec![ShellMessage::Take(message)]);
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
            Self::Paste => {
                (browsing && gather::can_collect(model)).then(|| collect(GatherMessage::Paste))
            }
            Self::Shoot => gather::can_shoot(model).then(|| collect(GatherMessage::Shoot)),
            Self::AddFiles => {
                (browsing && gather::can_collect(model)).then(|| collect(GatherMessage::PickFiles))
            }
            Self::CreateFile => dialog(files.can_create(&ctx), FileDialog::CreateFile),
            Self::CreateFolder => {
                (browsing && files.can_create(&ctx)).then(|| file(FilesMessage::CreateFolderHere))
            }
            // 整组不逐个打开里面的文件，都是进入这一组。
            Self::OpenSelected | Self::OpenUsual
                if browsing && model.library_views.chosen_groups().is_some() =>
            {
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
            Self::Rename => dialog(picking && files.can_rename(&ctx), FileDialog::Rename),
            Self::Copy => taking(TakeMessage::Copy),
            Self::CopyPaths => taking(TakeMessage::CopyPaths),
            Self::OpenUsual => taking(TakeMessage::OpenUsual),
            Self::Export => taking(TakeMessage::Export(ExportMessage::OpenSelected)),
            Self::ExportLibrary => {
                let export = TakeMessage::Export(ExportMessage::OpenLibrary);
                Some(vec![ShellMessage::Take(export)])
            }
            Self::CopyTo => dialog(picking && files.can_transfer(&ctx), FileDialog::Copy),
            Self::MoveEarlier | Self::MoveLater => {
                let forward = self == Self::MoveLater;
                let there = picking && order::step(model, forward).is_some();
                there.then(|| vec![collection_message(CollectionMessage::Nudge(forward))])
            }
            Self::PutInCollection => {
                let some = picking && !model.collections.held.assets.is_empty();
                let mut messages = Vec::new();
                if model.files.detail_hidden {
                    messages.extend(file(FilesMessage::ToggleDetail));
                }
                let open = CollectionMessage::Members(MembersMessage::OpenPicker(true));
                messages.push(collection_message(open));
                some.then_some(messages)
            }
            Self::Delete => {
                (picking && files.can_delete(&ctx)).then(|| file(FilesMessage::RequestDelete))
            }
            Self::Restore => {
                (picking && files.can_restore(&ctx)).then(|| file(FilesMessage::RestoreSelected))
            }
            Self::SelectAll => (browsing
                && (model.library_views.shows_groups() || !files.listed_rows(&ctx).is_empty()))
            .then(|| file(FilesMessage::SelectAll)),
            Self::ClearSelection => (browsing
                && (model.library_views.chosen_groups().is_some()
                    || !files.selected_paths().is_empty()))
            .then(|| file(FilesMessage::ClearSelection)),
            Self::Undo => operation(OperationMessage::Undo),
            Self::Redo => operation(OperationMessage::Redo),
            _ => None,
        }
    }
}

/// 正在看文件列表：文件、回收站或智能文件夹面板，而且没有打开预览页。
pub(super) fn browsing(model: &ShellViewModel) -> bool {
    matches!(
        model.workspace.panel,
        WorkspacePanel::Files | WorkspacePanel::Trash | WorkspacePanel::SmartFolder
    ) && !super::files_view::previewing(model)
        && matches!(model.page, ShellPage::FileList | ShellPage::SelectedFile)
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
/// `consumed` 是控件已经处理掉。例外是卡片上的 Enter：框架把它当成点了一下卡片（只选中），它归的命令
/// 要在这里补上。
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
    // 等着按新的键时，按下的都拿来当新的键，不触发它原来的命令；焦点去了输入框就让它打字。
    if let Some(capture) = capturing(model).filter(|_| !typing) {
        // 控件吃掉的键是在用那个控件，例如用 Tab 走到另一条再按回车。正在等的这一条自己的按钮例外：
        // 焦点本来就在它上面，回车对它没有别的意思，默认用回车的命令才换得回来。
        if consumed && !keys_page::on_key(document, capture.command) {
            return Vec::new();
        }
        return KeyCombo::of(key)
            .filter(|combo| !key.repeat && !combo.is_tab())
            .filter(|combo| !combo.is_escape() || !escape_cancels(model))
            .map(|combo| ShellMessage::Command(CommandMessage::KeyPressed(combo)))
            .into_iter()
            .collect();
    }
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
    let Some((combo, command)) = KeyCombo::of(key).filter(|_| !key.repeat).and_then(|combo| {
        let command = bindings::command_for(&model.settings, &combo)?;
        Some((combo, command))
    }) else {
        return Vec::new();
    };
    let scope = command.entry().scope;
    // 有能关的一层时 Escape 先关那一层，选择留着。
    if command == Command::ClearSelection && escape_layer(model).is_some() {
        return Vec::new();
    }
    let on_card = combo.is_enter() && place == FocusPlace::Card;
    if (consumed && !on_card)
        || (typing
            && !(matches!(scope, Scope::Typing | Scope::Global) && combo.safe_while_typing()))
        || (scope == Scope::List && place == FocusPlace::Elsewhere)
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
        CommandMessage::OpenKeys => {
            cancel_capture(model);
            model.page = ShellPage::Keys;
        }
        CommandMessage::Run(command) => {
            let Some(messages) = command.messages(model) else {
                eprintln!("Nana 现在用不了「{}」", command.entry().label);
                return;
            };
            for message in messages {
                model.reduce(message);
            }
        }
        CommandMessage::CaptureKey(command) => bindings::begin_capture(model, command),
        CommandMessage::KeyPressed(combo) => bindings::take_key(model, combo),
        CommandMessage::RestoreKeys => bindings::restore(model),
    }
}

#[cfg(test)]
mod keys_tests;
#[cfg(test)]
mod tests;
