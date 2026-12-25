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
    ControlSize, PaintColor as BaseColor, PositionSpec, SemanticColorMix, SpacingStep, SquareSize,
    TextWeight,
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

/// 左上角的「返回」，圆底用 `base` 给的颜色。
pub(in crate::shell) fn back(base: impl Fn() -> BaseColor + Copy + Send + 'static) -> AnyView {
    let mut button = on_picture(CHEVRON_LEFT, "返回");
    button.style = untrack(move || disc_style(base()));
    corner(
        widget(button.colors_from_style())
            .prop::<NodeStyle, StyleField>(move || disc_style(base()))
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
    IconButton::new(icon, label)
        .size(ControlSize::Large)
        .with_tooltip(label)
}

fn disc_style(base: BaseColor) -> NodeStyle {
    let mut style = icon_button_style(
        Square::Tier(SquareSize::Control(ControlSize::Large)),
        RadiusTier::Full,
        SemanticColorRole::OnMedia,
        None,
    );
    style.interaction.hovered = Default::default();
    style.interaction.pressed = Default::default();
    style.interaction.focused = Default::default();
    style.painter = Some(Disc { base }.into());
    style
}

/// 圆钮的底：正圆，悬停浅一档，键盘焦点描一圈。
#[derive(Clone, Copy, Debug)]
struct Disc {
    base: BaseColor,
}

impl Painter for Disc {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let state = cx.state();
        let disc = circle_path(cx.bounds());
        cx.fill_path(&disc, self.base);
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
        painted(&self.base)
    }
}

/// 颜色的身份，画的内容按它认变没变。
pub(super) fn painted(color: &impl std::fmt::Debug) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    format!("{color:?}").hash(&mut hasher);
    hasher.finish()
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

/// 视频和图片上控件垫的深色。
pub(in crate::shell) fn chip() -> BaseColor {
    MEDIA_CHIP
}

