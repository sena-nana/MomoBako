//! 浮层块：对话框、弹层和右键菜单，同一时刻最多显示一层。
//!
//! 浮层层（[`layer`]）在骨架挂载时直接交给 AppShell 的 `.overlay(..)`，之后一直在；各块是它的
//! 子节点。AppShell 盯着它的子节点：有没隐藏的子节点时挡住下面的点击，空了就放开，增删子节点
//! 不用重新装配。
//!
//! 按 [`OverlayIdentity`] 换块：身份是「现在是哪一种浮层」加上这种浮层结构上的变化（文件对话框的
//! 种类、仓库弹层的页、右键菜单的目标和落点）。身份不变时浮层常驻：打开期间内容变了，只经各浮层
//! 登记的会话（[`session::OverlaySession`]）写信号、改绑定的字段，不重挂。
//!
//! 对话框都从统一框架 [`dialog`] 建：NanaUI `Dialog` / `ConfirmDialog` 常驻在自己的 `OverlayHost`
//! 下，靠 `open` 开合，焦点和无障碍交给框架，关闭手势只发关闭消息。换块时旧的一块经会话写
//! `open = false`，留在浮层层里放退场，放完（宿主清掉激活）以后由 [`OverlayPart::sweep`] 卸掉；
//! 新的一块同时放进来、写 `open = true`。旧块先写、新块后写，刷新时先关旧的再开新的，新对话框
//! 记下的「打开前的焦点」是旧对话框还回去的那一个。弹层和菜单没有退场，换下就卸。右键菜单是 NanaUI
//! `AnchoredActionMenu`，也挂在自己的 `OverlayHost` 下：放进浮层层以后经会话激活，换下时经宿主收起
//! 再卸，浮层层随即不再挡住页面。每种浮层的入口函数在 [`overlay_branch`] 里登记。
//!
//! 仓库弹层是例外：它是侧栏仓库头上的 NanaUI `Popover`，各页的块不进浮层层，放进弹层面板里的
//! 那一格（[`OverlaySignals::popover_slot`]），浮层层这时空着、不挡点击。换页、会话和焦点归还照常。

use nana_ui::runtime::view::{AnyView, IntoView, NodeRef, widget};
use nana_ui::runtime::{
    AppContext, FrameworkError, MountedView, RuntimeDocument, StableNodeId, Stack,
};

use super::ShellViewModel;
use super::remount_state;
use super::sidebar::PopoverMode;
use super::view_part::{BodyMode, PartCx, PartId, ShellPart, Swap, first_root, mount_detached};

pub(crate) mod dialog;
pub(crate) mod session;

use session::OverlaySession;

/// 现在显示哪一种浮层。顺序就是同时打开时谁显示在上面：前面的显示，后面的等它关掉。
///
/// 关闭确认最先：用户在关窗口，不管停在哪个页面都要看得到。其后照原来浮层槽位里的先后，
/// 对话框在弹层和右键菜单之前。文件页的导出和文件对话框原来画在主区里、压在整个浮层槽位下面，
/// 所以排在最后。
///
/// Escape 先关显示着的那一层：显示着的对话框已经激活，运行时把 Escape 交给它、发它自己的关闭
/// 请求，全局 Escape 不再发；显示着的右键菜单同样已经激活，Escape 由框架交给它；显示着的是仓库弹层时
/// NanaUI 的 `Popover` 自己收下 Escape（提交中不收，全局 Escape 停在它这一层）。等着的对话框不会先被关掉。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum OverlayKey {
    /// 关闭确认。
    CloseConfirm,
    /// 命令面板。
    CommandPalette,
    /// 处理文件夹。
    FolderDelete,
    /// 删除智能文件夹。
    SmartDelete,
    /// 删除资源库。
    RepositoryDelete,
    /// 删除插件。
    PluginDelete,
    /// 确认插件提出的改动。
    PluginActions,
    /// 新建播放集。
    PlaylistCreate,
    /// 来源下载的「选择目标资源库」。
    DownloadTarget,
    /// 新建或重命名文件夹。
    FolderDialog,
    /// 新建或编辑智能文件夹。
    SmartFolderDialog,
    /// 仓库切换、添加和云盘表单弹层。
    RepositoryPopover,
    /// 文件夹行的右键菜单。
    FolderMenu,
    /// 合集行的右键菜单。
    CollectionMenu,
    /// 文件条目的右键菜单。
    EntryMenu,
    /// 「继续」里一行的右键菜单。
    ContinueMenu,
    /// 导出选中的或者整个资源库。
    ExportDialog,
    /// 文件页的对话框：重命名、新建、复制、移动、导入和硬链接确认。
    FileDialog,
    /// 全屏看图。
    ImageFull,
}

