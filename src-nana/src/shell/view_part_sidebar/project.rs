//! 常驻侧栏的投影和信号。
//!
//! [`SidebarView`] 是从 ViewModel 算出的侧栏要显示的全部东西，文案和列表都按显示的样子算好。
//! [`SidebarSignals`] 按「谁一起变、谁读它」拆开：仓库头、导航、快捷访问、三个分组的头部和底部入口
//! 各是一个信号；播放集、文件夹树和智能文件夹树的行放进按键对照的 Store，改一行只重跑读这一行的
//! 绑定。同步时只写变了的信号；列表经 `row_sync::sync_rows` 只删掉没了的行、插入新行、整行改写内容变了
//! 的行，顺序变了再排。

use crate::shell::admin::TaskPopoverView;
use crate::shell::sidebar_view::RepositoryPopoverView;
use crate::shell::sidebar_view::tags_row::TagsNav;
use nana_ui::runtime::view::{NodeRef, Signal, Store, node_ref, signal, store};

use super::super::collections::look::Look;
use super::super::collections::{self, Place, order};
use super::super::input::Placing;
use super::super::player_view::mini::MiniView;
use super::super::row_sync::sync_rows;
use super::super::sidebar::{SidebarFolder, SidebarSmartFolder};
use super::super::status::StatusLine;
use super::super::{LibraryCategory, ShellViewModel, WorkspacePanel};

/// 侧栏要显示的东西。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SidebarView {
    /// 顶部的全局状态区：最近一次失败，或者忙碌行。
    pub status: StatusLine,
    pub head: HeadView,
    pub nav: NavView,
    pub quick: Vec<QuickRow>,
    pub playlists: PlaylistGroup,
    pub playlist_rows: Vec<PlaylistRow>,
    pub folders: FolderGroup,
    pub folder_rows: Vec<FolderRow>,
    pub collections: Vec<CollectionRow>,
    pub smart: SmartGroup,
    pub smart_rows: Vec<SmartRow>,
    pub footer: FooterView,
    /// 最下面正在播放的一条。
    pub mini: MiniView,
    /// 「任务」弹层：开没开着和各行。
    pub tasks: TaskPopoverView,
    /// 仓库弹层：开没开着、提交中和面板宽。
    pub repository: RepositoryPopoverView,
}

/// 仓库头。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HeadView {
    /// 仓库头的名字，没有仓库时是「无资源库」。
    pub name: String,
}

/// 快捷方式和动作入口：计数、当前态，以及缺失仓库时整组禁用。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NavView {
    pub locked: bool,
    /// 六个快捷方式的计数和当前态，顺序是全部、未分类、未标签、最近使用、继续、回收站。
    pub shortcuts: [(usize, bool); 6],
    pub tags: TagsNav,
    /// 仓库动作数，0 时不显示动作分组。
    pub actions: usize,
    pub actions_active: bool,
    pub duplicates_active: bool,
}

/// 快捷访问的一行。书签没有会变的字段，键就是整行，内容变了整行重建。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct QuickRow {
    pub id: String,
    pub label: String,
    pub target: QuickTarget,
}

/// 快捷访问指向什么，决定行首图标。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum QuickTarget {
    SmartFolder,
    File,
    Folder,
}

/// 播放集分组的头部和正文。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PlaylistGroup {
    pub count: usize,
    pub expanded: bool,
    /// 没有仓库、仓库缺失或没有播放插件类型时不能新建。
    pub create_locked: bool,
    /// 展开后的空状态说明；有播放集可列时为 `None`，这时显示列表。
    pub hint: Option<&'static str>,
}

/// 播放集一行。键是播放集编号，其余字段原地改。字段不叫 `id`：`Item` 自己有同名方法。
#[derive(Clone, Debug, PartialEq, Store)]
pub(crate) struct PlaylistRow {
    pub playlist_id: String,
    pub name: String,
    /// 「播放器 · N 项」。当前点开的播放集按详情里实际的项数算。
    pub meta: String,
    pub active: bool,
    /// 有对应的播放插件。
    pub playable: bool,
}

/// 「文件夹和合集」分组的头部和正文。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FolderGroup {
    /// 有真实目录。虚拟条目来源没有，这一组只剩合集。
    pub folders: bool,
    /// 不能新建合集。
    pub collect_disabled: bool,
    pub create_disabled: bool,
    pub refresh_disabled: bool,
    /// 目录树读取中：刷新按钮换成转圈图标。
    pub loading: bool,
    /// 新建文件夹的父目录，也就是当前目录。处理器在点击时现读。
    pub parent: String,
    pub hint: Option<&'static str>,
    /// 显示目录树（不在回收站、有目录）。
    pub tree: bool,
}

