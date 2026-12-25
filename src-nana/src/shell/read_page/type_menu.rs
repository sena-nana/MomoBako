//! 文字书的单子：右下写着「宋体，16，双页」，点开是字体、字号、行距、纸色和翻法。选了就换，单子留着。

use std::sync::Arc;

use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, computed, dynamic, fields, signal, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, IconButton, JustifySpec, LayoutBox, LengthSpec, List, ListItem, NodeStyle,
    PaintContext, Painter, PopoverAlignment, RangeChanged, RangeField, RangeInput,
    RovingFocusGroup, SemanticColorRole, Stack,
};
use nana_ui_core::{SpacingStep, TextWeight};

use super::looks::paint;
use super::stage::StageView;
use super::text::paper_of;
use super::ways::{PaperPick, SIZES, TextWays};
use super::{Layout, Pick, ReadMessage, read_message};
use crate::book_text::{Leading, Typeface};
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::style::{self, row};
use crate::shell::image_view::{ImageViewMessage, image_message};
use crate::shell::inspect_view::circle_path;
use crate::shell::media_page::menu::{self, Drop};
use crate::shell::media_page::on_media::{LineLook, line_look};
use crate::shell::page_track::control_style;
use crate::theme_map::tiers;

/// 单子里面的宽，和一个分段钮的高。
const WIDTH: f32 = 236.0;
const SEGMENT: f32 = 34.0;
/// 纸色的圆多大，圈离它多远。
const DISC: f32 = 36.0;
const RING: f32 = 3.0;

/// 按钮和单子要知道的。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TypeView {
    pub ways: TextWays,
    pub full: bool,
    /// 书里带着字体。
    pub own: bool,
}

pub(super) fn menu(stage: Signal<StageView>) -> AnyView {
    let view = move || stage.with(|stage| stage.typing);
    let words = move || {
        let ready = stage.with(|stage| stage.count > 0);
        view()
            .filter(|_| ready)
            .map(|view| view.ways.words(view.full, view.own))
            .unwrap_or_default()
    };
    let open = move || stage.with(|stage| stage.menu && stage.typing.is_some());
    // 带没带字体变了才重建，选了什么只改样子。
    let shown = computed(move || open().then(|| view().is_some_and(|view| view.own)));
    let body = dynamic(shown, move |own: &Option<bool>| match own {
        Some(own) => panel(stage, *own),
        None => ().into_any(),
    });
    menu::drop(
        Drop {
            key: "read-type",
            alignment: PopoverAlignment::Center,
            width: WIDTH,
            words: 200.0,
        },
        words,
        move || format!("怎么排，现在是{}", words()),
        open,
        body,
        |open| image_message(ImageViewMessage::MenuToggled(open)),
    )
}

fn panel(stage: Signal<StageView>, own: bool) -> AnyView {
    let ways = move || {
        stage
            .with(|stage| stage.typing.map(|view| view.ways))
            .unwrap_or_default()
    };
    let mut faces = vec![
        ("read-face-serif", "宋体", Typeface::Serif),
        ("read-face-sans", "黑体", Typeface::Sans),
    ];
    if own {
        faces.push(("read-face-own", "书里的", Typeface::Own));
    }
    let faces = faces.into_iter().map(|(key, name, face)| {
        // 没带字体时「书里的」就是宋体。
        let picked = move || {
            let now = ways().face;
            now == face || !own && now == Typeface::Own && face == Typeface::Serif
        };
        segment(key, name, picked, Pick::Face(face))
    });
    let leadings = [
        ("read-leading-tight", "紧", Leading::Tight),
        ("read-leading-normal", "适中", Leading::Normal),
        ("read-leading-loose", "松", Leading::Loose),
    ]
    .map(|(key, name, one)| segment(key, name, move || ways().leading == one, Pick::Leading(one)));
    let layouts = [
        ("read-text-double", "双页", Layout::Double),
        ("read-text-single", "单页", Layout::Single),
        ("read-text-strip", "往下读", Layout::Strip),
    ]
    .map(|(key, name, one)| segment(key, name, move || ways().layout == one, Pick::Layout(one)));
    let papers = [
        ("read-paper-theme", "跟主题", PaperPick::Theme),
        ("read-paper-cream", "米黄", PaperPick::Cream),
        ("read-paper-gray", "浅灰", PaperPick::Gray),
        ("read-paper-dark", "深色", PaperPick::Dark),
    ]
    .map(|(key, name, one)| swatch(key, name, move || ways().paper == one, one));
    let papers = widget(padded(row(SpacingStep::Md)))
        .children(Vec::from(papers))
        .into_any();
    menu::sheet(
        "read-type",
        vec![
            menu::titled("字体", segments("字体", faces.collect())),
            menu::titled("字号", size(stage)),
            menu::titled("行距", segments("行距", Vec::from(leadings))),
            menu::titled("纸色", papers),
            menu::titled("翻页", segments("翻页", Vec::from(layouts))),
        ],
    )
}

