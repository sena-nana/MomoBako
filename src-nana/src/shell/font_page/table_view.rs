//! 字表：标题下面一句话说着看哪一类、用哪一档，词点开就能换；下面是一格一个字，只建眼前的几排。
//! 右边是选中的那个字，放大了看大写线和基线，底下是它在各档字重里的样子。

use std::sync::Arc;

use nana_ui::icons_tabler::X;
use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, computed, dynamic, each_virtual, fields, node_ref, untrack, widget,
};
use nana_ui::runtime::{
    ActionMenu, ActionMenuItem, Activate, AlignSpec, JustifySpec, LengthSpec, List, ListItem,
    NodeStyle, RadiusTier, RovingFocusGroup, ScrollAxes, ScrollView, SemanticColorRole,
    SizeChanged, Stack, Text,
};
use nana_ui_core::{ControlSize, LineHeightSpec, PositionSpec, SpacingStep, TextWeight};

use super::look::{FontSignals, FontView, TableView, listed};
use super::rows::{FontRow, RowKey};
use super::table::{CELL, GAP, INSET};
use super::{FontMessage, font_message};
use crate::shell::ShellMessage;
use crate::shell::field_bind::StyleField;
use crate::shell::files::FilesMessage;
use crate::shell::files_view::style;
use crate::shell::files_view::{ItemChecked, round, trigger_style, word_trigger};
use crate::shell::page_track::control_style;
use crate::shell::plugin_ui::grouped;
use crate::theme_map::tiers::{self, Edge};

/// 格子里的字多大。
const GLYPH: f32 = 40.0;
/// 标题的字号和行高，和文件页的一样。
const TITLE: (f32, f32) = (26.0, 32.0);
/// 右栏的宽，和左右的边。
const ASIDE: f32 = 332.0;
const BIG: f32 = 284.0;
/// 放大的字多大。
const BIG_GLYPH: f32 = 196.0;
/// 右栏顶上的图标离顶多远。
const CORNER: f32 = 18.0;
/// 上下排时字表多高。
const STACKED: f32 = 520.0;

/// 一排里的字，和它是第几排。
type Line = (usize, Arc<[char]>);

pub(super) fn table(signals: FontSignals, stacked: bool) -> AnyView {
    let view = signals.view;
    let scroll = node_ref();
    let lines = computed(move || {
        view.with(|view| {
            let Some(table) = &view.table else {
                return Vec::new();
            };
            let lines = table.glyphs.chunks(table.columns).enumerate();
            lines
                .map(|(at, line)| (at, Arc::<[char]>::from(line)))
                .collect::<Vec<Line>>()
        })
    });
    let grid = each_virtual(
        lines,
        |line: &Line| line.clone(),
        CELL,
        move |(at, glyphs)| line(view, at, &glyphs),
    )
    .overscan(CELL * 3.0)
    .within(scroll)
    .key("font-table-lines");
    let content = widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .with_layout(|layout| {
                tiers::pad_edge_px(layout, Edge::Left, INSET.0);
                tiers::pad_edge_px(layout, Edge::Right, INSET.1);
                tiers::padding(layout, &[Edge::Bottom], SpacingStep::Page);
            }),
    )
    .children((grid,));
    let scroll = widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.width = Some(LengthSpec::Fill);
        layout.min_height = Some(LengthSpec::Px(0.0));
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
    }))
    .children((content,))
    .node_ref(scroll)
    .key("font-table-scroll");
    let frame = Stack::fill_column(0.0).with_layout(|layout| {
        if stacked {
            layout.height = Some(LengthSpec::Px(STACKED));
        }
    });
    widget(frame)
        .children((heading(view), scroll))
        .key("font-table-page")
        .on_cx(|_, event: &SizeChanged, cx| {
            cx.dispatch_program_all(font_message(FontMessage::TableSized(event.width)));
        })
        .into_any()
}

fn table_words(
    view: Signal<FontView>,
    read: impl Fn(&TableView) -> String + Copy + Send + 'static,
) -> impl Fn() -> String + Copy + Send + 'static {
    move || view.with(|view| view.table.as_ref().map(read).unwrap_or_default())
}