/// 文件夹树展开后的一行。路径是身份；深度和有没有子目录决定行的结构，一起放进键，
/// 变了整行重建，其余字段原地改。
#[derive(Clone, Debug, PartialEq, Store)]
pub(crate) struct FolderRow {
    pub path: String,
    pub label: String,
    pub depth: u16,
    pub has_children: bool,
    pub expanded: bool,
    /// 当前目录。
    pub active: bool,
    /// 当前目录在这一支上：用打开的文件夹图标。
    pub branch: bool,
    /// 直属文件数。
    pub count: usize,
    /// 内部条目拖动的悬停正落在这个路径上：放置态高亮。
    pub drop_target: bool,
    /// 用户选的图标和颜色。
    pub look: Look,
}

/// 合集的一行，接在文件夹后面。键同文件夹树：编号加深度和有没有子级。
#[derive(Clone, Debug, PartialEq, Store)]
pub(crate) struct CollectionRow {
    pub collection_id: String,
    pub name: String,
    pub depth: u16,
    pub has_children: bool,
    pub expanded: bool,
    pub active: bool,
    pub count: usize,
    pub drop_target: bool,
    pub look: Look,
}

/// 智能文件夹分组的头部和正文。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SmartGroup {
    pub create_disabled: bool,
    /// 智能文件夹正在提交：行上的新建子级和编辑不可用。
    pub busy: bool,
    pub hint: Option<&'static str>,
}

/// 智能文件夹树展开后的一行。键同文件夹树：编号加深度和有没有子级。
#[derive(Clone, Debug, PartialEq, Store)]
pub(crate) struct SmartRow {
    pub smart_id: String,
    pub name: String,
    pub depth: u16,
    pub has_children: bool,
    pub expanded: bool,
    pub active: bool,
    pub branch: bool,
}

/// 底部入口：设置、拓展、日志哪个是当前入口，任务弹层开没开、有几个任务。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FooterView {
    pub settings: bool,
    pub extensions: bool,
    pub logs: bool,
    pub tasks_open: bool,
    pub tasks: usize,
}

/// 无仓库时各分组共用的说明。
const NO_REPOSITORY: &str = "先选择或添加一个资源库。";

