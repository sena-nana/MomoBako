//! 页面上的样张和各档字重的行。样张点一下就能改，字号在它右下角，点哪一行就换成哪一档。

use std::sync::Arc;

use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, computed, dynamic, fields, fields::HiddenWhenEmpty, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, FocusWithinChanged, JustifySpec, LengthSpec, List, ListItem, NodeStyle,
    RadiusTier, RovingFocusGroup, ScrollAxes, ScrollView, SemanticColorRole, Stack, Text, TextArea,
    TextChanged,
};
use nana_ui_core::{
    LineHeightSpec, OverflowSpec, PaintColor, PositionSpec, SpacingStep, TextWeight, ThemePatch,
    TypographyPatch, WhiteSpaceSpec, WritingModeSpec,
};

use super::look::{FontSignals, FontView, listed};
use super::rows::{FontRow, RowKey};
use super::{FontMessage, font_message, sheet, table_view, ways};
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::style;
use crate::shell::image_view::cover;
use crate::shell::page_track::control_style;
use crate::shell::plugin_ui::grouped;
use crate::theme_map::tiers::{self, Edge};

/// 左边这一栏内容离两边和顶上多远：顶上让开返回按钮。
const SIDES: (f32, f32) = (24.0, 36.0);
const TOP: f32 = 52.0;
/// 样张里面再缩进一点，和行里的字对齐。
const INDENT: SpacingStep = SpacingStep::Xxl;
/// 一行多高，字多大。
const ROW: f32 = 50.0;
const ROW_SIZE: f32 = 27.0;

/// 字体页左边：样张，或者字表。
pub(in crate::shell) fn page(signals: FontSignals, stacked: bool) -> AnyView {
    let view = signals.view;
    let table = computed(move || view.with(|view| view.table.is_some()));
    dynamic(table, move |table: &bool| match table {
        true => table_view::table(signals, stacked),
        false => reading(signals, stacked),
    })
    .css(crate::shell::files_view::bind::fill_container())
    .into_any()
}

fn reading(signals: FontSignals, stacked: bool) -> AnyView {
    let view = signals.view;
    let content = widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .with_layout(|layout| {
                tiers::pad_edge_px(layout, Edge::Left, SIDES.0);
                tiers::pad_edge_px(layout, Edge::Right, SIDES.1);
                tiers::pad_edge_px(layout, Edge::Top, TOP);
                tiers::padding(layout, &[Edge::Bottom], SpacingStep::Page);
            }),
    )
    .children((note(view), specimen(signals), rows(view)))
    .key("font-sample-page");
    if stacked {
        return content.into_any();
    }
    widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.width = Some(LengthSpec::Fill);
        layout.min_height = Some(LengthSpec::Px(0.0));
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
    }))
    .children((content,))
    .key("font-sample-scroll")
    .into_any()
}

/// 看不到样张时说为什么。
pub(super) fn note(view: Signal<FontView>) -> AnyView {
    let words = move || view.with(|view| view.note.clone());
    widget(
        style::row(SpacingStep::Lg)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .with_layout(|layout| tiers::padding_xy(layout, INDENT, SpacingStep::Md)),
    )
    .visible(move || !words().is_empty())
    .children((
        widget(style::body("").color(SemanticColorRole::Muted))
            .prop::<String, fields::text::value>(words)
            .key("font-note"),
        style::text_action(
            "font-retry",
            || "重试".into(),
            SemanticColorRole::Accent,
            move || view.with(|view| view.retry).then_some(true),
            || Some(font_message(FontMessage::Retry)),
        ),
    ))
    .into_any()
}

/// 样张，和右下角的字号。
fn specimen(signals: FontSignals) -> AnyView {
    let view = signals.view;
    let ready = move || view.with(|view| view.cut.is_some());
    let foot = widget(
        style::row(SpacingStep::Xxl)
            .align(AlignSpec::Center)
            .justify(JustifySpec::SpaceBetween)
            .width(LengthSpec::Fill)
            .with_layout(|layout| {
                tiers::padding(layout, &[Edge::Top], SpacingStep::Xxxl);
                tiers::padding(layout, &[Edge::Bottom], SpacingStep::Page);
            }),
    )
    .children((lacking(view), sheet::size(view)));
    widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .with_layout(|layout| tiers::padding(layout, &Edge::X, INDENT)),
    )
    .visible(ready)
    .children((growing(signals), foot))
    .key("font-specimen")
    .into_any()
}