/// 标题和一句话。
fn heading(view: Signal<FontView>) -> AnyView {
    let title = style::text(
        "",
        TITLE.0,
        TextWeight::Bold,
        SemanticColorRole::Text,
        TITLE.1,
    )
    .truncating();
    let muted = |words: &str| {
        widget(
            style::body(words)
                .color(SemanticColorRole::Muted)
                .nowrap(true),
        )
    };
    let count = table_words(view, |table| match table.finding {
        true => format!("找到 {} 个字", grouped(table.glyphs.len() as i64)),
        false => format!("{} 个字，在看", grouped(table.total.into())),
    });
    let finding = move || view.with(|view| view.table.as_ref().is_some_and(|table| table.finding));
    let lacks = table_words(view, |table| match table.lacks.as_slice() {
        [] => String::new(),
        lacks => format!("，没有「{}」", listed(lacks)),
    });
    let sentence = widget(
        style::row(SpacingStep::Xs)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        muted("")
            .prop::<String, fields::text::value>(count)
            .key("font-table-count"),
        widget(Stack::row(0.0))
            .visible(move || !finding())
            .children((sets(view),)),
        muted("用"),
        weights(view),
        muted("")
            .prop::<String, fields::text::value>(lacks)
            .key("font-table-lacks"),
    ));
    widget(
        style::column(SpacingStep::Xs)
            .width(LengthSpec::Fill)
            .grow(0.0)
            .shrink(0.0)
            .with_layout(|layout| {
                tiers::padding(layout, &Edge::X, SpacingStep::Page);
                tiers::pad_edge_px(layout, Edge::Top, CORNER);
                tiers::padding(layout, &[Edge::Bottom], SpacingStep::Xxl);
            }),
    )
    .children((
        widget(title)
            .prop::<String, fields::text::value>(table_words(view, |table| table.title.clone()))
            .key("font-table-title"),
        sentence,
    ))
    .into_any()
}

/// 句子里能换的词：点开是一列名字，勾着现在的。
fn word_menu(
    key: &'static str,
    label: &'static str,
    now: impl Fn() -> String + Copy + Send + 'static,
    items: Vec<(String, FontMessage)>,
) -> AnyView {
    let menu = ActionMenu::new()
        .trigger(label)
        .bare_trigger(true)
        .trigger_style(trigger_style())
        .width(200.0);
    let items = items
        .into_iter()
        .enumerate()
        .map(|(at, (name, message))| {
            let own = name.clone();
            widget(ActionMenuItem::new(name))
                .prop::<bool, ItemChecked>(move || now() == own)
                .key(format!("{key}-{at}"))
                .on_cx(move |_, _: &Activate, cx| {
                    cx.dispatch_program_all(font_message(message.clone()));
                })
        })
        .collect::<Vec<_>>();
    widget(menu)
        .trigger(word_trigger(key, now))
        .children(items)
        .key(format!("{key}-menu"))
        .into_any()
}

fn sets(view: Signal<FontView>) -> AnyView {
    let sets = computed(move || {
        view.with(|view| {
            let table = view.table.as_ref();
            table.map(|table| table.sets.clone()).unwrap_or_default()
        })
    });
    dynamic(sets, move |sets: &Vec<String>| {
        let items = sets
            .iter()
            .map(|set| (set.clone(), FontMessage::Set(set.clone())))
            .collect();
        let now = table_words(view, |table| table.set.clone());
        word_menu("font-table-set", "看哪一类字", now, items)
    })
    .into_any()
}

/// 打开好的各档，不带现在是哪一档。
fn opened(view: Signal<FontView>) -> impl Fn() -> Vec<FontRow> + Copy + Send + 'static {
    move || {
        view.with(|view| {
            let rows = view.rows.iter().filter(|row| row.line.is_some()).cloned();
            rows.map(|mut row| {
                row.current = false;
                row
            })
            .collect()
        })
    }
}

fn current(view: &FontView) -> Option<&FontRow> {
    view.rows.iter().find(|row| row.current)
}

