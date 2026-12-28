//! 单子里的控件：几段一样宽的分段钮、一条滑杆、一排颜色圆点。文字书、字体和 3D 模型的单子都用它们，
//! 点了发什么消息由各自给。

use std::sync::Arc;

use nana_ui::runtime::view::{AnyView, IntoView, Signal, fields, signal, untrack, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, IconButton, JustifySpec, LayoutBox, LengthSpec, List, ListItem, NodeStyle,
    PaintContext, Painter, RangeChanged, RangeField, RangeInput, RovingFocusGroup,
    SemanticColorRole, Stack, Text,
};
use nana_ui_core::{PaintColor, SpacingStep, TextWeight};

use super::on_media::{LineLook, line_look, painted};
use crate::shell::ShellMessage;
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::style::{self, row};
use crate::shell::inspect_view::circle_path;
use crate::shell::page_track::control_style;
use crate::theme_map::tiers;

/// 一个分段钮的高。
const SEGMENT: f32 = 34.0;
/// 颜色圆点多大，圈离它多远。
const DISC: f32 = 36.0;
const RING: f32 = 3.0;

/// 不带底色的一行，和上面的小标题对齐。
fn padded(row: Stack) -> Stack {
    row.align(AlignSpec::Center)
        .width(LengthSpec::Fill)
        .with_layout(|layout| tiers::padding_xy(layout, SpacingStep::Md, SpacingStep::Xxs))
}

pub(in crate::shell) fn segments(label: &'static str, all: Vec<AnyView>) -> AnyView {
    widget(
        List::new().label(label).style(
            Stack::row(0.0)
                .gap_step(SpacingStep::Xs)
                .width(LengthSpec::Fill)
                .node_style(),
        ),
    )
    .roving_focus(RovingFocusGroup::horizontal())
    .children(all)
    .into_any()
}

/// 分段钮的一段，几段一样宽。
pub(in crate::shell) fn segment(
    key: &'static str,
    name: &'static str,
    picked: impl Fn() -> bool + Copy + Send + 'static,
    message: impl Fn() -> ShellMessage + Send + 'static,
) -> AnyView {
    let mut item = ListItem::new(name.to_string());
    {
        let layout = Arc::make_mut(&mut item.style.layout);
        layout.width = None;
        layout.min_width = Some(LengthSpec::Px(0.0));
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
        layout.height = Some(LengthSpec::Px(SEGMENT));
    }
    let look = move || {
        let weight = if picked() {
            TextWeight::Semibold
        } else {
            TextWeight::Regular
        };
        let mut text = style::text(
            name,
            13.0,
            weight,
            SemanticColorRole::Text,
            13.0 * style::LINE_BODY,
        )
        .nowrap(true);
        // 整段已经有读屏名。
        text.decorative = true;
        text
    };
    let text = widget(untrack(look)).prop::<NodeStyle, StyleField>(move || look().style);
    let content = widget(
        row(SpacingStep::Xs)
            .align(AlignSpec::Center)
            .justify(JustifySpec::Center)
            .grow(1.0),
    )
    .children((text,));
    widget(item)
        .prop::<bool, fields::list_item::selected>(picked)
        .content(content)
        .key(key)
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(message());
        })
        .into_any()
}

/// 一条滑杆管什么。
#[derive(Clone, Copy, Debug)]
pub(in crate::shell) struct Slide {
    pub key: &'static str,
    pub label: &'static str,
    pub least: f64,
    pub most: f64,
    pub step: f64,
    /// 拖着就换；换一次很慢的松手才换。
    pub live: bool,
}

/// 滑杆的一头写什么。
pub(in crate::shell) fn slide_end(words: impl Into<String>, size: f32) -> Text {
    let mut text = style::text(
        words,
        size,
        TextWeight::Regular,
        SemanticColorRole::Text,
        size * style::LINE_BODY,
    )
    .nowrap(true);
    text.decorative = true;
    text
}

