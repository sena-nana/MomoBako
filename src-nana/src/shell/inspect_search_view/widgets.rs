//! 搜索面板和更多条件共用的小部件：文字、计数胶囊、筛选芯片和工具按钮。
//!
//! 筛选芯片是 NanaUI 的 `Chip`，尺寸跟着主题的小号控件。
//! 计数胶囊 26px，更多条件按钮 28px。结果芯片是只显示的 NanaUI 标签，见 `inspect_library.rs`。
//! 颜色只用语义角色。

use std::sync::Arc;

use nana_ui::runtime::view::{El, IntoProp, fields, widget};
use nana_ui::runtime::{
    Button, Chip, LengthSpec, NodeStyle, SemanticColorRole, SemanticPaint, Text,
    TextHorizontalAlignment,
};
use nana_ui_core::{
    ControlHeight, ControlPadding, ControlSize, LineHeightSpec, LineRole, RadiusTier,
    SemanticColorMix, TextWeight,
};

use crate::theme_map::tiers;

/// 行高倍数 1.55。
pub(crate) const LINE_RATIO: f32 = 1.55;
/// 筛选芯片、计数胶囊和分组标签的高度 26：控件档里没有这个高度，照写像素。
pub(crate) const CONTROL_HEIGHT: f32 = 26.0;
/// 更多条件「清除」「关闭」「应用」按钮的高度档：小号控件。
const BAR_BUTTON_SIZE: ControlSize = ControlSize::Small;
/// 更多条件按钮的高度（默认主题）。
pub(crate) const BAR_BUTTON_HEIGHT: f32 = BAR_BUTTON_SIZE.height_in(nana_ui::theme::UI_METRICS);

/// 控件上的行高：按钮、输入框自带主题的行盒令牌，写数值行高不生效，这里直接取它们实际画出来的行盒档。
fn control_line(layout: &mut nana_ui_core::LayoutStyle) {
    tiers::line(layout, LineRole::Line);
}

/// 按给定字号、字重和行高排一段文字。
pub(crate) fn label(
    content: impl Into<String>,
    size: f32,
    weight: TextWeight,
    role: SemanticColorRole,
) -> Text {
    let mut node =
        crate::theme_map::typed_text(Text::new(content.into()), size, weight).color(role);
    node.style.text_horizontal_alignment = TextHorizontalAlignment::Start;
    let role = node.style.type_role_step();
    let layout = Arc::make_mut(&mut node.style.layout);
    match role {
        // 行高按字号档的倍数写，主题换字阶时一起变。
        Some(role) => tiers::line_ratio(layout, role, LINE_RATIO),
        None => layout.line_height = Some(LineHeightSpec::Relative(LINE_RATIO)),
    }
    node
}

/// 能按列宽折行的文字，路径和摘要用它。
pub(crate) fn wrapping_label(
    content: impl Into<String>,
    size: f32,
    weight: TextWeight,
    role: SemanticColorRole,
) -> Text {
    let mut node = label(content, size, weight, role);
    let layout = Arc::make_mut(&mut node.style.layout);
    layout.width = Some(LengthSpec::Fill);
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.white_space = nana_ui_core::WhiteSpaceSpec::Normal;
    layout.text_ext.line_break = Some(nana_ui_core::LineBreakSpec::Anywhere);
    layout.text_ext.overflow_wrap = Some(nana_ui_core::OverflowWrapSpec::Anywhere);
    node
}

/// 绑定文字：`value` 是常量、信号或闭包，其余版式照 `node`。
pub(crate) fn bound(node: Text, value: impl IntoProp<String>) -> El<Text> {
    widget(node).prop::<String, fields::text::value>(value)
}

/// 筛选芯片：NanaUI 的 `Chip`，选中态由调用方绑 `selected`。
pub(crate) fn chip(content: &str) -> Chip {
    Chip::new(content)
}