impl OverlayKey {
    /// 按 ViewModel 取当前浮层；没有时为 `None`。条件和各入口函数返回 `Some` 的条件一致。
    pub(crate) fn of(model: &ShellViewModel) -> Option<Self> {
        let sidebar = &model.sidebar;
        let key = if model.input.pending_close {
            Self::CloseConfirm
        } else if model.commands.palette_open {
            Self::CommandPalette
        } else if sidebar.folder_delete_open() {
            Self::FolderDelete
        } else if sidebar.smart_delete_open() {
            Self::SmartDelete
        } else if !model.workspace.dialogs.is_empty() {
            Self::RepositoryDelete
        } else if model.admin.pending_delete.is_some() {
            Self::PluginDelete
        } else if super::plugin_ui::confirming(model) {
            Self::PluginActions
        } else if model.playlist_dialog_open {
            Self::PlaylistCreate
        } else if model.admin.download_target.is_some() {
            Self::DownloadTarget
        } else if sidebar.folder_dialog.open {
            Self::FolderDialog
        } else if sidebar.smart_draft.open {
            Self::SmartFolderDialog
        } else if sidebar.popover != PopoverMode::Closed {
            Self::RepositoryPopover
        } else if sidebar.folder_menu.is_some() {
            Self::FolderMenu
        } else if model.collections.menu.is_some() {
            Self::CollectionMenu
        } else if model.files.entry_menu.is_some() {
            Self::EntryMenu
        } else if model.continues.menu.is_some() {
            Self::ContinueMenu
        } else if model.take.export.dialog.is_some() {
            Self::ExportDialog
        } else if model.files.dialog != super::files::FileDialog::Closed {
            Self::FileDialog
        } else if model.image_view.is_full() {
            Self::ImageFull
        } else {
            return None;
        };
        Some(key)
    }

    /// 模态的对话框（NanaUI `Dialog` / `ConfirmDialog`）：打开时框架把焦点拿进去、关上时还到打开前的
    /// 位置。弹层、右键菜单和命令面板不是。
    pub(crate) fn modal(self) -> bool {
        !matches!(
            self,
            Self::CommandPalette
                | Self::RepositoryPopover
                | Self::FolderMenu
                | Self::CollectionMenu
                | Self::EntryMenu
                | Self::ContinueMenu
                | Self::ImageFull
        )
    }
}

/// 浮层块的身份：哪一种浮层，加上必须换块才跟得上的结构。身份不变时浮层常驻。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OverlayIdentity {
    pub key: OverlayKey,
    /// 结构：文件对话框的种类（硬链接确认还有没有下一条）、仓库弹层的页、右键菜单的目标和落点。
    /// 别的浮层结构固定，是空串。
    structure: String,
}

impl OverlayIdentity {
    pub(crate) fn of(model: &ShellViewModel) -> Option<Self> {
        let key = OverlayKey::of(model)?;
        let structure = match key {
            // 硬链接确认在队列空了的那一刻没有内容，有了下一条时要重新建。
            OverlayKey::FileDialog => format!(
                "{:?}:{}",
                model.files.dialog,
                model.files.current_hardlink().is_some()
            ),
            OverlayKey::RepositoryPopover => format!("{:?}", model.sidebar.popover),
            OverlayKey::FolderMenu => model
                .sidebar
                .folder_menu
                .as_ref()
                .map(|menu| format!("{}@{},{}", menu.path, menu.x, menu.y))
                .unwrap_or_default(),
            OverlayKey::CollectionMenu => model
                .collections
                .menu
                .as_ref()
                .map(|menu| format!("{}@{},{}", menu.collection_id, menu.x, menu.y))
                .unwrap_or_default(),
            OverlayKey::EntryMenu => entry_menu_structure(model),
            OverlayKey::ContinueMenu => model
                .continues
                .menu
                .as_ref()
                .map(|menu| format!("{}@{},{}", menu.asset_id, menu.x, menu.y))
                .unwrap_or_default(),
            // 候选在打开时定下；换了一批候选（关上又开了另一次）就换块。
            OverlayKey::DownloadTarget => model
                .admin
                .download_target
                .as_ref()
                .map(|pick| {
                    pick.candidates
                        .iter()
                        .map(|candidate| candidate.repo_id.as_str())
                        .collect::<Vec<_>>()
                        .join("|")
                })
                .unwrap_or_default(),
            _ => String::new(),
        };
        Some(Self { key, structure })
    }
}