fn weights(view: Signal<FontView>) -> AnyView {
    dynamic(computed(opened(view)), move |rows: &Vec<FontRow>| {
        let items = rows
            .iter()
            .map(|row| (row.label(), FontMessage::Row(row.key.clone())))
            .collect();
        // 滑杆停在两档中间时写数字。
        let now = move || {
            view.with(|view| {
                let named = current(view).map(FontRow::label);
                let number = view.weights.as_ref().map(|one| one.at.round().to_string());
                named.or(number).unwrap_or_default()
            })
        };
        word_menu("font-table-weight", "用哪一档字重", now, items)
    })
    .into_any()
}

fn line(view: Signal<FontView>, at: usize, glyphs: &[char]) -> AnyView {
    let cells = glyphs
        .iter()
        .map(|one| cell(view, *one))
        .collect::<Vec<_>>();
    widget(
        List::new()
            .label(format!("第 {} 排", at + 1))
            .style(Stack::row(0.0).height(LengthSpec::Px(CELL)).node_style()),
    )
    .roving_focus(RovingFocusGroup::horizontal())
    .children(cells)
    .into_any()
}

/// 「U+6F6E」。
fn code(one: char) -> String {
    format!("U+{:04X}", one as u32)
}

/// 用现在这一款排的一个字。
fn glyph_style(view: &FontView, size: f32, line: f32) -> NodeStyle {
    let mut look = Text::new("").nowrap(true).style;
    look.set_foreground(Some(SemanticColorRole::Text));
    look.text_horizontal_alignment = nana_ui::runtime::TextHorizontalAlignment::Center;
    let layout = Arc::make_mut(&mut look.layout);
    layout.font_size = Some(size);
    layout.line_height = Some(LineHeightSpec::Absolute(line));
    if let Some(cut) = &view.cut {
        cut.apply(layout);
    }
    look
}

fn cell(view: Signal<FontView>, one: char) -> AnyView {
    let picked = move || {
        view.with(|view| {
            let table = view.table.as_ref();
            table.is_some_and(|table| table.at == Some(one))
        })
    };
    let side = CELL - GAP;
    let look = move || {
        let mut look = control_style(SemanticColorRole::Text);
        look.set_radius(Some(RadiusTier::Lg));
        look.set_background(picked().then_some(SemanticColorRole::Active));
        let layout = Arc::make_mut(&mut look.layout);
        for wide in [
            &mut layout.width,
            &mut layout.min_width,
            &mut layout.max_width,
            &mut layout.height,
        ] {
            *wide = Some(LengthSpec::Px(side));
        }
        layout.justify_content = JustifySpec::Center;
        tiers::no_padding(layout);
        look
    };
    let mut item = ListItem::new(format!("{one}，{}", code(one)));
    item.style = untrack(look);
    let type_look = move || view.with(|view| glyph_style(view, GLYPH, side));
    let mut text = Text::new(one.to_string());
    text.style = untrack(type_look);
    text.decorative = true;
    widget(item)
        .prop::<NodeStyle, StyleField>(look)
        .prop::<bool, fields::list_item::selected>(picked)
        .content(
            widget(
                Stack::row(0.0)
                    .align(AlignSpec::Center)
                    .justify(JustifySpec::Center)
                    .width(LengthSpec::Fill)
                    .grow(1.0)
                    .min_width(LengthSpec::Px(0.0)),
            )
            .children((widget(text).prop::<NodeStyle, StyleField>(type_look),)),
        )
        .key(format!("font-glyph-{:x}", one as u32))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(font_message(FontMessage::Glyph(one)));
        })
        .into_any()
}