/// 不带底色的一行，和上面的小标题对齐。
fn padded(row: Stack) -> Stack {
    row.align(AlignSpec::Center)
        .width(LengthSpec::Fill)
        .with_layout(|layout| tiers::padding_xy(layout, SpacingStep::Md, SpacingStep::Xxs))
}

fn segments(label: &'static str, all: Vec<AnyView>) -> AnyView {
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
fn segment(
    key: &'static str,
    name: &'static str,
    picked: impl Fn() -> bool + Copy + Send + 'static,
    pick: Pick,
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
            cx.dispatch_program_all(read_message(ReadMessage::Pick(pick)));
        })
        .into_any()
}

/// 字号：两头是小字和大字，中间一条滑杆，松手才换，免得一路重排。
fn size(stage: Signal<StageView>) -> AnyView {
    let drag: Signal<Option<f64>> = signal(None);
    let (least, most) = (f64::from(SIZES.0), f64::from(SIZES.1));
    let value = move || {
        drag.get().unwrap_or_else(|| {
            let typing = stage.with(|stage| stage.typing);
            typing.map_or(least, |view| f64::from(view.ways.size(view.full)))
        })
    };
    let look = move || {
        line_look(LineLook {
            played: ((value() - least) / (most - least)) as f32,
            knob: true,
            ..LineLook::default()
        })
    };
    let mut range = RangeField::new(least, least, most, 1.0)
        .flush_track(true)
        .show_label(false)
        .show_value(false)
        .label("字号");
    range.style = untrack(look);
    let slider = widget(range)
        .prop::<NodeStyle, StyleField>(look)
        .prop::<f64, fields::slider::value>(value)
        .key("read-size")
        .on_cx(move |_, event: &RangeInput, _| drag.set(Some(event.value)))
        .on_cx(move |_, event: &RangeChanged, cx| {
            drag.set(None);
            let size = event.value.round() as u8;
            cx.dispatch_program_all(read_message(ReadMessage::Pick(Pick::Size(size))));
        });
    let slider = widget(
        Stack::column(0.0)
            .grow(1.0)
            .shrink(1.0)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((slider,));
    let letter = |size: f32| {
        let mut text = style::text(
            "字",
            size,
            TextWeight::Regular,
            SemanticColorRole::Text,
            size * style::LINE_BODY,
        );
        text.decorative = true;
        widget(text)
    };
    widget(padded(row(SpacingStep::Md)))
        .children((letter(13.0), slider, letter(22.0)))
        .into_any()
}

/// 一种纸：一个圆，选中的外面描一圈。
fn swatch(
    key: &'static str,
    name: &'static str,
    picked: impl Fn() -> bool + Copy + Send + 'static,
    pick: PaperPick,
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
                pick,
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
            cx.dispatch_program_all(read_message(ReadMessage::Pick(Pick::Paper(pick))));
        })
        .into_any()
}

#[derive(Clone, Copy, Debug)]
struct Swatch {
    pick: PaperPick,
    picked: bool,
}

impl Painter for Swatch {
    /// 圆里填纸色，「跟主题」一半浅一半深；图标不画。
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
        let color = |dark: bool| paint(paper_of(self.pick, dark).paper, 1.0);
        cx.fill_path(&disc, color(false));
        if self.pick == PaperPick::Theme {
            // 右半边：半圆由很多条竖线拼不齐，用一个从中间切开的渐变。
            let left = bounds.x + (bounds.width - DISC) / 2.0;
            let split = nana_ui::runtime::nana_ui_scene_ir::Gradient::linear(
                [left, 0.0],
                [left + DISC, 0.0],
            )
            .stop(0.0, color(false))
            .stop(0.5, color(false))
            .stop(0.5, color(true))
            .stop(1.0, color(true));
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
        100 + (self.pick as u64) * 2 + u64::from(self.picked)
    }
}