/// 文件右键菜单的结构：目标、落点，以及目标还在不在列表里（不在时菜单没有内容，槽位空着）。
fn entry_menu_structure(model: &ShellViewModel) -> String {
    let Some(menu) = model.files.entry_menu.as_ref() else {
        return String::new();
    };
    let present = super::files_view::entry_menu_card_key(model).is_some();
    format!("{}@{},{}:{present}", menu.path, menu.x, menu.y)
}

/// 一种浮层的内容。弹层带开合动效，对话框的开合动效由框架负责；入口函数在自己的模块里，
/// 建的时候把会话登记给 [`session::register`]。文件右键菜单的条目已经不在列表里时没有内容，
/// 浮层层保持空着。
pub(crate) fn overlay_branch(key: OverlayKey, model: &ShellViewModel) -> Option<AnyView> {
    match key {
        OverlayKey::CloseConfirm => super::input::close_prompt(model),
        OverlayKey::CommandPalette => super::command_palette::command_palette(model),
        OverlayKey::FolderDelete => super::sidebar_view::folder_delete_dialog(model),
        OverlayKey::SmartDelete => super::sidebar_view::smart_delete_dialog(model),
        OverlayKey::RepositoryDelete => super::sidebar_view::repository_delete_dialog(model),
        OverlayKey::PluginDelete => super::admin::plugin_delete_dialog(model),
        OverlayKey::PluginActions => super::plugin_ui::actions_dialog(model),
        OverlayKey::PlaylistCreate => super::sidebar_view::playlist_create_dialog(model),
        OverlayKey::DownloadTarget => super::admin::download_target_dialog(model),
        OverlayKey::FolderDialog => super::sidebar_view::folder_dialog(model),
        OverlayKey::SmartFolderDialog => super::sidebar_view::smart_folder_dialog(model),
        OverlayKey::RepositoryPopover => super::sidebar_view::repository_popover(model),
        OverlayKey::FolderMenu => super::sidebar_view::folder_menu(model),
        OverlayKey::CollectionMenu => super::sidebar_view::collection_menu(model),
        OverlayKey::EntryMenu => super::files_view::entry_menu(model),
        OverlayKey::ContinueMenu => super::route_continue::menu(model),
        OverlayKey::ExportDialog => super::workspace_dialogs::export_dialog(model),
        OverlayKey::FileDialog => super::workspace_dialogs::file_dialog(model),
        OverlayKey::ImageFull => super::image_view::image_full(model),
    }
}

/// 浮层层：AppShell overlay 槽位里常驻的容器，各块是它的子节点。AppShell 给它打铺满窗口的
/// 布局补丁，有没隐藏的子节点时让它挡住下面的点击；补丁只在 AppShell 投影时写，所以它上面
/// 不放绑定。各块自己铺满它（对话框绝对定位铺满，弹层是撑满的一列）。
pub(crate) fn layer(node: NodeRef) -> AnyView {
    widget(Stack::column(0.0))
        .node_ref(node)
        .key("shell-overlay")
        .into_any()
}

/// 浮层层里的一块：挂出来的内容和它登记的会话。
struct Block {
    view: MountedView,
    sessions: Vec<Box<dyn OverlaySession>>,
}

impl Block {
    /// 要换下：告诉每个会话，有会话要放退场时返回真。每个会话都要通知到。
    fn hide(&mut self, context: &mut AppContext) -> bool {
        self.sessions
            .iter_mut()
            .fold(false, |waits, session| session.hide(context) || waits)
    }

