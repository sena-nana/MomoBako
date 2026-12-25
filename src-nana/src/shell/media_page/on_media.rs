//! 压在画面上的控件：左上角的圆钮、底下的深色带和里面的图标钮、进度线、中间的一句话，视频页和阅读页共用。
//!
//! 深浅主题一样，这一片里的控件从看图全屏那套深色取色。

use std::sync::Arc;

use nana_ui::Icon;
use nana_ui::icons_tabler::{ARROWS_DIAGONAL, ARROWS_DIAGONAL_MINIMIZE, CHEVRON_LEFT};
use nana_ui::runtime::view::{AnyView, El, IntoView, NodeRef, fields, untrack, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, BoxPaint, IconButton, JustifySpec, LayoutBox, LengthSpec, NodeStyle,
    PaintColor, PaintContext, Painter, RadiusTier, RangeField, SemanticColorRole, Stack,
};
use nana_ui_core::{
    ControlSize, PositionSpec, SemanticColorMix, SpacingStep, SquareSize, TextWeight,
};

use crate::shell::ShellMessage;
use crate::shell::field_bind::StyleField;
use crate::shell::files::FilesMessage;
use crate::shell::files_view::style::{self, row};
use crate::shell::image_view::{ImageViewMessage, cover, image_message};
use crate::shell::inspect_view::circle_path;
use crate::shell::page_track::control_style;
use crate::shell::sidebar_view::parts::icon_button_style;
use crate::theme_map::MEDIA_CHIP;
use crate::theme_map::tiers::{self, Edge, Height, Square};

/// 返回按钮离画面左上角多远。
const CORNER: SpacingStep = SpacingStep::Xxl;
/// 进度线的粗细，和拖动时那个圆点的直径。
pub(in crate::shell) const LINE: f32 = 4.0;
const KNOB: f32 = 12.0;

/// 左上角的「返回」。
pub(in crate::shell) fn back() -> AnyView {
    corner(
        widget(on_picture(CHEVRON_LEFT, "返回"))
            .key("inspect-back")
            .on_cx(|_, _: &Activate, cx| {
                cx.dispatch_program_all(ShellMessage::Files(FilesMessage::ExitPreview));
            }),
    )
}

/// 画面左上角。
fn corner(button: El<IconButton>) -> AnyView {
    widget(Stack::row(0.0).with_layout(|layout| {
        layout.position = PositionSpec::Absolute;
        tiers::offset(layout, &[Edge::Left, Edge::Top], CORNER);
    }))
    .children((button,))
    .into_any()
}

/// 压在画面上的圆钮。
fn on_picture(icon: Icon, label: &'static str) -> IconButton {
    let mut button = IconButton::new(icon, label)
        .size(ControlSize::Large)
        .with_tooltip(label);
    button.style = icon_button_style(
        Square::Tier(SquareSize::Control(ControlSize::Large)),
        RadiusTier::Full,
        SemanticColorRole::OnMedia,
        None,
    );
    button.style.interaction.hovered = Default::default();
    button.style.interaction.pressed = Default::default();
    button.style.interaction.focused = Default::default();
    button.style.painter = Some(Disc.into());
    button.colors_from_style()
}

/// 圆钮的底：深色正圆，悬停浅一档，键盘焦点描一圈。
#[derive(Clone, Copy, Debug)]
struct Disc;

impl Painter for Disc {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let state = cx.state();
        let disc = circle_path(cx.bounds());
        cx.fill_path(&disc, MEDIA_CHIP);
        if state.hovered || state.pressed {
            cx.fill_path(&disc, faded(0.18));
        }
        if state.focused {
            let width = cx.metrics().focus_ring.width;
            cx.stroke_path(&disc, width, SemanticColorRole::OnMedia);
        }
        cx.draw_default();
    }

    fn paint_key(&self) -> u64 {
        2
    }
}

/// 淡下来的画面字色。
fn faded(alpha: f32) -> PaintColor {
    PaintColor::Mix(SemanticColorMix::alpha(SemanticColorRole::OnMedia, alpha))
}