impl SidebarView {
    /// 从 ViewModel 取侧栏的投影，各分组的取值规则都在这里。
    pub(crate) fn project(model: &ShellViewModel) -> Self {
        let workspace = &model.workspace;
        let sidebar = &model.sidebar;
        let repository = workspace.active_repository();
        let panel = workspace.panel;
        let has_repo = workspace.active_repo_id.is_some();
        let locked = model.navigation_locked();
        let settings = model.page.covers_workspace();
        let files = panel == WorkspacePanel::Files;
        let category = workspace.library_category;
        let counts = sidebar.counts;
        let no_players = model.playlist_players.is_empty();
        // 回收站只看当前面板。文件快照还可以停在回收站（Eagle 导入靠它写「当前目标不可导入。」），
        // 面板已经离开时侧栏回到默认资源库，不留下「回收站条目在主视图中管理。」。
        let trash = panel == WorkspacePanel::Trash;
        let real_folders = repository.is_none_or(|item| {
            let mut capabilities = item.capabilities.iter();
            !capabilities.any(|capability| capability == "virtual-entries")
        });
        let collected = !model.collections.list().is_empty();
        // 刷新按钮转圈：目录树在读，或者在读目录、在刷新文件夹树。
        let loading = sidebar.tree_loading || super::super::tree_sync::loading_file_browser(model);
        Self {
            status: StatusLine::project(model),
            head: HeadView {
                name: repository
                    .map(|item| item.name.clone())
                    .unwrap_or_else(|| "无资源库".into()),
            },
            nav: NavView {
                locked,
                shortcuts: [
                    (
                        counts.all,
                        lit_folder(model).is_some_and(|folder| folder.is_empty()),
                    ),
                    (
                        counts.uncategorized,
                        files && category == LibraryCategory::Uncategorized,
                    ),
                    (
                        counts.untagged,
                        files && category == LibraryCategory::Untagged,
                    ),
                    (counts.recent, files && category == LibraryCategory::Recent),
                    (model.continues.count(), panel == WorkspacePanel::Continue),
                    (counts.trash, panel == WorkspacePanel::Trash),
                ],
                tags: TagsNav::project(model),
                actions: model.admin.actions.len(),
                actions_active: panel == WorkspacePanel::Actions,
                duplicates_active: panel == WorkspacePanel::Duplicates,
            },
            quick: sidebar
                .quick_access
                .iter()
                .map(|shortcut| QuickRow {
                    id: shortcut.id.clone(),
                    label: shortcut.label.clone(),
                    target: match shortcut.target_kind.as_str() {
                        "smartFolder" => QuickTarget::SmartFolder,
                        "file" => QuickTarget::File,
                        _ => QuickTarget::Folder,
                    },
                })
                .collect(),
            playlists: PlaylistGroup {
                count: sidebar.playlists.len(),
                expanded: sidebar.playlists_expanded,
                create_locked: !has_repo || locked || no_players,
                hint: if !has_repo {
                    Some(NO_REPOSITORY)
                } else if locked {
                    Some("资源库修复后可继续使用播放集。")
                } else if !sidebar.playlists.is_empty() {
                    None
                } else if no_players {
                    Some("当前没有可用的播放插件类型。")
                } else {
                    Some("还没有播放集。")
                },
            },
            playlist_rows: playlist_rows(model),
            folders: FolderGroup {
                folders: real_folders,
                collect_disabled: !has_repo || locked,
                create_disabled: !has_repo || locked || model.files.mutating || trash,
                refresh_disabled: super::super::tree_sync::refresh_blocked(model),
                loading,
                parent: sidebar.current_directory.clone(),
                hint: if !has_repo {
                    Some(NO_REPOSITORY)
                } else if locked {
                    Some("资源库文件夹丢失，请先在主视图修复。")
                } else if !real_folders {
                    (!collected).then_some("还没有合集。")
                } else if trash {
                    (!loading).then_some("回收站条目在主视图中管理。")
                } else if sidebar.folders.is_empty() && !collected && !loading {
                    Some("当前仓库还没有子文件夹。")
                } else {
                    None
                },
                tree: real_folders && has_repo && !locked && !trash && !sidebar.folders.is_empty(),
            },
            folder_rows: folder_rows(model),
            collections: collection_rows(model),
            smart: SmartGroup {
                create_disabled: !has_repo || locked || sidebar.smart_draft.busy,
                busy: sidebar.smart_draft.busy,
                hint: if !has_repo {
                    Some(NO_REPOSITORY)
                } else if locked {
                    Some("资源库修复后可继续使用智能文件夹。")
                } else if sidebar.smart_folders.is_empty() {
                    Some("还没有智能文件夹。")
                } else {
                    None
                },
            },
            smart_rows: smart_rows(model),
            footer: FooterView {
                settings,
                extensions: !settings && panel == WorkspacePanel::Extensions,
                logs: !settings && panel == WorkspacePanel::Logs,
                tasks_open: model.admin.popover_open,
                tasks: model.task_rows().len(),
            },
            mini: MiniView::project(model),
            tasks: TaskPopoverView::project(model),
            repository: RepositoryPopoverView::project(model),
        }
    }
}

/// 播放集各行。当前点开、详情已读回的播放集按详情里的条目数显示项数。
fn playlist_rows(model: &ShellViewModel) -> Vec<PlaylistRow> {
    let listed = model
        .player
        .listed
        .as_ref()
        .map(|detail| (detail.playlist.playlist_id.as_str(), detail.items.len()));
    let playlist_panel = model.workspace.panel == WorkspacePanel::Playlist;
    model
        .sidebar
        .playlists
        .iter()
        .map(|playlist| {
            let count = listed
                .filter(|(id, _)| *id == playlist.id)
                .map(|(_, count)| count as i64)
                .unwrap_or(playlist.item_count);
            PlaylistRow {
                playlist_id: playlist.id.clone(),
                name: playlist.name.clone(),
                meta: format!("{} · {} 项", playlist.player_label, count),
                active: playlist_panel
                    && model.sidebar.active_playlist_id.as_deref() == Some(playlist.id.as_str()),
                playable: !super::super::player_view::playlist_plugin_missing(
                    model,
                    &playlist.player_type_id,
                ),
            }
        })
        .collect()
}