/// 右栏：选中的那个字。
pub(in crate::shell) fn one_glyph(signals: FontSignals, stacked: bool) -> AnyView {
    let view = signals.view;
    let close = round(X, "关上字表", ControlSize::Large)
        .key("font-table-close")
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(font_message(FontMessage::Table(false)));
        });
    let top = widget(
        style::row(SpacingStep::Xs)
            .justify(JustifySpec::End)
            .width(LengthSpec::Fill)
            .grow(0.0)
            .shrink(0.0)
            .with_layout(|layout| {
                tiers::padding(layout, &Edge::X, SpacingStep::Page);
                tiers::pad_edge_px(layout, Edge::Top, CORNER);
            }),
    )
    .children((close,));
    let picked = move || {
        view.with(|view| {
            let table = view.table.as_ref();
            table.is_some_and(|table| table.at.is_some())
        })
    };
    let rows = widget(
        style::column(SpacingStep::Xxl)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .with_layout(|layout| {
                tiers::padding(layout, &Edge::X, SpacingStep::Page);
                tiers::padding(layout, &[Edge::Top], SpacingStep::Md);
                tiers::padding(layout, &[Edge::Bottom], SpacingStep::Page);
            }),
    )
    .visible(picked)
    .children((big(view), about(view), samples(view)));
    let scroll = widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.width = Some(LengthSpec::Fill);
        layout.min_height = Some(LengthSpec::Px(0.0));
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = (!stacked).then_some(LengthSpec::Px(0.0));
    }))
    .children((rows,));
    let frame = Stack::column(0.0)
        .grow(0.0)
        .shrink(0.0)
        .min_width(LengthSpec::Px(0.0))
        .with_layout(|layout| {
            layout.width = Some(match stacked {
                true => LengthSpec::Fill,
                false => LengthSpec::Px(ASIDE),
            });
            if !stacked {
                layout.min_height = Some(LengthSpec::Px(0.0));
                layout.height = Some(LengthSpec::Fill);
            }
        });
    widget(frame)
        .children((top, scroll))
        .key("font-glyph-detail")
        .into_any()
}

/// 选中的字，写不出来时是空的。
fn at(view: &FontView) -> String {
    let table = view.table.as_ref();
    let one = table.and_then(|table| table.at);
    one.map(String::from).unwrap_or_default()
}

/// 放大的字，和大写线、基线。
fn big(view: Signal<FontView>) -> AnyView {
    // 一行字的正中间落在框的正中间，两条线照字体写的高度从那里量。
    let rule = move |cap: bool| {
        view.with(|view| {
            let guides = view.table.as_ref().map(|table| table.guides);
            let guides = guides.unwrap_or_default();
            let above = if cap { guides.cap } else { 0.0 };
            BIG / 2.0 + (guides.middle - above) * BIG_GLYPH
        })
    };
    let rule = move |cap: bool| {
        let look = move || {
            Stack::row(0.0)
                .surface(SemanticColorRole::Border)
                .with_layout(|layout| {
                    layout.position = PositionSpec::Absolute;
                    layout.offset_left = Some(LengthSpec::Px(0.0));
                    layout.offset_top = Some(LengthSpec::Px(rule(cap)));
                    layout.width = Some(LengthSpec::Percent(100.0));
                    layout.height = Some(LengthSpec::Px(1.0));
                })
                .node_style()
        };
        widget(Stack::row(0.0).style(untrack(look))).prop::<NodeStyle, StyleField>(look)
    };
    let look = move || {
        let mut look = view.with(|view| glyph_style(view, BIG_GLYPH, BIG));
        Arc::make_mut(&mut look.layout).width = Some(LengthSpec::Fill);
        look
    };
    let mut text = Text::new("");
    text.style = untrack(look);
    text.decorative = true;
    let text = widget(text)
        .prop::<NodeStyle, StyleField>(look)
        .prop::<String, fields::text::value>(move || view.with(at))
        .key("font-glyph-big");
    widget(
        Stack::column(0.0)
            .surface(SemanticColorRole::Subtle)
            .radius(RadiusTier::Xl)
            .width(LengthSpec::Fill)
            .height(LengthSpec::Px(BIG))
            .grow(0.0)
            .shrink(0.0)
            .with_layout(|layout| {
                layout.position = PositionSpec::Relative;
                layout.overflow_x = nana_ui_core::OverflowSpec::Hidden;
                layout.overflow_y = nana_ui_core::OverflowSpec::Hidden;
            }),
    )
    .children((rule(true), rule(false), text))
    .into_any()
}

