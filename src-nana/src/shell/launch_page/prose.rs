//! 说明排成的正文：标题、段落、列表、图、代码和表格。链接能点，代码只能复制，不能运行。

use nana_ui::icons_tabler::COPY;
use nana_ui::runtime::view::{AnyView, IntoView, Signal, computed, dynamic, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, Divider, LengthSpec, RadiusTier, RichSpan, RichTextEvent, ScrollAxes,
    ScrollView, SelectableRichText, SemanticColorRole, Stack, Text,
};
use nana_ui_core::{ControlSize, PositionSpec, SpacingStep, TextWeight, WhiteSpaceSpec};

use super::look::{Piece, StageView};
use super::readme::{Part, Span};
use super::{LaunchMessage, launch_message};
use crate::shell::admin::style::MONO_FAMILY;
use crate::shell::files_view::round;
use crate::shell::files_view::style::{self, column, row};
use crate::shell::player_view::cover::cover_image;
use crate::theme_map::tiers::{self, Edge};

/// 正文最宽，再宽一行太长不好读。
const WIDTH: f32 = 680.0;
const BODY: f32 = 15.0;
/// 说明自己的大标题，小标题，和当作补充写在截图下面时的小标题。
const TITLE: f32 = 30.0;
const HEADING: f32 = 19.0;
const SMALL_HEADING: f32 = 16.0;
/// 列表每深一层往里缩多少。
const INDENT: f32 = 20.0;

/// 说明这几段，和下面的「看完整说明，来自 说明.txt」。
pub(super) fn text(view: Signal<StageView>) -> AnyView {
    let shown = computed(move || view.with(|view| (view.pieces.clone(), view.readme)));
    let pieces = dynamic(shown, |(pieces, whole): &(Vec<Piece>, bool)| {
        let column = column(SpacingStep::Xl)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0));
        let drawn = pieces.iter().enumerate();
        widget(column)
            .children(
                drawn
                    .map(|(at, piece)| self::piece(at, piece, *whole))
                    .collect::<Vec<_>>(),
            )
            .into_any()
    });
    let source = move || view.with(|view| view.source.clone());
    let foot = widget(row(SpacingStep::Xxs).align(AlignSpec::Center))
        .visible(move || !source().is_empty())
        .children((
            style::text_action(
                "launch-whole",
                move || view.with(|view| view.whole.clone()),
                SemanticColorRole::Accent,
                move || view.with(|view| (!view.whole.is_empty()).then_some(true)),
                || Some(launch_message(LaunchMessage::Whole)),
            ),
            widget(style::text(
                "",
                14.0,
                TextWeight::Regular,
                SemanticColorRole::Muted,
                14.0 * style::LINE_BODY,
            ))
            .prop::<String, nana_ui::runtime::view::fields::text::value>(source)
            .key("launch-source"),
        ));
    widget(
        column(SpacingStep::Lg)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .with_layout(|layout| layout.max_width = Some(LengthSpec::Px(WIDTH))),
    )
    .visible(move || view.with(|view| !view.pieces.is_empty()))
    .children((pieces, foot))
    .key("launch-text")
    .into_any()
}

/// 第 `at` 段。`whole` 是整页都是说明，没有标题压在上面。
fn piece(at: usize, piece: &Piece, whole: bool) -> AnyView {
    let part = match piece {
        Piece::Picture(url, size) => return picture(url, *size),
        Piece::Part(part) => part,
    };
    // 当作补充时后面的段落淡一点，先看第一段。
    let role = match whole || at == 0 {
        true => SemanticColorRole::Text,
        false => SemanticColorRole::Muted,
    };
    match part {
        Part::Heading(level, words) => heading(at, *level, words, whole),
        Part::Text(spans) => rich(at, spans, role),
        Part::Item(depth, spans) => widget(
            column(SpacingStep::Xs)
                .width(LengthSpec::Fill)
                .with_layout(|layout| {
                    tiers::pad_edge_px(layout, Edge::Left, INDENT * *depth as f32);
                }),
        )
        .children((rich(at, spans, role),))
        .into_any(),
        Part::Quote(spans) => widget(
            column(SpacingStep::Xs)
                .width(LengthSpec::Fill)
                .with_layout(|layout| tiers::pad_edge_px(layout, Edge::Left, INDENT)),
        )
        .children((rich(at, spans, SemanticColorRole::Muted),))
        .into_any(),
        Part::Code(source) => code(at, source),
        Part::Table(rows) => table(rows),
        Part::Rule => widget(Divider::horizontal()).into_any(),
        // 图已经换成 [`Piece::Picture`]，还没解好的不占位置。
        Part::Picture(_) => ().into_any(),
    }
}

