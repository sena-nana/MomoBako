//! 侧栏视图：仓库头、文件管理分组和底部入口。
//!
//! 结构：仓库头 → 状态 → 快捷方式 → 快捷访问 → 动作 → 播放集 →
//! 文件夹 → 智能文件夹，底部是设置、拓展、任务和日志。文件夹树、仓库弹层和对话框在子模块里。
//! 状态是全局状态区（`status.rs`）：最近一次失败（要提醒的结果用警告色），没有时是忙碌行，再没有时是刷新文件夹树的
//! 同步进度。
//!
//! 侧栏常驻：树只建一次，文字、当前态、禁用和计数按 [`SidebarSignals`] 绑定；可有可无的分组、
//! 说明和角标用 `.visible`，节点留着、不占布局；列表用带键的 `each`。事件处理器只发意图消息，
//! 参数是建行时就定下的编号，或者点击时现读的信号。

use std::sync::Arc;

use nana_ui::icons_tabler::{
    ALERT_CIRCLE, ALERT_TRIANGLE, ARCHIVE, BOOKMARK, CLIPBOARD_LIST, CLOCK_HOUR_3, FILE, LIST_TREE,
    LOADER_2, LOGS, PLAYER_PLAY, PLUS, PUZZLE, REFRESH, SETTINGS, TAG, TRASH,
};
use nana_ui::runtime::view::{
    AnyView, El, IntoView, Item, SidebarFrameElExt, Signal, Store, StoreList, StorePath, callout,
    each, fields, progress, spinner, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, IconButton, LengthSpec, ListItem, PointerHoverChanged, RadiusTier,
    RovingFocusGroup, SemanticColorRole, SidebarFrame, Stack, StatusTone,
};
use nana_ui::{ButtonKind, Icon};
use nana_ui_core::{ControlSize, SpacingRole, SpacingStep, SquareSize, TextWeight};

use super::SidebarMessage;
use super::duplicates;
use super::hot::HotSignals;
use super::input::InputMessage;
use super::player_view::key_part;
use super::player_view::mini::{Place, mini_player};
use super::sidebar::ShortcutId;
use super::status::StatusLine;
use super::view_part_sidebar::project::{
    FooterView, NavView, PlaylistGroup, PlaylistRow, PlaylistRowStoreFields, QuickRow, QuickTarget,
    SidebarSignals, playlist_key,
};
use super::{ShellMessage, WorkspacePanel};

mod collections;
mod dialogs;
pub(super) mod parts;
mod popover;
pub(super) mod tags_row;
mod tree;

pub(crate) use collections::{collection_menu, collection_row_key};
pub use dialogs::{
    folder_delete_dialog, folder_dialog, playlist_create_dialog, repository_delete_dialog,
    smart_delete_dialog, smart_folder_dialog,
};
pub(crate) use popover::RepositoryPopoverView;
pub use popover::repository_popover;
pub use tree::folder_menu;
pub(crate) use tree::folder_row_key;

use crate::theme_map::tiers::text_line_px;
use crate::theme_map::tiers::{self, Edge, Height, Square};
use nana_ui::runtime::view::css;
use parts::{
    FooterLook, NavLook, PlayBase, bound_hint, footer_button, footer_popover, group_header,
    group_title, nav_row, tree_action, tree_action_titled,
};

/// 六个快捷方式，顺序也是 [`NavView::shortcuts`] 的顺序。
const SHORTCUTS: [ShortcutId; 6] = [
    ShortcutId::All,
    ShortcutId::Uncategorized,
    ShortcutId::Untagged,
    ShortcutId::Recent,
    ShortcutId::Continue,
    ShortcutId::Trash,
];

/// 播放集 Store 里的一行。
type PlaylistItem = Item<Store<Vec<PlaylistRow>>, String, PlaylistRow>;

/// 实况侧栏。内边距上下 `Lg`、左右 `Md`（默认 10px 8px），各块之间没有额外间距。
/// 资源区比侧栏宽度少一条发丝间隙（见 `render::workbench`），右内边距同样扣掉这一条，
/// 内容盒仍是 8..宽度-8。
pub fn sidebar_frame() -> SidebarFrame {
    let mut frame = SidebarFrame::new().gap(0.0);
    let layout = Arc::make_mut(&mut frame.style.layout);
    tiers::padding(layout, &Edge::Y, SpacingStep::Lg);
    tiers::padding(layout, &[Edge::Left], SpacingStep::Md);
    let gap = super::render::WORKBENCH_GAP_PX;
    layout.padding_right = Some(LengthSpec::Px(tiers::space_px(SpacingStep::Md) - gap));
    layout.theme.padding_right = Some(tiers::space_expr(SpacingStep::Md).offset(-gap));
    frame
}