/// 这个字、复制，和它的码位。
fn about(view: Signal<FontView>) -> AnyView {
    let place = move || {
        view.with(|view| {
            let Some(table) = &view.table else {
                return String::new();
            };
            let Some(one) = table.at else {
                return String::new();
            };
            match table.block.as_str() {
                "" => code(one),
                block => format!("{}，{block}", code(one)),
            }
        })
    };
    let first = widget(
        style::row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .justify(JustifySpec::SpaceBetween)
            .width(LengthSpec::Fill),
    )
    .children((
        widget(style::text(
            "",
            18.0,
            TextWeight::Bold,
            SemanticColorRole::Text,
            18.0 * style::LINE_BODY,
        ))
        .prop::<String, fields::text::value>(move || view.with(at))
        .key("font-glyph-name"),
        style::text_action(
            "font-glyph-copy",
            || "复制这个字".into(),
            SemanticColorRole::Accent,
            || Some(true),
            move || {
                let one = view.with_untracked(at);
                (!one.is_empty()).then(|| ShellMessage::Files(FilesMessage::CopyText(one)))
            },
        ),
    ));
    widget(style::column(SpacingStep::Xxs).width(LengthSpec::Fill))
        .children((
            first,
            widget(style::wrapping(style::text(
                "",
                13.0,
                TextWeight::Regular,
                SemanticColorRole::Muted,
                13.0 * style::LINE_BODY,
            )))
            .prop::<String, fields::text::value>(place)
            .key("font-glyph-code"),
        ))
        .into_any()
}

/// 这个字在各档字重里的样子，点了换过去。
fn samples(view: Signal<FontView>) -> AnyView {
    dynamic(computed(opened(view)), move |rows: &Vec<FontRow>| {
        if rows.len() < 2 {
            return ().into_any();
        }
        let all = rows.iter().map(|row| weight(view, row)).collect::<Vec<_>>();
        widget(
            List::new().label("各档字重").style(
                Stack::row(0.0)
                    .width(LengthSpec::Fill)
                    .with_layout(|layout| layout.flex_wrap = nana_ui_core::FlexWrap::Wrap)
                    .node_style(),
            ),
        )
        .roving_focus(RovingFocusGroup::horizontal())
        .children(all)
        .key("font-glyph-weights")
        .into_any()
    })
    .into_any()
}

/// 右栏里一档占多宽：一排放七档。
const SAMPLE: (f32, f32) = (BIG / 7.0, 54.0);

fn weight(view: Signal<FontView>, row: &FontRow) -> AnyView {
    let key: RowKey = row.key.clone();
    let mut item = ListItem::new(row.label());
    item.style = control_style(SemanticColorRole::Text);
    let layout = Arc::make_mut(&mut item.style.layout);
    layout.width = Some(LengthSpec::Px(SAMPLE.0));
    layout.min_width = layout.width;
    layout.max_width = layout.width;
    layout.height = Some(LengthSpec::Px(SAMPLE.1));
    tiers::no_padding(layout);
    let mut text = Text::new("");
    text.style.set_foreground(Some(SemanticColorRole::Text));
    text.decorative = true;
    let layout = Arc::make_mut(&mut text.style.layout);
    layout.font_size = Some(24.0);
    layout.line_height = Some(LineHeightSpec::Absolute(32.0));
    if let Some((_, cut)) = &row.line {
        cut.apply(layout);
    }
    let mut number = style::text(
        row.weight.map(|one| one.to_string()).unwrap_or_default(),
        11.0,
        TextWeight::Regular,
        SemanticColorRole::Muted,
        11.0 * style::LINE_BODY,
    );
    number.decorative = true;
    widget(item)
        .content(
            widget(
                Stack::column(0.0)
                    .align(AlignSpec::Center)
                    .justify(JustifySpec::Center)
                    .width(LengthSpec::Fill)
                    .grow(1.0)
                    .min_width(LengthSpec::Px(0.0)),
            )
            .children((
                widget(text).prop::<String, fields::text::value>(move || view.with(at)),
                widget(number),
            )),
        )
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(font_message(FontMessage::Row(key.clone())));
        })
        .into_any()
}