/// 样张里没有的字，用别的字体代替着显示。
fn lacking(view: Signal<FontView>) -> AnyView {
    widget(
        Stack::column(0.0)
            .grow(1.0)
            .shrink(1.0)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((lacking_words(view, SemanticColorRole::Muted),))
    .into_any()
}

pub(super) fn lacking_words(view: Signal<FontView>, color: SemanticColorRole) -> AnyView {
    let words = move || {
        view.with(|view| match view.lacks.as_slice() {
            [] => String::new(),
            lacks => format!("这款字里没有「{}」，用别的字体代替", listed(lacks)),
        })
    };
    let mut text = style::text(
        "",
        13.0,
        TextWeight::Regular,
        color,
        13.0 * style::LINE_BODY,
    );
    let layout = Arc::make_mut(&mut text.style.layout);
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.flex_shrink = Some(1.0);
    widget(text)
        .prop::<String, HiddenWhenEmpty<fields::text::value>>(words)
        .key("font-lacking")
        .into_any()
}

/// 样张的排字样式。
pub(super) fn type_style(view: &FontView) -> NodeStyle {
    let mut look = Stack::column(0.0)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
        .node_style();
    look.set_foreground(Some(SemanticColorRole::Text));
    let layout = Arc::make_mut(&mut look.layout);
    layout.font_size = Some(f32::from(view.size));
    // 主题档位的字号比这里写的优先，要去掉。
    layout.theme.font_size = None;
    layout.line_height = Some(LineHeightSpec::Relative(ways::line_ratio(view.leading)));
    // 换行照写的来，拉丁词不从中间断开。
    layout.white_space = WhiteSpaceSpec::PreWrap;
    layout.writing_mode = view.upright.then_some(WritingModeSpec::VerticalRl);
    if let Some(cut) = &view.cut {
        cut.apply(layout);
    }
    look
}

/// 能改的样张。`grow` 时高度由外面定。
pub(super) fn editor(signals: FontSignals) -> AnyView {
    let view = signals.view;
    let look = move || {
        let mut look = view.with(type_style);
        let layout = Arc::make_mut(&mut look.layout);
        layout.height = Some(LengthSpec::Fill);
        layout.min_height = Some(LengthSpec::Px(0.0));
        tiers::follow_body_size(layout);
        look
    };
    let area = TextArea::new(signals.words.signal().get_untracked())
        .label("样张，可以改")
        .placeholder("写点什么")
        .bare(true)
        .style(untrack(look));
    let area = widget(area)
        .model(signals.words.signal())
        .prop::<NodeStyle, StyleField>(look)
        .key("font-sample")
        .on_cx(|_, event: &TextChanged, cx| {
            cx.dispatch_program_all(font_message(FontMessage::Write(event.value.to_string())));
        })
        .on_cx(|_, event: &FocusWithinChanged, cx| {
            if !event.focused {
                cx.dispatch_program_all(font_message(FontMessage::Written));
            }
        });
    // 输入框画字用主题的正文字号，所以字号只在这里给，样式里跟着它走。样式里另写一份的话，两处一起变时
    // NanaUI 会拿变之前的样式再投影一遍，排字就停在旧字号上。
    let scope = move || ThemePatch {
        typography: Some(TypographyPatch {
            body: Some(view.with(|view| f32::from(view.size))),
            ..TypographyPatch::default()
        }),
        ..ThemePatch::default()
    };
    widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .grow(1.0)
            .shrink(1.0)
            .min_height(LengthSpec::Px(0.0))
            .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0))),
    )
    .theme_scope(scope)
    .children((area,))
    .into_any()
}

/// 跟着字长高的样张。输入框自己长高时会把拉丁词从中间断开，所以由一段看不见的同样的字撑出高度，
/// 输入框铺在上面。
fn growing(signals: FontSignals) -> AnyView {
    let (view, words) = (signals.view, signals.words.signal());
    let look = move || {
        let mut look = view.with(type_style);
        Arc::make_mut(&mut look.layout).opacity = Some(0.0);
        look
    };
    let mut ghost = Text::new("");
    ghost.style = untrack(look);
    ghost.decorative = true;
    let ghost = widget(ghost)
        .prop::<NodeStyle, StyleField>(look)
        .prop::<String, fields::text::value>(move || {
            let mut words = words.get();
            // 最后一个空行也要占一行。
            if words.is_empty() || words.ends_with('\n') {
                words.push('\u{200b}');
            }
            words
        });
    widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .with_layout(|layout| layout.position = PositionSpec::Relative),
    )
    .children((ghost, widget(cover()).children((editor(signals),))))
    .into_any()
}