/// 控制条里的图标钮。
pub(in crate::shell) fn tool(icon: Icon, label: &str) -> IconButton {
    let mut button = IconButton::new(icon, label.to_string())
        .with_tooltip(label.to_string())
        .icon_size(16.0);
    button.style = control_style(SemanticColorRole::OnMedia);
    button.colors_from_style()
}

/// 进出全屏的钮。`focus` 有值时全屏打开就拿焦点。
pub(in crate::shell) fn screen(
    full: bool,
    can_full: impl Fn() -> bool + Send + 'static,
    focus: Option<NodeRef>,
) -> AnyView {
    let (icon, label, message) = if full {
        (
            ARROWS_DIAGONAL_MINIMIZE,
            "退出全屏",
            ImageViewMessage::LeaveFull,
        )
    } else {
        (ARROWS_DIAGONAL, "全屏", ImageViewMessage::EnterFull)
    };
    let mut button = widget(tool(icon, label))
        .prop::<bool, fields::icon_button::disabled>(move || !full && !can_full())
        .key("watch-full")
        .on_cx(move |_, _: &Activate, cx| cx.dispatch_program_all(image_message(message)));
    if let Some(target) = focus {
        button = button.node_ref(target);
    }
    button.into_any()
}

/// 画面底下的深色带：上面一条进度线，下面左右各一组。
pub(in crate::shell) fn band(
    progress: AnyView,
    left: Vec<AnyView>,
    right: Vec<AnyView>,
) -> AnyView {
    let group = |children: Vec<AnyView>| {
        widget(
            row(SpacingStep::Xs)
                .align(AlignSpec::Center)
                .grow(0.0)
                .shrink(0.0),
        )
        .children(children)
    };
    let tools = widget(
        row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .justify(JustifySpec::SpaceBetween)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((group(left), group(right)));
    widget(
        Stack::column(0.0)
            .hittable()
            .gap_theme(SpacingStep::Xs)
            .width(LengthSpec::Percent(100.0))
            .with_layout(|layout| {
                layout.position = PositionSpec::Absolute;
                layout.offset_left = Some(LengthSpec::Px(0.0));
                layout.offset_bottom = Some(LengthSpec::Px(0.0));
                layout.paint_colors.background = Some(MEDIA_CHIP);
                tiers::padding(layout, &Edge::X, SpacingStep::Xxxl);
                tiers::padding(layout, &[Edge::Top], SpacingStep::Sm);
                tiers::padding(layout, &[Edge::Bottom], SpacingStep::Md);
            }),
    )
    .children((progress, tools))
    .key("watch-band")
    .into_any()
}

/// 带子里的一句字：放到哪里、第几页。
pub(in crate::shell) fn clock(words: impl Fn() -> String + Send + 'static) -> AnyView {
    widget(
        style::text(
            "",
            13.0,
            TextWeight::Regular,
            SemanticColorRole::OnMedia,
            13.0 * style::LINE_BODY,
        )
        .nowrap(true),
    )
    .prop::<String, fields::text::value>(words)
    .key("watch-clock")
    .into_any()
}

/// 控制那一层。隐去时只是看不见：按钮还在，键盘焦点不丢。
pub(in crate::shell) fn controls(
    shown: impl Fn() -> bool + Clone + Send + 'static,
    children: Vec<AnyView>,
) -> AnyView {
    let look = move || {
        let shown = shown();
        cover()
            .with_layout(|layout| layout.opacity = Some(if shown { 1.0 } else { 0.0 }))
            .node_style()
    };
    widget(Stack::column(0.0).style(untrack(look.clone())))
        .prop::<NodeStyle, StyleField>(look)
        .children(children)
        .key("watch-controls")
        .into_any()
}

/// 画面上的一句话，`stuck` 时在正中间（读不出来的原因），否则靠上不挡画面。`retry` 是「重试」现在给不给，
/// 点了发 `again`。
pub(in crate::shell) fn notice(
    words: impl Fn() -> String + Copy + Send + 'static,
    stuck: impl Fn() -> bool + Copy + Send + 'static,
    retry: impl Fn() -> bool + Copy + Send + 'static,
    again: fn() -> ShellMessage,
) -> AnyView {
    let text = widget(style::text(
        "",
        14.0,
        TextWeight::Regular,
        SemanticColorRole::OnMedia,
        14.0 * style::LINE_BODY,
    ))
    .prop::<String, fields::text::value>(words)
    .key("watch-note");
    let retry = style::text_action(
        "watch-retry",
        || "重试".into(),
        SemanticColorRole::Accent,
        move || retry().then_some(true),
        move || Some(again()),
    );
    let pill = widget(
        row(SpacingStep::Lg)
            .align(AlignSpec::Center)
            .grow(0.0)
            .shrink(1.0)
            .min_width(LengthSpec::Px(0.0))
            .radius(RadiusTier::Lg)
            .with_layout(|layout| {
                layout.max_width = Some(LengthSpec::Percent(80.0));
                layout.paint_colors.background = Some(MEDIA_CHIP);
                tiers::padding_xy(layout, SpacingStep::Xxl, SpacingStep::Md);
            }),
    )
    .children((text, retry));
    let place = move || {
        cover()
            .align(AlignSpec::Center)
            .justify(if stuck() {
                JustifySpec::Center
            } else {
                JustifySpec::Start
            })
            .with_layout(|layout| tiers::padding(layout, &[Edge::Top], CORNER))
            .node_style()
    };
    widget(Stack::column(0.0).style(untrack(place)))
        .prop::<NodeStyle, StyleField>(place)
        .visible(move || !words().is_empty())
        .children((pill,))
        .key("watch-notice")
        .into_any()
}

/// 进度线：过了的是实的，其余淡下来，`from_right` 时从右边填起；悬停、拖动或键盘焦点时当前位置多一个圆点。
pub(in crate::shell) fn line_style(played: f32, from_right: bool) -> NodeStyle {
    let mut look = RangeField::new(0.0, 0.0, 1.0, 1.0).style;
    let layout = Arc::make_mut(&mut look.layout);
    tiers::height(layout, Height::Control(ControlSize::Small));
    layout.width = Some(LengthSpec::Fill);
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.flex_grow = Some(0.0);
    layout.flex_shrink = Some(0.0);
    look.painter = Some(
        Line {
            played: played.clamp(0.0, 1.0),
            from_right,
        }
        .into(),
    );
    look
}

#[derive(Clone, Copy, Debug)]
struct Line {
    played: f32,
    from_right: bool,
}

impl Painter for Line {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let bounds = cx.bounds();
        if bounds.width <= 0.0 || bounds.height <= 0.0 {
            return;
        }
        let state = cx.state();
        let done = bounds.width * self.played;
        let middle = bounds.y + bounds.height / 2.0;
        let mut bar = |width: f32, color: PaintColor| {
            let rect = LayoutBox {
                x: if self.from_right {
                    bounds.x + bounds.width - width
                } else {
                    bounds.x
                },
                y: middle - LINE / 2.0,
                width,
                height: LINE,
            };
            cx.rounded_rect(rect, LINE / 2.0, BoxPaint::fill(color));
        };
        bar(bounds.width, faded(0.32));
        if done > 0.0 {
            bar(done.max(LINE), PaintColor::Role(SemanticColorRole::OnMedia));
        }
        if !state.disabled && (state.hovered || state.pressed || state.focused) {
            let at = if self.from_right {
                bounds.width - done
            } else {
                done
            };
            let x = (bounds.x + at - KNOB / 2.0)
                .clamp(bounds.x, (bounds.x + bounds.width - KNOB).max(bounds.x));
            let knob = circle_path(LayoutBox {
                x,
                y: middle - KNOB / 2.0,
                width: KNOB,
                height: KNOB,
            });
            cx.fill_path(&knob, SemanticColorRole::OnMedia);
        }
    }

    fn paint_key(&self) -> u64 {
        u64::from(self.played.to_bits()) << 1 | u64::from(self.from_right)
    }
}