/// 侧栏里该亮的是哪个文件夹：文件页正看着的，或者按条件找时限在的那个。最外层是空文本，亮的是「全部」。
/// 看着合集、智能文件夹、别的分类和页面时没有，后面停着的目录不算。
fn lit_folder(model: &ShellViewModel) -> Option<String> {
    match model.workspace.panel {
        WorkspacePanel::Files if model.workspace.library_category == LibraryCategory::All => {
            Some(model.sidebar.current_directory.clone())
        }
        WorkspacePanel::SmartFolder => {
            model.sidebar.filter_view()?;
            match order::searched_place(model) {
                Some(Place::Folder(folder)) => Some(folder),
                Some(Place::Collection(_)) => None,
                None => Some(String::new()),
            }
        }
        _ => None,
    }
}

/// 文件夹树按显示顺序展开：每个目录一行，展开了的目录后面跟着它的子级。
fn folder_rows(model: &ShellViewModel) -> Vec<FolderRow> {
    fn walk(
        model: &ShellViewModel,
        lit: Option<&str>,
        folder: &SidebarFolder,
        depth: u16,
        rows: &mut Vec<FolderRow>,
    ) {
        // 系统文件拖过时悬停样子由 NanaUI 画在这一行上，这里只给内部条目拖动画放置态。
        let dragging = model.input.internal_active;
        let hover = model.input.hover_folder.clone();
        let sidebar = &model.sidebar;
        let expanded = sidebar
            .expanded_folders
            .iter()
            .any(|path| path == &folder.path);
        let active = lit == Some(folder.path.as_str());
        let has_children = !folder.children.is_empty();
        rows.push(FolderRow {
            path: folder.path.clone(),
            label: folder.label.clone(),
            depth,
            has_children,
            expanded,
            active,
            branch: active || lit.is_some_and(|lit| lit.starts_with(&format!("{}/", folder.path))),
            count: sidebar
                .folder_counts
                .get(&folder.path)
                .copied()
                .unwrap_or(0),
            drop_target: dragging && hover.as_deref() == Some(folder.path.as_str()),
            look: model.collections.look(&Place::Folder(folder.path.clone())),
        });
        if has_children && expanded {
            for child in &folder.children {
                walk(model, lit, child, depth + 1, rows);
            }
        }
    }
    let lit = lit_folder(model);
    let mut rows = Vec::new();
    for folder in &model.sidebar.folders {
        walk(model, lit.as_deref(), folder, 1, &mut rows);
    }
    rows
}

/// 合集按显示顺序展开，默认都开着。资源库缺失时和文件夹一样不列。
fn collection_rows(model: &ShellViewModel) -> Vec<CollectionRow> {
    if model.navigation_locked() || model.workspace.active_repo_id.is_none() {
        return Vec::new();
    }
    let state = &model.collections;
    let shown = collections::shown(model);
    let over = match &model.input.placing {
        Some(Placing::Collection { id, .. }) => Some(id.as_str()),
        _ => None,
    };
    let rows = state.rows().into_iter();
    rows.map(|row| {
        let id = row.item.collection_id.as_str();
        CollectionRow {
            collection_id: id.to_string(),
            name: row.item.name.clone(),
            depth: row.depth,
            has_children: row.has_children,
            expanded: !state.folded(id),
            active: shown == Some(id),
            count: row.item.count,
            drop_target: over == Some(id),
            look: Look::of(&row.item.icon, &row.item.color),
        }
    })
    .collect()
}

/// 智能文件夹树按显示顺序展开。包含当前智能文件夹的一支用打开的图标。
fn smart_rows(model: &ShellViewModel) -> Vec<SmartRow> {
    fn contains(folders: &[SidebarSmartFolder], id: &str) -> bool {
        folders
            .iter()
            .any(|folder| folder.id == id || contains(&folder.children, id))
    }
    fn walk(
        model: &ShellViewModel,
        folder: &SidebarSmartFolder,
        depth: u16,
        rows: &mut Vec<SmartRow>,
    ) {
        let sidebar = &model.sidebar;
        let active_id = sidebar.active_smart_folder_id.as_deref();
        let active = active_id == Some(folder.id.as_str());
        let expanded = sidebar
            .expanded_smart_folders
            .iter()
            .any(|id| id == &folder.id);
        let has_children = !folder.children.is_empty();
        rows.push(SmartRow {
            smart_id: folder.id.clone(),
            name: folder.name.clone(),
            depth,
            has_children,
            expanded,
            active,
            branch: active || active_id.is_some_and(|id| contains(&folder.children, id)),
        });
        if has_children && expanded {
            for child in &folder.children {
                walk(model, child, depth + 1, rows);
            }
        }
    }
    let mut rows = Vec::new();
    for folder in &model.sidebar.smart_folders {
        walk(model, folder, 1, &mut rows);
    }
    rows
}