/// 各档字重。
fn rows(view: Signal<FontView>) -> AnyView {
    // 只在行变了时重建，选中哪一行只改样子。
    let shown = computed(move || {
        view.with(|view| {
            let mut rows = view.rows.clone();
            rows.iter_mut().for_each(|row| row.current = false);
            rows
        })
    });
    dynamic(shown, move |rows: &Vec<FontRow>| {
        let rows = rows.iter().map(|one| row(view, one)).collect::<Vec<_>>();
        widget(
            List::new().label("字重").style(
                style::column(SpacingStep::Xs)
                    .width(LengthSpec::Fill)
                    .node_style(),
            ),
        )
        .roving_focus(RovingFocusGroup::vertical())
        .children(rows)
        .key("font-rows")
        .into_any()
    })
    .into_any()
}

/// 现在是不是这一行。
fn is_current(view: &FontView, key: &RowKey) -> bool {
    view.rows.iter().any(|row| row.current && row.key == *key)
}

fn row(view: Signal<FontView>, row: &FontRow) -> AnyView {
    let key = row.key.clone();
    let chosen = key.clone();
    let picked = computed(move || view.with(|view| is_current(view, &chosen)));
    let look = move || {
        let mut look = control_style(SemanticColorRole::Text);
        look.set_radius(Some(RadiusTier::Lg));
        look.set_background(picked.get().then_some(SemanticColorRole::Active));
        let layout = Arc::make_mut(&mut look.layout);
        layout.width = Some(LengthSpec::Fill);
        layout.min_width = Some(LengthSpec::Px(0.0));
        layout.max_width = None;
        layout.height = Some(LengthSpec::Px(ROW));
        layout.justify_content = JustifySpec::SpaceBetween;
        layout.overflow_x = OverflowSpec::Hidden;
        tiers::padding(layout, &Edge::X, SpacingStep::Xxl);
        look
    };
    let label = row.label();
    let mut item = ListItem::new(label.clone());
    item.style = untrack(look);
    let (words, cut) = row.line.clone().unzip();
    let mut line = Text::new(words.unwrap_or_default());
    line.style.set_foreground(Some(SemanticColorRole::Text));
    line.decorative = true;
    let layout = Arc::make_mut(&mut line.style.layout);
    layout.font_size = Some(ROW_SIZE);
    layout.line_height = Some(LineHeightSpec::Absolute(ROW));
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.flex_shrink = Some(1.0);
    if let Some(cut) = &cut {
        cut.apply(layout);
    }
    let line = line.nowrap(true).ellipsis(true);
    let name_look = {
        move || {
            let weight = if picked.get() {
                TextWeight::Bold
            } else {
                TextWeight::Regular
            };
            let size = 13.0;
            let line = size * style::LINE_BODY;
            let mut look = style::text("", size, weight, SemanticColorRole::Muted, line)
                .nowrap(true)
                .style;
            Arc::make_mut(&mut look.layout).flex_shrink = Some(0.0);
            look
        }
    };
    let mut name = Text::new(label);
    name.style = untrack(name_look);
    name.decorative = true;
    let id = format!(
        "font-row-{}-{}-{}",
        style::key_part(&key.path),
        key.face,
        key.weight.unwrap_or_default()
    );
    widget(item)
        .prop::<NodeStyle, StyleField>(look)
        .prop::<bool, fields::list_item::selected>(picked)
        .content(
            widget(
                style::row(SpacingStep::Xxxl)
                    .align(AlignSpec::Center)
                    .justify(JustifySpec::SpaceBetween)
                    .width(LengthSpec::Fill)
                    .grow(1.0)
                    .min_width(LengthSpec::Px(0.0)),
            )
            .children((
                widget(line),
                widget(name).prop::<NodeStyle, StyleField>(name_look),
            )),
        )
        .key(id)
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(font_message(FontMessage::Row(key.clone())));
        })
        .into_any()
}

/// 右栏的「收了 30,924 个字」，点开是字表。
pub(in crate::shell) fn counted(signals: FontSignals) -> AnyView {
    let view = signals.view;
    let count = move || view.with(|view| view.glyphs);
    widget(style::row(SpacingStep::Xs).align(AlignSpec::Center))
        .visible(move || count() > 0)
        .children((
            widget(style::text(
                "收了",
                13.0,
                TextWeight::Regular,
                SemanticColorRole::Muted,
                13.0 * style::LINE_BODY,
            )),
            style::text_action(
                "font-table",
                move || format!("{} 个字", grouped(count().into())),
                SemanticColorRole::Accent,
                move || Some(count() > 0),
                || Some(font_message(FontMessage::Table(true))),
            ),
        ))
        .into_any()
}

/// 样张上字号按钮的底，深浅主题都是深色。
pub(super) const CHIP: PaintColor = PaintColor::srgb([0.227, 0.239, 0.27, 1.0]);