/// 常驻侧栏：仓库头、分组和底部入口，放进工作区的资源区。底部入口亮不亮读热信号里的底栏悬停。
///
/// 三个槽位的根节点（仓库头外框、分组外的滚动区、底部入口行）上不放绑定：侧栏外框装配时给它们
/// 打布局补丁，带绑定的根节点重投影会把补丁冲掉。
pub(crate) fn sidebar(signals: SidebarSignals, hot: HotSignals) -> AnyView {
    widget(sidebar_frame())
        .top(sidebar_switcher(&signals))
        .body(sidebar_sections(signals))
        .footer(
            widget(Stack::column(0.0).width(LengthSpec::Fill)).children((
                mini_player(signals.mini, hot.position, Place::Sidebar, || true),
                sidebar_footer(signals.footer, signals.tasks, hot.footer_hover),
            )),
        )
        .into_any()
}

/// 仓库头那一块：仓库头（打开仓库弹层的触发器，见 [`popover::repository_switcher`]），下面一条分隔线。
fn sidebar_switcher(signals: &SidebarSignals) -> AnyView {
    let switcher =
        popover::repository_switcher(signals.head, signals.repository, signals.popover_slot);
    let top = Stack::column(0.0).with_layout(|layout| {
        tiers::padding(layout, &[Edge::Bottom], SpacingStep::Md);
        crate::theme_map::tiers::border_side(layout, Edge::Bottom, 1);
    });
    let mut top_style = top.node_style();
    top_style.set_border(Some(SemanticColorRole::BorderSoft));
    widget(top.style(top_style))
        .children((widget(Stack::column(0.0).with_layout(|layout| {
            tiers::padding(layout, &Edge::X, SpacingStep::Xxs);
        }))
        .children((switcher,)),))
        .into_any()
}

/// 文件管理区：状态、快捷方式、快捷访问、动作、播放集、文件夹和智能文件夹，分组间 `Lg` 档（默认 10px）。
/// 没有内容的分组藏起来，不占间距。
///
/// 整块是一个方向键分组：上下键从快捷方式一直走到智能文件夹，只停在行上。开合三角和行、标题上的
/// 小按钮各自成组（[`parts::side_controls`]），上下键跳过它们，Tab 照样能到。
fn sidebar_sections(signals: SidebarSignals) -> AnyView {
    widget(
        Stack::column(0.0)
            .gap_step(SpacingStep::Lg)
            .with_layout(|layout| {
                tiers::padding(layout, &[Edge::Right], SpacingStep::Xxs);
            }),
    )
    .roving_focus(RovingFocusGroup::vertical())
    .children((
        status_line(signals.status),
        shortcut_group(signals.nav),
        quick_access_group(signals.quick, signals.nav),
        actions_group(signals.nav),
        playlist_group(signals.playlists, signals.playlist_rows),
        tree::folder_group(signals.folders, signals.folder_rows, signals.collections),
        tree::smart_group(signals.smart, signals.smart_rows),
    ))
    .into_any()
}

/// 侧栏顶部的全局状态区：有失败时是错误提示条，
/// 要提醒的结果是警告色的提示条，没有这两样、在读资源库或素材详情时是忙碌行（转圈加
/// 「正在同步仓库状态」），再没有时是刷新文件夹树的同步进度，都没有时整块藏起来、
/// 不占间距。四块都留着，按投影互换。
fn status_line(status: Signal<StatusLine>) -> AnyView {
    (
        notice_bar(status, false),
        notice_bar(status, true),
        busy_line(status),
        progress_line(status),
    )
        .into_any()
}

