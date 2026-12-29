//! 全壳共用的 Nana 标题栏。
//!
//! 结构：左侧折叠侧栏按钮，侧栏收起时后面跟着正在播放的一条；中间是搜索框（`finder_view.rs`），
//! 条件和筛选都在它里面；右边是文件页的「添加」（不在文件列表时藏着）。
//! 窗口按钮用 `AppTitleBar` 自带的自定义控件：指针点击由 Nana 宿主执行（关闭经 `close_requested`
//! 走关闭确认），键盘和读屏的激活由这里接到同一套窗口动作。

use nana_ui_core::{ControlSize, SpacingStep, SquareSize};

use crate::theme_map::tiers::{self, Square};

use nana_ui::Icon;
use nana_ui::icons_tabler::{LAYOUT_SIDEBAR_LEFT_COLLAPSE, LAYOUT_SIDEBAR_LEFT_EXPAND};
use nana_ui::runtime::view::{AppTitleBarSlotsElExt, FieldWrite, IntoView, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, AppTitleBar, AppTitleBarControls, Entity, IconButton, LengthSpec,
    RadiusTier, RuntimeDocument, SemanticColorRole, StableNodeId, Stack,
};

use super::ShellMessage;
use super::files_view::{self, AddSignals};
use super::finder_view;
use super::hot::{HotSignals, TitleSignals};
use super::player_view::mini::{Place, mini_player};
use super::sidebar_view::parts;

/// 中间一列两边各有一份主题的 `Xxl` 内边距，按它把搜索框的宽度让出来。
const CENTER_WIDTH: f32 = finder_view::WIDTH + tiers::space_px(SpacingStep::Xxl) * 2.0;
/// 侧栏开关的边长：和搜索框一样高的小号控件档（默认 28 见方）。
const CONTROL_EDGE: Square = Square::Tier(SquareSize::Control(ControlSize::Small));

/// 左侧侧栏开关，中间搜索框。窗口控件槽保持打开。
///
/// 标题栏是常驻骨架的一部分：侧栏开关的图标和说明按 `signals` 绑定。拖着东西时跟着指针的图和字
/// 按窗口定位，要盖住侧栏和主区，也挂在这里。事件处理器只发消息，不捕获状态。
pub(super) fn title_bar(
    signals: TitleSignals,
    hot: &HotSignals,
    add: AddSignals,
) -> impl IntoView + use<> {
    widget(
        AppTitleBar::new("MomoBako")
            .show_window_controls(true)
            .native_controls(false)
            .center_width(CENTER_WIDTH),
    )
    .leading(
        widget(
            Stack::fill_row(0.0)
                .align(AlignSpec::Center)
                .min_width(LengthSpec::Px(0.0)),
        )
        .children((
            widget(chrome_button(LAYOUT_SIDEBAR_LEFT_COLLAPSE, "折叠侧边栏"))
                .prop::<bool, SidebarToggleField>(signals.collapsed)
                .key("sidebar-toggle")
                .on_cx(|_, _: &Activate, cx| {
                    cx.dispatch_program_all(ShellMessage::ToggleSidebar);
                }),
            mini_player(signals.mini, hot.position, Place::TitleBar, move || {
                signals.collapsed.get()
            }),
            super::drag_look::floating(hot.drag_pile, hot.drop_tip),
        )),
    )
    .trailing(files_view::add_menu(add))
    .center(finder_view::finder(signals.finder))
}

/// 侧栏开关的图标和说明：收起时是「展开侧边栏」，展开时是「折叠侧边栏」。
fn sidebar_toggle_look(collapsed: bool) -> (Icon, &'static str) {
    if collapsed {
        (LAYOUT_SIDEBAR_LEFT_EXPAND, "展开侧边栏")
    } else {
        (LAYOUT_SIDEBAR_LEFT_COLLAPSE, "折叠侧边栏")
    }
}

/// 侧栏开关的图标、无障碍名和提示，跟着侧栏是否收起。
pub(crate) struct SidebarToggleField;

impl FieldWrite<IconButton, bool> for SidebarToggleField {
    const FIELD: &'static str = "IconButton.icon+label+tooltip";