    fn settled(&self, context: &AppContext) -> bool {
        self.sessions.iter().all(|session| session.settled(context))
    }
}

/// 浮层块用到的两个节点引用，在骨架的挂载闭包里建。
#[derive(Clone, Copy)]
pub(crate) struct OverlaySignals {
    /// 浮层层，骨架挂好后指向 AppShell 的 overlay 槽位。
    pub layer: NodeRef,
    /// 仓库弹层面板里的一格，和侧栏共用（`SidebarSignals::popover_slot`）；侧栏建好后才指向节点。
    pub popover_slot: NodeRef,
}

/// 浮层块。
pub(crate) struct OverlayPart {
    layer: NodeRef,
    popover_slot: NodeRef,
    identity: Option<OverlayIdentity>,
    /// 现在显示的这块。
    current: Option<Block>,
    /// 换下来还在放退场的对话框，按换下的先后；放完由 [`Self::sweep`] 卸掉。
    leaving: Vec<Block>,
}

impl OverlayPart {
    /// 每帧收尾（和每次整体同步）调用：卸掉放完退场的块；现在这块照 ViewModel 该开着，宿主自己
    /// 关掉了对话框时重新声明打开。
    pub(crate) fn sweep(&mut self, context: &mut AppContext) {
        self.drop_settled(context);
        if let Some(current) = &mut self.current {
            for session in &mut current.sessions {
                session.show(context);
            }
        }
    }

    /// 卸掉放完退场的块：卸载把它们从浮层层里删掉，AppShell 跟着重新判断挡不挡点击。卸载失败只记
    /// 日志，这块不再留着。
    fn drop_settled(&mut self, context: &mut AppContext) {
        let mut index = 0;
        while index < self.leaving.len() {
            if !self.leaving[index].settled(context) {
                index += 1;
                continue;
            }
            let block = self.leaving.remove(index);
            if let Err(error) = block.view.unmount(context) {
                eprintln!("Nana 卸掉放完退场的浮层失败：{error}");
            }
        }
    }

    /// 还有换下来、没放完退场的块。准备帧据此一直要帧，直到卸掉它们。
    pub(crate) fn leaving(&self) -> bool {
        !self.leaving.is_empty()
    }

    /// 现在显示的是哪一层；没有浮层时为 `None`。输入法组合延后换块时还是换块前的那一层。
    pub(crate) fn identity(&self) -> Option<&OverlayIdentity> {
        self.identity.as_ref()
    }

    /// 浮层层节点；骨架还没挂上时为 `None`。
    pub(crate) fn layer_id(&self) -> Option<StableNodeId> {
        self.layer.get_untracked()
    }

    /// 浮层层的子节点排成：还在放退场的块在前，现在这块在最后、画在最上面。现在这块是仓库弹层的页时
    /// 它放进弹层面板里的那一格，不进浮层层。省掉的子节点（换下就卸的弹层）由 `reconcile_children`
    /// 停放，随后卸掉。侧栏还没建（主区独占）时那一格不在，仓库弹层的页停放着，记日志。
    fn place(&self, context: &mut AppContext) -> Result<(), FrameworkError> {
        let Some(layer) = self.layer.get_untracked() else {
            eprintln!("Nana 浮层层还没有挂上，浮层块放不进去");
            return Err(FrameworkError::InvalidInput);
        };
        let roots = |block: &Block| block.view.roots().to_vec();
        let in_popover = self
            .identity
            .as_ref()
            .is_some_and(|identity| identity.key == OverlayKey::RepositoryPopover);
        let current = self.current.iter().flat_map(roots).collect::<Vec<_>>();
        let mut children = self.leaving.iter().flat_map(roots).collect::<Vec<_>>();
        let popover = if in_popover {
            current
        } else {
            children.extend(current);
            Vec::new()
        };
        context.reconcile_children(layer, &children)?;
        match self.popover_slot.get_untracked() {
            Some(slot) => context.reconcile_children(slot, &popover).map(|_| ()),
            None if !popover.is_empty() => {
                eprintln!("Nana 侧栏还没有建，仓库弹层的页放不进仓库头的弹层");
                Ok(())
            }
            None => Ok(()),
        }
    }
}