/// 失败条或提醒条：NanaUI 的提示条（`callout`），失败是危险色调，提醒是警告色调，文案可以折行。
/// 外面套一层带键的容器，按投影藏起来时不占间距。
fn notice_bar(status: Signal<StatusLine>, warning: bool) -> AnyView {
    let message = move || {
        status.with(|status| match status {
            StatusLine::Failure(message) if !warning => message.clone(),
            StatusLine::Warning(message) if warning => message.clone(),
            _ => String::new(),
        })
    };
    let (icon, tone, key) = if warning {
        (
            ALERT_TRIANGLE,
            StatusTone::Warning,
            "sidebar-status-warning",
        )
    } else {
        (ALERT_CIRCLE, StatusTone::Danger, "sidebar-status")
    };
    widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .with_layout(state_margin),
    )
    .visible(move || {
        status.with(|status| match status {
            StatusLine::Failure(_) => !warning,
            StatusLine::Warning(_) => warning,
            _ => false,
        })
    })
    .children((callout(icon, tone, message),))
    .key(key)
    .into_any()
}

/// 同步进度：上面一行是这一步的文案和靠右的弱色百分比，下面是 NanaUI 的进度条（`progress`）。
fn progress_line(status: Signal<StatusLine>) -> AnyView {
    let progress_of = move || {
        status.with(|status| match status {
            StatusLine::Progress { label, percent } => (label.clone(), *percent),
            _ => (String::new(), 0),
        })
    };
    let (label, percent) = progress_of();
    let mut text = text_line_px(
        parts::label_text(
            label,
            12.0,
            TextWeight::Regular,
            Some(SemanticColorRole::Muted),
        ),
        18.0,
    );
    {
        let layout = Arc::make_mut(&mut text.style.layout);
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.min_width = Some(LengthSpec::Px(0.0));
    }
    let head = widget(
        Stack::row(0.0)
            .gap_step(SpacingStep::Md)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill),
    )
    .children((
        widget(text)
            .prop::<String, fields::text::value>(move || progress_of().0)
            .key("sidebar-status-progress-label"),
        widget(text_line_px(
            parts::label_text(
                format!("{percent}%"),
                12.0,
                TextWeight::Regular,
                Some(SemanticColorRole::Faint),
            ),
            18.0,
        ))
        .prop::<String, fields::text::value>(move || format!("{}%", progress_of().1))
        .key("sidebar-status-progress-percent"),
    ));
    widget(
        Stack::column(0.0)
            .gap_step(SpacingStep::Sm)
            .width(LengthSpec::Fill)
            .padding_step(SpacingStep::Md, SpacingStep::Sm)
            .with_layout(state_margin),
    )
    .visible(move || status.with(|status| matches!(status, StatusLine::Progress { .. })))
    .children((
        head,
        progress(100.0)
            .value(move || f64::from(progress_of().1))
            .key("sidebar-status-progress-bar"),
    ))
    .key("sidebar-status-progress")
    .into_any()
}

/// 忙碌行：NanaUI 的转圈（`spinner`）带正在做什么，撑满侧栏宽。
/// 转圈自己也跟着藏起来：藏起来的转圈停掉动画，不为看不见的一圈让宿主一直醒着。
fn busy_line(status: Signal<StatusLine>) -> AnyView {
    let busy = move || status.with(|status| matches!(status, StatusLine::Busy(_)));
    let doing = move || {
        status.with(|status| match status {
            StatusLine::Busy(doing) => std::sync::Arc::<str>::from(*doing),
            _ => "".into(),
        })
    };
    widget(
        Stack::row(0.0)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_height(LengthSpec::Px(30.0))
            .with_layout(|layout| {
                tiers::padding(layout, &Edge::X, SpacingStep::Md);
                state_margin(layout);
            }),
    )
    .visible(busy)
    .children((spinner()
        .label(doing)
        .visible(busy)
        .key("sidebar-status-spinner"),))
    .key("sidebar-status-busy")
    .into_any()
}

/// 状态区上下各留 `Xxs` 档（默认 2px）。
fn state_margin(layout: &mut nana_ui_core::LayoutStyle) {
    tiers::margin(layout, &Edge::Y, SpacingStep::Xxs);
}