/// 画面底下的带子：上面一条进度线，下面左右各一组，底色用 `base` 给的。
pub(in crate::shell) fn band(
    base: impl Fn() -> BaseColor + Copy + Send + 'static,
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
    let look = move || {
        Stack::column(0.0)
            .hittable()
            .gap_theme(SpacingStep::Xs)
            .width(LengthSpec::Percent(100.0))
            .with_layout(|layout| {
                layout.position = PositionSpec::Absolute;
                layout.offset_left = Some(LengthSpec::Px(0.0));
                layout.offset_bottom = Some(LengthSpec::Px(0.0));
                layout.paint_colors.background = Some(base());
                tiers::padding(layout, &Edge::X, SpacingStep::Xxxl);
                tiers::padding(layout, &[Edge::Top], SpacingStep::Sm);
                tiers::padding(layout, &[Edge::Bottom], SpacingStep::Md);
            })
            .node_style()
    };
    widget(Stack::column(0.0).hittable().style(untrack(look)))
        .prop::<NodeStyle, StyleField>(look)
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
/// 点了发 `again`，底色用 `base` 给的。
pub(in crate::shell) fn notice(
    base: impl Fn() -> BaseColor + Copy + Send + 'static,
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
    let look = move || {
        row(SpacingStep::Lg)
            .align(AlignSpec::Center)
            .grow(0.0)
            .shrink(1.0)
            .min_width(LengthSpec::Px(0.0))
            .radius(RadiusTier::Lg)
            .with_layout(|layout| {
                layout.max_width = Some(LengthSpec::Percent(80.0));
                layout.paint_colors.background = Some(base());
                tiers::padding_xy(layout, SpacingStep::Xxl, SpacingStep::Md);
            })
            .node_style()
    };
    let pill = widget(Stack::row(0.0).style(untrack(look)))
        .prop::<NodeStyle, StyleField>(look)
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
    line_look(LineLook {
        played,
        from_right,
        ..LineLook::default()
    })
}

/// 一条线怎么画。
#[derive(Clone, Debug, Default)]
pub(in crate::shell) struct LineLook {
    /// 过了多少，0 到 1。
    pub played: f32,
    pub from_right: bool,
    /// 在这几处断开（0 到 1，从左数），露出底下的颜色。
    pub ticks: Arc<[f32]>,
    /// 在这几处竖着画一道短线，标出有名字的几档。
    pub marks: Arc<[f32]>,
    /// 圆点一直画着。
    pub knob: bool,
}

/// 线上断开的缝有多宽。
const CUT: f32 = 2.0;
/// 标出一档的短竖线多宽多高。
const MARK: (f32, f32) = (1.5, 10.0);

pub(in crate::shell) fn line_look(line: LineLook) -> NodeStyle {
    let mut look = RangeField::new(0.0, 0.0, 1.0, 1.0).style;
    let layout = Arc::make_mut(&mut look.layout);
    tiers::height(layout, Height::Control(ControlSize::Small));
    layout.width = Some(LengthSpec::Fill);
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.flex_grow = Some(0.0);
    layout.flex_shrink = Some(0.0);
    look.painter = Some(
        LineLook {
            played: line.played.clamp(0.0, 1.0),
            ..line
        }
        .into(),
    );
    look
}

impl LineLook {
    /// 一段从 `from` 到 `to` 的线（离左头多远），遇到断开的地方分成几截。
    fn pieces(&self, from: f32, to: f32, width: f32) -> Vec<(f32, f32)> {
        let mut pieces = Vec::new();
        let mut start = from;
        for tick in self.ticks.iter() {
            let cut = tick * width - CUT / 2.0;
            if cut >= to {
                break;
            }
            if cut > start {
                pieces.push((start, cut));
            }
            start = start.max(cut + CUT);
        }
        if to > start {
            pieces.push((start, to));
        }
        pieces
    }
}

impl Painter for LineLook {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let bounds = cx.bounds();
        if bounds.width <= 0.0 || bounds.height <= 0.0 {
            return;
        }
        let state = cx.state();
        let width = bounds.width;
        let done = width * self.played;
        let middle = bounds.y + bounds.height / 2.0;
        let mut bar = |from: f32, to: f32, color: PaintColor| {
            for (start, end) in self.pieces(from, to, width) {
                let rect = LayoutBox {
                    x: bounds.x + start,
                    y: middle - LINE / 2.0,
                    width: end - start,
                    height: LINE,
                };
                cx.rounded_rect(rect, LINE / 2.0, BoxPaint::fill(color));
            }
        };
        bar(0.0, width, faded(0.32));
        if done > 0.0 {
            let done = done.max(LINE);
            let (from, to) = match self.from_right {
                true => (width - done, width),
                false => (0.0, done),
            };
            bar(from, to, PaintColor::Role(SemanticColorRole::OnMedia));
        }
        for mark in self.marks.iter() {
            let rect = LayoutBox {
                x: bounds.x + mark * width - MARK.0 / 2.0,
                y: middle - MARK.1 / 2.0,
                width: MARK.0,
                height: MARK.1,
            };
            cx.rounded_rect(rect, 0.0, BoxPaint::fill(faded(0.6)));
        }
        let active = state.hovered || state.pressed || state.focused;
        if !state.disabled && (self.knob || active) {
            let at = if self.from_right { width - done } else { done };
            let x = (bounds.x + at - KNOB / 2.0)
                .clamp(bounds.x, (bounds.x + width - KNOB).max(bounds.x));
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
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        let ticks = self.ticks.iter().chain(self.marks.iter());
        let ticks = ticks.map(|tick| tick.to_bits());
        (
            self.played.to_bits(),
            self.from_right,
            self.knob,
            self.marks.len(),
        )
            .hash(&mut hasher);
        ticks.collect::<Vec<_>>().hash(&mut hasher);
        hasher.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 线在章界断开两个点，断口正好在头上时不留空段。
    #[test]
    fn a_line_breaks_at_the_ticks() {
        let line = LineLook {
            ticks: Arc::from([0.5, 0.75]),
            ..LineLook::default()
        };
        assert_eq!(
            line.pieces(0.0, 100.0, 100.0),
            [(0.0, 49.0), (51.0, 74.0), (76.0, 100.0)]
        );
        assert_eq!(line.pieces(0.0, 50.0, 100.0), [(0.0, 49.0)]);
        assert_eq!(line.pieces(0.0, 20.0, 100.0), [(0.0, 20.0)]);
    }
}
