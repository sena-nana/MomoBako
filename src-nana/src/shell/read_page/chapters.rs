//! 舞台下面的几章：名字和从哪里开始，一栏一栏往下排，读过的淡下来，正在看的垫一层底。点一章就过去。

use std::sync::Arc;

use nana_ui::runtime::view::{
    AnyView, Computed, IntoView, computed, dynamic, fields, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, LengthSpec, List, ListItem, NodeStyle, RovingFocusGroup,
    SemanticColorRole, Stack,
};
use nana_ui_core::{SpacingStep, TextWeight};

use super::outline::{COLUMN_GAP, Chapter};
use super::outline_menu::{line, name_text};
use super::stage::ReadSignals;
use super::{ReadMessage, read_message};
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::style::{self, column};
use crate::theme_map::tiers;

/// 一章占多高。
const ROW: f32 = 36.0;

pub(super) fn chapters(signals: ReadSignals) -> AnyView {
    let list = signals.chapters;
    let rows = computed(move || list.with(|list| (list.rows.clone(), list.columns)));
    let current = computed(move || list.with(|list| list.current));
    let columns =
        dynamic(rows, move |(rows, columns): &(Vec<Chapter>, usize)| {
            let each = rows.len().div_ceil((*columns).max(1)).max(1);
            let mut parts =
                rows.chunks(each)
                    .map(|part| {
                        let rows = part.iter().map(|chapter| entry(chapter, current));
                        widget(List::new().label("章节").style(
                            share(Stack::column(0.0).gap_step(SpacingStep::Xxs)).node_style(),
                        ))
                        .roving_focus(RovingFocusGroup::vertical())
                        .children(rows.collect::<Vec<_>>())
                        .into_any()
                    })
                    .collect::<Vec<_>>();
            // 章少的时候也照满栏的宽。
            while parts.len() < *columns {
                parts.push(widget(share(Stack::column(0.0))).into_any());
            }
            widget(
                Stack::row(COLUMN_GAP)
                    .align(AlignSpec::Start)
                    .width(LengthSpec::Fill)
                    .min_width(LengthSpec::Px(0.0)),
            )
            .children(parts)
            .into_any()
        });
    let all = style::text_action(
        "read-all-chapters",
        move || format!("全部 {} 章", list.with(|list| list.all)),
        SemanticColorRole::Accent,
        move || list.with(|list| (list.all > 0).then_some(true)),
        || Some(read_message(ReadMessage::Outline(true))),
    );
    widget(
        column(SpacingStep::Md)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .grow(0.0)
            .shrink(0.0)
            // 行里的字和上面的标题对齐，垫的底往外多出一点。
            .with_layout(|layout| {
                let out = -tiers::space_px(SpacingStep::Md);
                layout.margin_left = Some(LengthSpec::Px(out));
                layout.margin_right = Some(LengthSpec::Px(out));
                layout.width = None;
            }),
    )
    .visible(move || list.with(|list| !list.rows.is_empty()))
    .children((columns, all))
    .key("read-chapters")
    .into_any()
}

/// 几栏一样宽。
fn share(stack: Stack) -> Stack {
    stack
        .grow(1.0)
        .shrink(1.0)
        .min_width(LengthSpec::Px(0.0))
        .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0)))
}

fn entry(chapter: &Chapter, current: Computed<Option<usize>>) -> AnyView {
    let index = chapter.index;
    let here = move || current.get() == Some(index);
    let mut item = ListItem::new(format!("{}，{}", chapter.title, chapter.at));
    {
        let layout = Arc::make_mut(&mut item.style.layout);
        layout.width = Some(LengthSpec::Fill);
        layout.min_width = Some(LengthSpec::Px(0.0));
        layout.height = Some(LengthSpec::Px(ROW));
    }
    let look = move || {
        let (weight, role) = match current.get() {
            Some(at) if at == index => (TextWeight::Semibold, SemanticColorRole::Text),
            Some(at) if at > index => (TextWeight::Regular, SemanticColorRole::Muted),
            _ => (TextWeight::Regular, SemanticColorRole::Text),
        };
        name_text(weight, role)
    };
    let mut name = untrack(look);
    name.value = chapter.title.clone().into();
    let name = widget(name).prop::<NodeStyle, StyleField>(move || look().style);
    let mut place = style::text(
        chapter.at.clone(),
        13.0,
        TextWeight::Regular,
        SemanticColorRole::Muted,
        13.0 * style::LINE_BODY,
    )
    .nowrap(true);
    place.decorative = true;
    widget(item)
        .prop::<bool, fields::list_item::selected>(here)
        .content(line(name.into_any(), widget(place).into_any()))
        .key(format!("read-chapter-{index}"))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(read_message(ReadMessage::Jump(index)));
        })
        .into_any()
}