/// 六个快捷方式，无标题，「重复的」插在回收站前面。「继续」没有未完成的条目时不写 0。当前项 `--accent-soft` 底、强调色，缺失仓库时整组禁用。
fn shortcut_group(nav: Signal<NavView>) -> AnyView {
    let mut rows = SHORTCUTS
        .into_iter()
        .enumerate()
        .map(|(index, id)| {
            let look = move || {
                nav.with(|nav| {
                    let (count, active) = nav.shortcuts[index];
                    NavLook {
                        active,
                        disabled: nav.locked,
                        count: Some(count).filter(|count| id != ShortcutId::Continue || *count > 0),
                    }
                })
            };
            nav_row(
                id.label(),
                Some(shortcut_icon(id)),
                look,
                format!("shortcut-{}", shortcut_key(id)),
                move |cx| {
                    cx.dispatch_program_all(sidebar_message(SidebarMessage::SelectShortcut(id)));
                },
            )
        })
        .collect::<Vec<_>>();
    // 「标签」「重复的」依次排在回收站上面。
    rows.insert(rows.len() - 1, tags_row::tags_row(nav));
    rows.insert(rows.len() - 1, duplicates::nav::row(nav));
    widget(Stack::column(0.0).gap_step(SpacingStep::Xxs))
        .children(rows)
        .key("sidebar-shortcuts")
        .into_any()
}

/// 快捷方式图标（lucide）：archive、folder-tree、tag、clock-3、step-forward、trash-2。
fn shortcut_icon(id: ShortcutId) -> Icon {
    match id {
        ShortcutId::All => ARCHIVE,
        ShortcutId::Uncategorized => LIST_TREE,
        ShortcutId::Untagged => TAG,
        ShortcutId::Recent => CLOCK_HOUR_3,
        ShortcutId::Continue => super::player_view::icons::STEP_FORWARD,
        ShortcutId::Trash => TRASH,
    }
}

fn shortcut_key(id: ShortcutId) -> &'static str {
    match id {
        ShortcutId::All => "all",
        ShortcutId::Uncategorized => "uncategorized",
        ShortcutId::Untagged => "untagged",
        ShortcutId::Recent => "recent",
        ShortcutId::Continue => "continue",
        ShortcutId::Trash => "trash",
    }
}

/// 快捷访问：仓库摘要里的书签。智能文件夹用书签图标，文件用文件图标，其余用目录图标。
/// 没有书签时整组藏起来。
fn quick_access_group(quick: Signal<Vec<QuickRow>>, nav: Signal<NavView>) -> AnyView {
    let rows = each(quick, QuickRow::clone, move |row: QuickRow| {
        let icon = match row.target {
            QuickTarget::SmartFolder => BOOKMARK,
            QuickTarget::File => FILE,
            QuickTarget::Folder => LIST_TREE,
        };
        let look = move || {
            nav.with(|nav| NavLook {
                active: false,
                disabled: nav.locked,
                count: None,
            })
        };
        let id = row.id.clone();
        nav_row(
            &row.label,
            Some(icon),
            look,
            format!("quick-access-{}", key_part(&row.id)),
            move |cx| {
                cx.dispatch_program_all(sidebar_message(SidebarMessage::OpenQuickAccess(
                    id.clone(),
                )));
            },
        )
    })
    .css(css! { gap: theme(space-xxs); });
    group(
        group_header(
            widget(group_title("快捷访问")).into_any(),
            Vec::new(),
            "quick-access-header",
        ),
        vec![rows.into_any()],
    )
    .visible(move || quick.with(|rows| !rows.is_empty()))
    .into_any()
}

/// 仓库动作入口。有动作时才出现，右侧是动作数量。
fn actions_group(nav: Signal<NavView>) -> AnyView {
    let look = move || {
        nav.with(|nav| NavLook {
            active: nav.actions_active,
            disabled: nav.locked,
            count: Some(nav.actions),
        })
    };
    let row = nav_row(
        "动作",
        Some(CLIPBOARD_LIST),
        look,
        "sidebar-actions".into(),
        |cx| {
            cx.dispatch_program_all(ShellMessage::SetWorkspacePanel(WorkspacePanel::Actions));
        },
    );
    group(
        group_header(
            widget(group_title("动作")).into_any(),
            Vec::new(),
            "actions-header",
        ),
        vec![widget(Stack::column(0.0)).children((row,)).into_any()],
    )
    .visible(move || nav.with(|nav| nav.actions > 0))
    .into_any()
}

/// 一个侧栏分组：标题和正文，间距 `Xs` 档（默认 4px）。正文里藏起来的块不占间距。
pub(super) fn group(header: AnyView, body: Vec<AnyView>) -> El<Stack, Vec<AnyView>> {
    let mut children = vec![header];
    children.extend(body);
    widget(Stack::column(0.0).gap_step(SpacingStep::Xs)).children(children)
}