/// 一条滑杆，两头各写一点字。`marks` 是要标出来的几处（0 到 1）。
pub(in crate::shell) fn slider(
    slide: Slide,
    ends: [Text; 2],
    marks: Arc<[f32]>,
    value: impl Fn() -> f64 + Copy + Send + 'static,
    message: fn(f64) -> ShellMessage,
) -> AnyView {
    let drag: Signal<Option<f64>> = signal(None);
    let value = move || drag.get().unwrap_or_else(value);
    let look = move || {
        line_look(LineLook {
            played: ((value() - slide.least) / (slide.most - slide.least)) as f32,
            knob: true,
            marks: marks.clone(),
            ..LineLook::default()
        })
    };
    let mut range = RangeField::new(slide.least, slide.least, slide.most, slide.step)
        .flush_track(true)
        .show_label(false)
        .show_value(false)
        .label(slide.label);
    range.style = untrack(look.clone());
    let slider = widget(range)
        .prop::<NodeStyle, StyleField>(look)
        .prop::<f64, fields::slider::value>(value)
        .key(slide.key)
        .on_cx(move |_, event: &RangeInput, cx| {
            drag.set(Some(event.value));
            if slide.live {
                cx.dispatch_program_all(message(event.value));
            }
        })
        .on_cx(move |_, event: &RangeChanged, cx| {
            drag.set(None);
            cx.dispatch_program_all(message(event.value));
        });
    let slider = widget(
        Stack::column(0.0)
            .grow(1.0)
            .shrink(1.0)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((slider,));
    let [before, after] = ends;
    widget(padded(row(SpacingStep::Md)))
        .children((widget(before), slider, widget(after)))
        .into_any()
}

/// 一段带读数的：小标题，右边写现在是多少，下面是滑杆。
pub(in crate::shell) fn measured(
    title: &'static str,
    now: impl Fn() -> String + Send + 'static,
    content: AnyView,
) -> AnyView {
    let small = |role| style::text("", 12.0, TextWeight::Regular, role, 12.0 * style::LINE_BODY);
    let mut name = small(SemanticColorRole::Muted);
    name.value = title.into();
    let mut read = small(SemanticColorRole::Text);
    // 滑杆自己有读屏的数。
    read.decorative = true;
    let heading = row(SpacingStep::Xs)
        .align(AlignSpec::Center)
        .justify(JustifySpec::SpaceBetween)
        .width(LengthSpec::Fill)
        .with_layout(|layout| tiers::padding_xy(layout, SpacingStep::Md, SpacingStep::Xs));
    let heading = widget(heading).children((
        widget(name),
        widget(read).prop::<String, fields::text::value>(now),
    ));
    widget(Stack::column(0.0).width(LengthSpec::Fill))
        .children((heading, content))
        .into_any()
}

/// 一排颜色圆点。
pub(in crate::shell) fn swatches(all: Vec<AnyView>) -> AnyView {
    widget(padded(row(SpacingStep::Md)))
        .children(all)
        .into_any()
}

/// 一种颜色：一个圆，选中的外面描一圈。`halves` 是左右两半的颜色，「跟主题」一半浅一半深，别的两半一样。
pub(in crate::shell) fn swatch(
    key: &'static str,
    name: &'static str,
    picked: impl Fn() -> bool + Copy + Send + 'static,
    halves: [PaintColor; 2],
    message: impl Fn() -> ShellMessage + Send + 'static,
) -> AnyView {
    let look = move || {
        let mut look = control_style(SemanticColorRole::Text);
        let side = Some(LengthSpec::Px(DISC + 2.0 * RING + 2.0));
        let layout = Arc::make_mut(&mut look.layout);
        layout.width = side;
        layout.min_width = side;
        layout.height = side;
        layout.min_height = side;
        look.interaction.hovered = Default::default();
        look.interaction.pressed = Default::default();
        look.interaction.focused = Default::default();
        look.painter = Some(
            Swatch {
                halves,
                picked: picked(),
            }
            .into(),
        );
        look
    };
    let label = move || {
        let state = if picked() { "，已选" } else { "" };
        Arc::<str>::from(format!("{name}{state}"))
    };
    let mut button =
        IconButton::new(nana_ui::icons_tabler::CHECK, untrack(label)).with_tooltip(name);
    button.style = untrack(look);
    widget(button.colors_from_style())
        .prop::<NodeStyle, StyleField>(look)
        .prop::<Arc<str>, fields::icon_button::label>(label)
        .key(key)
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(message());
        })
        .into_any()
}

#[derive(Clone, Copy, Debug)]
struct Swatch {
    halves: [PaintColor; 2],
    picked: bool,
}

impl Painter for Swatch {
    /// 圆里填颜色，图标不画。
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let bounds = cx.bounds();
        let around = |size: f32| {
            circle_path(LayoutBox {
                x: bounds.x + (bounds.width - size) / 2.0,
                y: bounds.y + (bounds.height - size) / 2.0,
                width: size,
                height: size,
            })
        };
        let disc = around(DISC);
        let [near, far] = self.halves;
        cx.fill_path(&disc, near);
        if near != far {
            // 右半边：半圆由很多条竖线拼不齐，用一个从中间切开的渐变。
            let left = bounds.x + (bounds.width - DISC) / 2.0;
            let split = nana_ui::runtime::nana_ui_scene_ir::Gradient::linear(
                [left, 0.0],
                [left + DISC, 0.0],
            )
            .stop(0.0, near)
            .stop(0.5, near)
            .stop(0.5, far)
            .stop(1.0, far);
            cx.fill_path(&disc, split);
        }
        cx.stroke_path(&disc, tiers::hairline_px(), SemanticColorRole::Border);
        let state = cx.state();
        if self.picked || state.focused || state.hovered {
            let color = if self.picked {
                SemanticColorRole::Text
            } else {
                SemanticColorRole::Border
            };
            cx.stroke_path(&around(DISC + 2.0 * RING), 2.0, color);
        }
    }

    fn paint_key(&self) -> u64 {
        painted(&self.halves) ^ u64::from(self.picked)
    }
}