/// 更多条件按钮：小号控件高、左右取标准控件内边距档的透明按钮，按钮正文档字号、中等字重、正文色。
/// 悬停是 `--bg-hover`。禁用时文字按主题的停用不透明度档混进更多条件底色：不透明度要按 sRGB 合成，
/// 直接给半透明文字会被渲染器按线性空间合成得更亮，所以先混成不透明色。
pub(crate) fn bar_button(content: &str, disabled: bool) -> Button {
    let button = Button::new(content).disabled(disabled);
    let mut style = button.style.clone();
    clear_control_metrics(&mut style);
    {
        let layout = Arc::make_mut(&mut style.layout);
        fixed_height(layout, BAR_BUTTON_HEIGHT);
        control_inset(layout);
        control_line(layout);
    }
    style.set_control_height(Some(ControlHeight::Exact(BAR_BUTTON_SIZE)));
    style.set_control_padding_x(Some(ControlPadding::Standard));
    style.set_radius(Some(RadiusTier::Sm));
    ghost_paint(&mut style);
    style.interaction.disabled = SemanticPaint {
        foreground_mix: Some(SemanticColorMix::new(
            SemanticColorRole::Text,
            SemanticColorRole::Surface,
            crate::theme_map::tiers::DISABLED_OPACITY,
        )),
        ..SemanticPaint::default()
    };
    button.style(style)
}

/// 行内的展开、收起：和芯片同高，强调色文字，没有底。
pub(crate) fn link_button(content: &str) -> Button {
    let mut button = bar_button(content, false);
    fixed_height(Arc::make_mut(&mut button.style.layout), CONTROL_HEIGHT);
    button.style.set_control_height(None);
    let accent = Some(SemanticColorRole::Accent);
    button.style.set_foreground(accent);
    button.style.interaction.hovered.foreground = accent;
    button.style.interaction.pressed.foreground = accent;
    button
}

/// 按钮左右内边距：标准控件内边距档（默认 10）。
fn control_inset(layout: &mut nana_ui_core::LayoutStyle) {
    crate::theme_map::tiers::control_padding_x(layout, ControlPadding::Standard);
}

/// 透明底、正文色，悬停 `--bg-hover`、按下 `--bg-active`。
fn ghost_paint(style: &mut NodeStyle) {
    style.set_foreground(Some(SemanticColorRole::Text));
    style.set_background(None);
    style.set_border(None);
    style.interaction.hovered = SemanticPaint {
        foreground: Some(SemanticColorRole::Text),
        background: Some(SemanticColorRole::Hover),
        ..SemanticPaint::default()
    };
    style.interaction.pressed = SemanticPaint {
        foreground: Some(SemanticColorRole::Text),
        background: Some(SemanticColorRole::Active),
        ..SemanticPaint::default()
    };
    style.interaction.disabled = SemanticPaint::default();
}

/// 固定高度：去掉控件尺寸档位推出的最小高和上下内边距。
/// 宽度按文字量出来，不再按省略号截断，免得量宽和绘制的亚像素差把「添加」画成「…」。
fn fixed_height(layout: &mut nana_ui_core::LayoutStyle, height: f32) {
    layout.height = Some(LengthSpec::Px(height));
    layout.min_height = Some(LengthSpec::Px(height));
    layout.max_height = Some(LengthSpec::Px(height));
    layout.padding_top = Some(LengthSpec::Px(0.0));
    layout.padding_bottom = Some(LengthSpec::Px(0.0));
    layout.text_overflow_ellipsis = false;
}

/// 换成手写尺寸时，不再让控件尺寸档位改写高度和左右内边距。
/// 档位和主题表达式存在同一处，要先清档位再写自己的尺寸，反过来会把刚写的控件档一起清掉。
fn clear_control_metrics(style: &mut NodeStyle) {
    style.set_control_height(None);
    style.set_control_padding_x(None);
    style.set_control_padding_y(None);
}