/// 播放集分组。标题可点开合，默认收起；收起时只留标题。
fn playlist_group(state: Signal<PlaylistGroup>, rows: Store<Vec<PlaylistRow>>) -> AnyView {
    let tools = vec![
        tree_action(
            PLUS,
            "新建播放集",
            "playlist-create",
            move || state.with(|state| state.create_locked),
            |cx| {
                cx.dispatch_program_all(ShellMessage::OpenPlaylistDialog);
            },
        )
        .into_any(),
    ];
    let hint = bound_hint(
        move || state.with(|state| state.hint.filter(|_| state.expanded)),
        "playlist-hint",
    );
    let list = rows
        .keyed(playlist_key)
        .each(playlist_row)
        .css(css! { gap: theme(space-sm); })
        .key("playlist-list")
        .visible(move || state.with(|state| state.expanded && state.hint.is_none()));
    group(
        group_header(playlist_title(state), tools, "playlist-header"),
        vec![hint, list.into_any()],
    )
    .into_any()
}

/// 「播放集」标题按钮的无障碍名：说明下一步动作。
fn playlist_toggle_label(expanded: bool) -> &'static str {
    if expanded {
        "收起播放集"
    } else {
        "展开播放集"
    }
}

/// 「播放集」标题按钮：标题加个数，点一下展开或收起。
fn playlist_title(state: Signal<PlaylistGroup>) -> AnyView {
    let initial = state.get_untracked();
    let mut count_text = parts::label_text(
        initial.count.to_string(),
        11.0,
        TextWeight::Bold,
        Some(SemanticColorRole::Muted),
    );
    Arc::make_mut(&mut count_text.style.layout)
        .text_ext
        .letter_spacing = Some(0.0);
    let content = widget(
        Stack::row(0.0)
            .gap_step(SpacingStep::Sm)
            .align(AlignSpec::Center),
    )
    .children((
        widget(group_title("播放集")),
        widget(count_text).prop::<String, fields::text::value>(move || {
            state.with(|state| state.count.to_string())
        }),
    ));
    let mut style = parts::row_style(
        Height::Px(24.0),
        None,
        None,
        Some(SpacingStep::Sm),
        parts::ActiveTone::Accent,
        false,
    );
    {
        let layout = Arc::make_mut(&mut style.layout);
        layout.width = Some(LengthSpec::Shrink);
        layout.flex_grow = Some(0.0);
    }
    style.set_foreground(Some(SemanticColorRole::Faint));
    style.interaction.hovered.foreground = Some(SemanticColorRole::Faint);
    style.interaction.pressed.foreground = Some(SemanticColorRole::Faint);
    widget(ListItem::new(playlist_toggle_label(initial.expanded)).style(style))
        .prop::<String, fields::list_item::label>(move || {
            state.with(|state| playlist_toggle_label(state.expanded).to_string())
        })
        .content(content)
        .key("playlist-toggle")
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(sidebar_message(SidebarMessage::TogglePlaylists))
        })
        .into_any()
}