/// 播放集行的键：编号。
pub(crate) fn playlist_key(row: &PlaylistRow) -> String {
    row.playlist_id.clone()
}

/// 文件夹行的键：路径、深度和有没有子目录。
pub(crate) fn folder_key(row: &FolderRow) -> (String, u16, bool) {
    (row.path.clone(), row.depth, row.has_children)
}

/// 合集行的键：编号、深度和有没有里面的合集。
pub(crate) fn collection_key(row: &CollectionRow) -> (String, u16, bool) {
    (row.collection_id.clone(), row.depth, row.has_children)
}

/// 智能文件夹行的键：编号、深度和有没有子级。
pub(crate) fn smart_key(row: &SmartRow) -> (String, u16, bool) {
    (row.smart_id.clone(), row.depth, row.has_children)
}

/// 常驻侧栏的信号。句柄是 `Copy` 的 id，值在骨架的挂载作用域里，侧栏整块重挂（收起再展开）时不重建。
#[derive(Clone, Copy)]
pub(crate) struct SidebarSignals {
    pub status: Signal<StatusLine>,
    pub head: Signal<HeadView>,
    pub nav: Signal<NavView>,
    pub quick: Signal<Vec<QuickRow>>,
    pub playlists: Signal<PlaylistGroup>,
    pub playlist_rows: Store<Vec<PlaylistRow>>,
    pub folders: Signal<FolderGroup>,
    pub folder_rows: Store<Vec<FolderRow>>,
    pub collections: Store<Vec<CollectionRow>>,
    pub smart: Signal<SmartGroup>,
    pub smart_rows: Store<Vec<SmartRow>>,
    pub footer: Signal<FooterView>,
    pub mini: Signal<MiniView>,
    pub tasks: Signal<TaskPopoverView>,
    pub repository: Signal<RepositoryPopoverView>,
    /// 仓库弹层面板里的那一格：浮层块把仓库弹层当前这一页挂进去（`view_part_overlay.rs`）。
    pub popover_slot: NodeRef,
}

impl SidebarSignals {
    /// 在当前作用域里建信号，初值是 `view`。只在骨架的挂载闭包里调用。
    pub(crate) fn new(view: SidebarView) -> Self {
        Self {
            status: signal(view.status),
            head: signal(view.head),
            nav: signal(view.nav),
            quick: signal(view.quick),
            playlists: signal(view.playlists),
            playlist_rows: store(view.playlist_rows),
            folders: signal(view.folders),
            folder_rows: store(view.folder_rows),
            collections: store(view.collections),
            smart: signal(view.smart),
            smart_rows: store(view.smart_rows),
            footer: signal(view.footer),
            mini: signal(view.mini),
            tasks: signal(view.tasks),
            repository: signal(view.repository),
            popover_slot: node_ref(),
        }
    }

    /// 骨架还在：信号所在的作用域没有被回收。Store 和信号同一个作用域。
    pub(crate) fn alive(&self) -> bool {
        self.head.defined_at().is_some()
    }

    /// 写入投影：信号只写变了的，列表按键对照着改。骨架已回收时只记日志。
    pub(crate) fn write(&self, view: SidebarView) {
        if !self.alive() {
            eprintln!("Nana 侧栏信号已随骨架回收，跳过写入");
            return;
        }
        self.status.try_set_if_changed(view.status);
        self.head.try_set_if_changed(view.head);
        self.nav.try_set_if_changed(view.nav);
        self.quick.try_set_if_changed(view.quick);
        self.playlists.try_set_if_changed(view.playlists);
        sync_rows(self.playlist_rows, playlist_key, view.playlist_rows);
        self.folders.try_set_if_changed(view.folders);
        sync_rows(self.folder_rows, folder_key, view.folder_rows);
        sync_rows(self.collections, collection_key, view.collections);
        self.smart.try_set_if_changed(view.smart);
        sync_rows(self.smart_rows, smart_key, view.smart_rows);
        self.footer.try_set_if_changed(view.footer);
        self.mini.try_set_if_changed(view.mini);
        self.tasks.try_set_if_changed(view.tasks);
        // 仓库弹层每次同步都重申（`set` 总会通知）：框架自己开合了而 ViewModel 没跟（提交中点了仓库头），
        // `open` 照 ViewModel 写回去；和弹层现在一样时绑定的 `differs` 拦下，不重投影。
        self.repository.set(view.repository);
    }
}

#[cfg(test)]
pub(super) mod tests;