fn heading(at: usize, level: u8, words: &str, whole: bool) -> AnyView {
    let size = match (whole, level) {
        (true, 1) => TITLE,
        (true, 2 | 3) => HEADING,
        _ => SMALL_HEADING,
    };
    let mut node = style::wrapping(style::text(
        words,
        size,
        TextWeight::Bold,
        SemanticColorRole::Text,
        size * 1.35,
    ));
    if at > 0 {
        node = style::margin_top(node, SpacingStep::Md);
    }
    widget(node).into_any()
}

fn rich(at: usize, spans: &[Span], role: SemanticColorRole) -> AnyView {
    let spans = spans.iter().map(|span| RichSpan {
        strong: span.strong,
        emphasis: span.emphasis,
        code: span.code,
        link: span.link.as_deref().map(Into::into),
        color: span.link.as_ref().map(|_| SemanticColorRole::Accent),
        ..RichSpan::plain(span.text.as_str())
    });
    let look = style::wrapping(style::text("", BODY, TextWeight::Regular, role, BODY * 1.7));
    let mut style = look.style;
    let layout = std::sync::Arc::make_mut(&mut style.layout);
    layout.width = Some(LengthSpec::Fill);
    // 纯文字的说明一段里自己分了行。
    layout.white_space = WhiteSpaceSpec::PreWrap;
    widget(SelectableRichText::new(spans).style(style))
        .key(format!("launch-text-{at}"))
        .on_cx(|_, event: &RichTextEvent, cx| {
            if let RichTextEvent::LinkActivated(url) = event {
                cx.dispatch_program_all(launch_message(LaunchMessage::Link(url.to_string())));
            }
        })
        .into_any()
}

/// 一张图，按原来的比例，不放大。
fn picture(url: &str, (width, height): (u32, u32)) -> AnyView {
    let ratio = width.max(1) as f32 / height.max(1) as f32;
    widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .grow(0.0)
            .shrink(0.0)
            .radius(RadiusTier::Lg)
            .with_layout(|layout| {
                layout.max_width = Some(LengthSpec::Px((width as f32).min(WIDTH)));
                layout.aspect_ratio = Some(ratio);
                layout.paint.content_image = Some(cover_image(url.to_string()));
            }),
    )
    .into_any()
}

/// 一段代码，右上角能复制；太长的一行左右滚动。
fn code(at: usize, source: &str) -> AnyView {
    let mut text = Text::new(source);
    text = crate::theme_map::typed_text(text, 13.0, TextWeight::Regular)
        .color(SemanticColorRole::Text)
        .nowrap(true);
    let layout = std::sync::Arc::make_mut(&mut text.style.layout);
    layout.white_space = WhiteSpaceSpec::Pre;
    layout.text_ext.font_family = Some(MONO_FAMILY.into());
    let copied = source.to_string();
    let copy = round(COPY, "复制", ControlSize::Small)
        .key(format!("launch-copy-{at}"))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(launch_message(LaunchMessage::Copy(copied.clone())));
        });
    let corner = Stack::row(0.0).with_layout(|layout| {
        layout.position = PositionSpec::Absolute;
        layout.offset_right = Some(LengthSpec::Px(8.0));
        layout.offset_top = Some(LengthSpec::Px(8.0));
        layout.z_index = Some(1);
    });
    widget(
        column(SpacingStep::Xs)
            .width(LengthSpec::Fill)
            .surface(SemanticColorRole::Subtle)
            .radius(RadiusTier::Lg)
            .with_layout(|layout| {
                layout.position = PositionSpec::Relative;
                tiers::padding(layout, &Edge::X, SpacingStep::Xl);
                tiers::padding(layout, &Edge::Y, SpacingStep::Lg);
            }),
    )
    .children((
        widget(
            ScrollView::new(ScrollAxes::Horizontal).with_layout(|layout| {
                layout.width = Some(LengthSpec::Fill);
            }),
        )
        .children((widget(text),)),
        widget(corner).children((copy,)),
    ))
    .into_any()
}

/// 表格：一行一行排，第一行是表头。
fn table(rows: &[Vec<String>]) -> AnyView {
    let line = |(at, cells): (usize, &Vec<String>)| {
        let (weight, role) = match at {
            0 => (TextWeight::Bold, SemanticColorRole::Text),
            _ => (TextWeight::Regular, SemanticColorRole::Muted),
        };
        let cells = cells.iter().map(|cell| {
            let text = style::text(cell, 14.0, weight, role, 14.0 * style::LINE_BODY);
            widget(
                column(SpacingStep::Xs)
                    .min_width(LengthSpec::Px(0.0))
                    .grow(1.0)
                    .shrink(1.0)
                    .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0))),
            )
            .children((widget(style::wrapping(text)),))
        });
        widget(row(SpacingStep::Xl).width(LengthSpec::Fill)).children(cells.collect::<Vec<_>>())
    };
    widget(column(SpacingStep::Sm).width(LengthSpec::Fill))
        .children(rows.iter().enumerate().map(line).collect::<Vec<_>>())
        .into_any()
}