/// 展开后的一个播放集：名称、「播放器 · N 项」，右侧播放和删除。当前播放集 `--accent-soft` 底。
/// 名称、项数、当前态和能否播放按这一行的 Store 字段原地改。
fn playlist_row(item: PlaylistItem) -> AnyView {
    let row = item.get_untracked();
    let id = row.playlist_id;
    let mut name = parts::label_text(
        row.name.clone(),
        13.0,
        TextWeight::Semibold,
        Some(SemanticColorRole::Text),
    )
    .truncating();
    Arc::make_mut(&mut name.style.layout).width = Some(LengthSpec::Fill);
    let mut meta = parts::label_text(
        row.meta,
        11.0,
        TextWeight::Regular,
        Some(SemanticColorRole::Muted),
    )
    .truncating();
    Arc::make_mut(&mut meta.style.layout).width = Some(LengthSpec::Fill);
    let mut main_style = parts::row_style(
        Height::Px(42.0),
        Some(SpacingStep::Md),
        Some(SpacingStep::Md),
        None,
        parts::ActiveTone::Accent,
        false,
    );
    {
        let layout = Arc::make_mut(&mut main_style.layout);
        layout.direction = Some(nana_ui_core::FlexDirection::Column);
        layout.align_items = AlignSpec::Start;
        layout.justify_content = nana_ui::runtime::JustifySpec::Center;
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.width = Some(LengthSpec::Px(0.0));
    }
    main_style.interaction.selected = main_style.interaction.hovered;
    let open_id = id.clone();
    let main = widget(ListItem::new(row.name).style(main_style))
        .prop::<String, fields::list_item::label>(item.name())
        .content(
            widget(Stack::column(0.0).width(LengthSpec::Fill)).children((
                widget(name).prop::<String, fields::text::value>(item.name()),
                widget(meta).prop::<String, fields::text::value>(item.meta()),
            )),
        )
        .key(format!("playlist-open-{}", key_part(&id)))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(sidebar_message(SidebarMessage::OpenSidebarPlaylist(
                open_id.clone(),
            )));
        });
    let play_id = id.clone();
    let remove_id = id.clone();
    let actions = parts::side_controls(
        Stack::row(0.0)
            .gap_step(SpacingRole::IconTools)
            .align(AlignSpec::Center),
    )
    .children((
        // 悬停提示是「播放」，无障碍名是「播放播放集」。
        tree_action_titled(
            PLAYER_PLAY,
            "播放播放集",
            "播放",
            "playlist-play",
            move || !item.playable().get(),
            move |cx| {
                cx.dispatch_program_all(sidebar_message(SidebarMessage::Gap(
                    super::sidebar::GapMessage::PlayPlaylist(play_id.clone()),
                )));
            },
        )
        .prop::<bool, PlayBase>(move || item.active().get()),
        danger_tree_action_titled(TRASH, "删除播放集", "删除", move |cx| {
            cx.dispatch_program_all(sidebar_message(SidebarMessage::Gap(
                super::sidebar::GapMessage::RemovePlaylist(remove_id.clone()),
            )));
        }),
    ));
    widget(
        Stack::bar(0.0)
            .gap_step(SpacingStep::Sm)
            .align(AlignSpec::Center)
            .padding_step(SpacingStep::Xs, SpacingStep::Xs)
            .radius(RadiusTier::Md),
    )
    .background(move || item.active().get().then_some(SemanticColorRole::AccentSoft))
    .children((main, actions))
    .key(format!("playlist-item-{}", key_part(&id)))
    .into_any()
}

/// 危险的标题工具：悬停换浅红底。
/// 悬停提示和无障碍名用同一句。
pub(super) fn danger_tree_action(
    icon: Icon,
    label: &'static str,
    on_activate: impl Fn(&mut nana_ui::runtime::ViewContext<IconButton>) + Send + 'static,
) -> AnyView {
    danger_tree_action_titled(icon, label, label, on_activate)
}

/// 危险的标题工具，悬停提示和读屏名分开。
///
/// 播放集行的删除：读屏名是「删除播放集」，悬停提示是「删除」。
pub(super) fn danger_tree_action_titled(
    icon: Icon,
    label: &'static str,
    tip: &'static str,
    on_activate: impl Fn(&mut nana_ui::runtime::ViewContext<IconButton>) + Send + 'static,
) -> AnyView {
    let mut button = IconButton::new(icon, label)
        .size(ControlSize::Medium)
        .kind(ButtonKind::Danger)
        .with_tooltip(tip);
    button.style = parts::icon_button_style(
        Square::Tier(SquareSize::IconButton),
        RadiusTier::Xs,
        SemanticColorRole::Faint,
        None,
    );
    button.style.interaction.hovered.background = Some(SemanticColorRole::DangerSoftHover);
    button.style.interaction.hovered.foreground = Some(SemanticColorRole::Danger);
    widget(button.colors_from_style())
        .on_cx(move |_, _: &Activate, cx| on_activate(cx))
        .into_any()
}