    fn write(target: &mut IconButton, collapsed: bool) {
        let (icon, label) = sidebar_toggle_look(collapsed);
        target.icon = icon;
        target.label = label.into();
        if let Some(tooltip) = &mut target.tooltip {
            tooltip.label = label.into();
        }
    }

    fn differs(target: &IconButton, collapsed: &bool) -> bool {
        let (icon, label) = sidebar_toggle_look(*collapsed);
        target.icon != icon
            || &*target.label != label
            || target
                .tooltip
                .as_ref()
                .is_some_and(|tooltip| &*tooltip.label != label)
    }
}

/// 标题栏图标按钮：小号控件见方（默认 28）、`--radius-sm`、`--text-muted`，悬停 `--bg-hover`。
/// 侧栏开关从不停用，所以没有停用的样子；要停用时得照所在底色写 `interaction.disabled`，
/// `colors_from_style` 的按钮 NanaUI 不会替它淡化。
fn chrome_button(icon: Icon, label: &'static str) -> IconButton {
    let mut button = IconButton::new(icon, label)
        .size(ControlSize::Large)
        .with_tooltip(label);
    button.style =
        parts::icon_button_style(CONTROL_EDGE, RadiusTier::Sm, SemanticColorRole::Muted, None);
    button.colors_from_style()
}

/// 把标题栏的三个窗口按钮接上窗口动作，供键盘和读屏激活。
///
/// 指针点击由 Nana 宿主直接执行；这里发出的是同一套绝对命令（最大化按当前窗口状态取最大化或还原），
/// 和宿主重复时结果不变。按钮由 Nana 在组装标题栏时创建，视图闭包里拿不到节点，所以挂载后按按钮组的
/// 次序登记：最小化、最大化/还原、关闭，和宿主的映射一致；不按会随框架文案表变化的无障碍名称匹配。
pub(super) fn bind_window_controls(
    document: &mut RuntimeDocument,
) -> Result<(), nana_ui::runtime::FrameworkError> {
    let buttons = window_control_buttons(document);
    if buttons.iter().any(Option::is_none) {
        eprintln!("Nana 标题栏窗口控件不全：{buttons:?}");
    }
    let actions = [
        super::WindowAction::Minimize,
        super::WindowAction::ToggleMaximize,
        super::WindowAction::Close,
    ];
    for (id, action) in buttons
        .into_iter()
        .zip(actions)
        .filter_map(|(id, action)| Some((id?, action)))
    {
        let entity = Entity::<IconButton>::from_stable_id(id);
        if let Err(error) = document.context_mut().on_keyed(
            entity,
            "momobako-window",
            move |_, _: &Activate, cx| {
                cx.dispatch_program_all(ShellMessage::WindowAction(action));
            },
        ) {
            eprintln!("Nana 窗口控件没有接上点击：{error}");
        }
    }
    Ok(())
}

/// 标题栏按钮组里的最小化、最大化/还原、关闭三个按钮。
///
/// 按钮组写明了节点就用它，否则按子节点次序取，和 Nana 宿主认按钮的规则一致。找不到的位置是 `None`。
fn window_control_buttons(document: &RuntimeDocument) -> [Option<StableNodeId>; 3] {
    let context = document.context();
    let world = context.world();
    let Some(bar) = world
        .nodes_of_component(
            document.document(),
            crate::component_type::<nana_ui::runtime::AppTitleBar>(),
        )
        .next()
    else {
        eprintln!("Nana 文档里没有标题栏，窗口按钮没有接上");
        return [None; 3];
    };
    let Some(controls) = context
        .read(Entity::<AppTitleBar>::from_stable_id(bar), |bar| {
            bar.controls
        })
        .ok()
        .flatten()
    else {
        eprintln!("Nana 标题栏还没有窗口按钮组");
        return [None; 3];
    };
    let explicit = context
        .read(
            Entity::<AppTitleBarControls>::from_stable_id(controls),
            |group| [group.minimize, group.maximize, group.close],
        )
        .unwrap_or([None; 3]);
    if explicit.iter().any(Option::is_some) {
        return explicit;
    }
    let children = world
        .node(controls)
        .map(|node| node.children)
        .unwrap_or_default();
    [
        children.first().copied(),
        children.get(1).copied(),
        children.get(2).copied(),
    ]
}
