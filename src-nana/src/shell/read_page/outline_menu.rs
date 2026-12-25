//! 目录的单子：左下写着现在在哪一章，点开是整本的目录，一层缩进一格，右边是第几页或百分之几。点一条就过去，
//! 单子收起。目录可能有几千条，只建看得见的几行，打开时滚到现在这一条。

use std::sync::Arc;

use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, VirtualListRef, computed, dynamic, each_virtual, fields, untrack,
    virtual_list_ref, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, JustifySpec, LengthSpec, ListItem, NodeStyle, PopoverAlignment,
    ScrollAxes, ScrollView, SemanticColorRole, VirtualAlignment,
};
use nana_ui_core::{SpacingStep, TextWeight};

use super::outline::Mark;
use super::stage::StageView;
use super::{ReadMessage, read_message};
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::style::{self, row};
use crate::shell::media_page::menu::{self, Drop};
use crate::theme_map::tiers::{self, Edge};

/// 单子里面的宽和一行的高。
const WIDTH: f32 = 284.0;
const ROW: f32 = 36.0;
/// 每往里一层缩进多少，最多缩几层。
const INDENT: f32 = 18.0;
const DEEPEST: u8 = 4;
/// 单子最高几行，画面矮时再少。
const ROWS: f32 = 11.0;
/// 画面里除了单子，上面留的和下面控件占的高。
const ROOM: f32 = 140.0;

pub(super) fn menu(stage: Signal<StageView>, marks: Signal<Arc<Vec<Mark>>>) -> AnyView {
    let some = move || marks.with(|marks| !marks.is_empty());
    let words = move || match some() {
        true => stage.with(StageView::words),
        false => String::new(),
    };
    let open = move || stage.with(|stage| stage.outline) && some();
    let shown = computed(open);
    let body = dynamic(shown, move |open: &bool| match open {
        true => panel(stage, marks),
        false => ().into_any(),
    });
    menu::drop(
        Drop {
            key: "read-outline",
            alignment: PopoverAlignment::Start,
            width: WIDTH,
            words: 420.0,
            gap: menu::GAP,
        },
        words,
        move || format!("目录，现在是{}", words()),
        open,
        body,
        |open| read_message(ReadMessage::Outline(open)),
    )
}

fn panel(stage: Signal<StageView>, marks: Signal<Arc<Vec<Mark>>>) -> AnyView {
    let indexes = computed(move || marks.with(|marks| (0..marks.len()).collect::<Vec<_>>()));
    let count = marks.with_untracked(|marks| marks.len());
    let tall = stage.with_untracked(|stage| stage.tall);
    let most = (tall - ROOM).clamp(ROW * 3.0, ROW * ROWS);
    let list: VirtualListRef<usize> = virtual_list_ref();
    if let Some(at) = stage.with_untracked(|stage| stage.at) {
        list.scroll_to(&at, VirtualAlignment::Center);
    }
    // 最外层不一定是 1。
    let outermost = marks.with_untracked(|marks| marks.iter().map(|mark| mark.level).min());
    let outermost = outermost.unwrap_or(1);
    let rows = each_virtual(
        indexes,
        |index: &usize| *index,
        ROW,
        move |index| entry(index, stage, marks, outermost),
    )
    .scroll_view(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.width = Some(LengthSpec::Fill);
        layout.height = Some(LengthSpec::Px((count as f32 * ROW).min(most)));
        layout.flex_grow = Some(0.0);
        layout.flex_shrink = Some(0.0);
    }))
    .list_ref(list)
    .key("read-outline-list");
    menu::frame(rows.into_any())
}

fn entry(
    index: usize,
    stage: Signal<StageView>,
    marks: Signal<Arc<Vec<Mark>>>,
    outermost: u8,
) -> AnyView {
    let mark = marks.with_untracked(|marks| marks.get(index).cloned());
    let Some(mark) = mark else {
        return ().into_any();
    };
    let current = move || stage.with(|stage| stage.at == Some(index));
    let mut item = ListItem::new(mark.title.clone());
    {
        let layout = Arc::make_mut(&mut item.style.layout);
        layout.width = Some(LengthSpec::Fill);
        layout.min_width = Some(LengthSpec::Px(0.0));
        layout.height = Some(LengthSpec::Px(ROW));
        let depth = mark.level.saturating_sub(outermost).min(DEEPEST);
        let inset = tiers::space_px(SpacingStep::Md) + f32::from(depth) * INDENT;
        tiers::pad_edge_px(layout, Edge::Left, inset);
    }
    let name = row_name(mark.title, current);
    // 换了字号，第几页会变。
    let place = move || {
        let mark = marks.with(|marks| {
            marks
                .get(index)
                .map(|mark| (mark.place, mark.page, mark.percent))
        });
        match mark {
            Some((Some(_), _, percent)) => format!("{percent}%"),
            Some((None, page, _)) => (page + 1).to_string(),
            None => String::new(),
        }
    };
    widget(item)
        .prop::<bool, fields::list_item::selected>(current)
        .content(line(name, row_place(place)))
        .key(format!("read-mark-{index}"))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(read_message(ReadMessage::Jump(index)));
        })
        .into_any()
}

/// 一行：名字在左，在哪里在右。目录单子和舞台下面的章节一样。
pub(super) fn line(name: AnyView, place: AnyView) -> AnyView {
    widget(
        row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .justify(JustifySpec::SpaceBetween)
            .grow(1.0)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((name, place))
    .into_any()
}

/// 行里的名字，现在这一条加粗，太长时收窄。
fn row_name(title: String, current: impl Fn() -> bool + Copy + Send + 'static) -> AnyView {
    let look = move || {
        let weight = if current() {
            TextWeight::Semibold
        } else {
            TextWeight::Regular
        };
        name_text(weight, SemanticColorRole::Text)
    };
    let mut text = untrack(look);
    text.value = title.into();
    widget(text)
        .prop::<NodeStyle, StyleField>(move || look().style)
        .into_any()
}

pub(super) fn name_text(weight: TextWeight, role: SemanticColorRole) -> nana_ui::runtime::Text {
    let mut text = style::text("", 13.0, weight, role, 13.0 * style::LINE_BODY)
        .nowrap(true)
        .ellipsis(true);
    // 整行已经有读屏名。
    text.decorative = true;
    let layout = Arc::make_mut(&mut text.style.layout);
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.flex_shrink = Some(1.0);
    text
}

pub(super) fn row_place(words: impl Fn() -> String + Copy + Send + 'static) -> AnyView {
    let mut text = style::text(
        "",
        13.0,
        TextWeight::Regular,
        SemanticColorRole::Muted,
        13.0 * style::LINE_BODY,
    )
    .nowrap(true);
    text.decorative = true;
    Arc::make_mut(&mut text.style.layout).flex_shrink = Some(0.0);
    widget(text)
        .prop::<String, fields::text::value>(words)
        .into_any()
}