impl ShellPart for OverlayPart {
    const ID: PartId = PartId::Overlay;
    type Signals = OverlaySignals;

    fn signals(_: &ShellViewModel) -> Self::Signals {
        OverlaySignals {
            layer: nana_ui::runtime::view::node_ref(),
            popover_slot: nana_ui::runtime::view::node_ref(),
        }
    }

    fn new(signals: Self::Signals) -> Self {
        Self {
            layer: signals.layer,
            popover_slot: signals.popover_slot,
            identity: None,
            current: None,
            leaving: Vec::new(),
        }
    }

    fn root(&self) -> Option<StableNodeId> {
        first_root(self.current.as_ref().map(|block| &block.view))
    }

    /// 浮层不跟工作台排法走。
    fn mount(
        &mut self,
        cx: &mut PartCx<'_>,
        model: &ShellViewModel,
        _: BodyMode,
    ) -> Result<Swap, FrameworkError> {
        self.remount(cx, model)
    }

    /// 打开期间的变化都经会话写进信号。换下的块不再跟着 ViewModel 走。
    fn sync(&mut self, model: &ShellViewModel) {
        if let Some(current) = &mut self.current {
            for session in &mut current.sessions {
                session.write(model);
            }
        }
    }

    /// 只有身份变了（开、关、换了一种浮层或结构）才重挂。
    fn needs_remount(&self, model: &ShellViewModel) -> bool {
        OverlayIdentity::of(model) != self.identity
    }

    /// 换块：先挂好新的一块；旧的一块声明关上，要放退场的留在浮层层里，别的随这次换块卸掉；
    /// 新块放进浮层层以后再声明打开。旧块的焦点和滚动按键路径在新块里找回。
    fn remount(
        &mut self,
        cx: &mut PartCx<'_>,
        model: &ShellViewModel,
    ) -> Result<Swap, FrameworkError> {
        let identity = OverlayIdentity::of(model);
        self.drop_settled(cx.document.context_mut());
        let document_id = cx.document.document();
        let kept = self.current.as_ref().map(|block| {
            remount_state::capture(cx.document.context(), document_id, block.view.roots())
        });
        let mut sessions = Vec::new();
        let fresh = match &identity {
            Some(identity) => mount_detached(cx.document, cx.hot, Self::ID, || {
                let (view, collected) = session::collect(|| overlay_branch(identity.key, model));
                sessions = collected;
                view
            })?,
            None => None,
        };
        if self.current.is_some() || fresh.is_some() {
            cx.stats.remounts += 1;
        }
        let mut retired = None;
        if let Some(mut old) = self.current.take() {
            if old.hide(cx.document.context_mut()) {
                self.leaving.push(old);
            } else {
                retired = Some(old.view);
            }
        }
        self.current = fresh.map(|view| Block { view, sessions });
        self.identity = identity;
        let placed = self.place(cx.document.context_mut());
        if let Some(current) = &mut self.current {
            for session in &mut current.sessions {
                session.show(cx.document.context_mut());
            }
        }
        placed?;
        Ok(Swap::replace(
            retired,
            kept,
            self.current.as_ref().map(|block| &block.view),
        ))
    }

    /// 浮层换块要等组合结束的情形比别的块多一种：焦点在浮层里时换块会换掉输入框；焦点在别处
    /// （标题栏搜索框）时，新开的对话框一打开就把焦点拿走，同样打断组合。所以文档里任何一个
    /// 获得焦点的输入框还有预编辑时都延后，组合结束后的下一帧按最新状态换块。打开期间的变化
    /// 只写信号，不受影响。
    fn composing(&self, document: &RuntimeDocument) -> bool {
        let world = document.context().world();
        world
            .focused(document.document())
            .is_some_and(|focused| world.ime(focused).is_some_and(|ime| !ime.text.is_empty()))
    }
}

#[cfg(test)]
mod dialog_tests;
#[cfg(test)]
mod look_tests;
#[cfg(test)]
mod motion_tests;
#[cfg(test)]
mod popover_tests;