/// 设置、拓展、任务和日志。当前入口 `--accent-soft` 底，其余平时半透明（`parts::FOOTER_DIM`），悬停底栏时淡入到 1。
/// 任务入口外面套一层定位用的行，有任务时右上角显示数量角标，没有时角标藏起来。
fn sidebar_footer(
    footer: Signal<FooterView>,
    tasks_view: Signal<super::admin::TaskPopoverView>,
    hover: Signal<bool>,
) -> AnyView {
    let look = move |active: fn(&FooterView) -> bool| {
        move || {
            footer.with(|footer| FooterLook {
                active: active(footer),
                highlight: false,
            })
        }
    };
    let tasks = move || {
        footer.with(|footer| FooterLook {
            active: footer.tasks_open,
            highlight: footer.tasks > 0,
        })
    };
    let task_lit = parts::footer_lit(tasks, hover);
    let task = widget(Stack::row(0.0).with_layout(move |layout| {
        layout.position = nana_ui_core::PositionSpec::Relative;
        layout.opacity = Some(parts::footer_opacity(task_lit()));
    }))
    .prop::<bool, parts::FooterLit>(task_lit)
    .animate(parts::footer_fade())
    .children((
        footer_popover(
            CLIPBOARD_LIST,
            "任务",
            "footer-tasks",
            tasks,
            move || tasks_view.with(|view| view.open),
            super::admin::task_panel(tasks_view),
            |open, cx| {
                cx.dispatch_program_all(ShellMessage::Admin(
                    super::admin::AdminMessage::TaskPopoverToggled(open),
                ));
            },
        ),
        task_badge(footer),
    ));
    // 整排接住悬停：停在按钮之间的空隙里也算在底栏上。
    widget(
        Stack::row(0.0)
            .gap_step(SpacingRole::IconTools)
            .align(AlignSpec::Center)
            .hittable(),
    )
    .key("sidebar-footer")
    .on_cx(|_, event: &PointerHoverChanged, cx| {
        cx.dispatch_program_all(ShellMessage::Input(InputMessage::FooterHover(
            event.hovered,
        )));
    })
    .children((
        footer_button(
            SETTINGS,
            "设置",
            "footer-settings",
            look(|footer| footer.settings),
            hover,
            |cx| {
                cx.dispatch_program_all(ShellMessage::OpenSettings);
            },
        ),
        footer_button(
            PUZZLE,
            "拓展",
            "footer-extensions",
            look(|footer| footer.extensions),
            hover,
            |cx| {
                cx.dispatch_program_all(ShellMessage::SetWorkspacePanel(
                    WorkspacePanel::Extensions,
                ));
            },
        ),
        task,
        footer_button(
            LOGS,
            "日志",
            "footer-logs",
            look(|footer| footer.logs),
            hover,
            |cx| {
                cx.dispatch_program_all(ShellMessage::SetWorkspacePanel(WorkspacePanel::Logs));
            },
        ),
    ))
    .into_any()
}

/// 任务入口右上角的数量角标：12px 高、胶囊形强调色底、左右 `Xxs` 档内边距、9px 粗体。
fn task_badge(footer: Signal<FooterView>) -> AnyView {
    let count = footer.with_untracked(|footer| footer.tasks);
    widget(
        Stack::row(0.0)
            .align(AlignSpec::Center)
            .justify(nana_ui::runtime::JustifySpec::Center)
            .surface(SemanticColorRole::Accent)
            .radius(RadiusTier::Full)
            .with_layout(|layout| {
                layout.position = nana_ui_core::PositionSpec::Absolute;
                layout.offset_top = Some(LengthSpec::Px(2.0));
                layout.offset_right = Some(LengthSpec::Px(2.0));
                layout.min_width = Some(LengthSpec::Px(12.0));
                layout.height = Some(LengthSpec::Px(12.0));
                tiers::padding(layout, &Edge::X, SpacingStep::Xxs);
                layout.pointer_events = Some(nana_ui_core::PointerEventsSpec::None);
            }),
    )
    .visible(move || footer.with(|footer| footer.tasks > 0))
    .children((widget(text_line_px(
        parts::label_text(
            count.to_string(),
            9.0,
            TextWeight::Bold,
            Some(SemanticColorRole::AccentText),
        ),
        12.0,
    ))
    .prop::<String, fields::text::value>(move || footer.with(|footer| footer.tasks.to_string())),))
    .key("footer-task-badge")
    .into_any()
}

/// 加载中的刷新按钮换成转圈图标。
pub(super) fn refresh_icon(loading: bool) -> Icon {
    if loading { LOADER_2 } else { REFRESH }
}

pub(super) fn sidebar_message(message: SidebarMessage) -> ShellMessage {
    ShellMessage::Sidebar(message)
}
