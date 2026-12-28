//! 连着往下读的那一列：页一张接一张往下排，一本完了是一条「往下是第几卷」，接着就是下一本的页。
//!
//! 只建视口附近的几行，每一行照算好的位置放在整列里，滚动条照整列的高。

use nana_ui::runtime::view::{
    AnyView, IntoView, Item, Store, StoreList, StorePath, computed, dynamic, untrack, widget,
};
use nana_ui::runtime::{
    AlignSpec, JustifySpec, LengthSpec, NodeStyle, RadiusTier, ScrollAxes, ScrollView,
    SemanticColorRole, Stack,
};
use nana_ui_core::{PaintColor, PositionSpec, SpacingStep, TextWeight};

use super::Layout;
use super::ReadState;
use super::pages;
use super::scroll::{self, KEYS};
use super::spread;
use super::stage::{Leaf, ReadSignals, leaf};
use crate::shell::ShellViewModel;
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::style::{self, column, row};
use crate::shell::files_view::{PreviewLook, thumbnail_box};

/// 视口上下各多建几屏。
const SPARE: f32 = 2.0;
/// 下一本封面的宽高。
const COVER: (f32, f32) = (76.0, 107.0);

/// 列里的一行。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Line {
    id: String,
    y: f32,
    size: (f32, f32),
    content: Content,
}

#[derive(Clone, Debug, PartialEq)]
enum Content {
    Page(Leaf),
    /// 两本之间：读完的叫什么，下一本叫什么、封面是哪张。
    Between {
        done: String,
        next: String,
        /// 下一本打不开的原因。
        reason: Option<String>,
        look: PreviewLook,
    },
}

pub(super) fn id(line: &Line) -> String {
    line.id.clone()
}

/// 整列多宽多高。
pub(super) fn column_size(state: &ReadState) -> (f32, f32) {
    let rows = scroll::rows(state);
    let height = rows.iter().map(|(_, height)| height).sum();
    (scroll::width(state), height)
}

/// 视口附近的几行。
pub(super) fn lines(model: &ShellViewModel) -> Vec<Line> {
    let state = &model.read;
    if state.way.layout != Layout::Strip || !state.ready() || !super::shown(model) {
        return Vec::new();
    }
    let rows = scroll::rows(state);
    let heights = rows.iter().map(|(_, height)| *height).collect::<Vec<_>>();
    let (width, view) = (scroll::width(state), state.stage().1);
    let top = spread::offset_of(&heights, state.spot);
    let (from, to) = (top - view * SPARE, top + view * (1.0 + SPARE));
    let mut y = 0.0;
    let mut lines = Vec::new();
    for (row, height) in rows {
        let start = y;
        y += height;
        if y <= from || start >= to {
            continue;
        }
        let book = &state.books[row.book];
        let size = (width, height);
        let line = if row.index < book.sizes().len() {
            let slot = pages::slot(book.serial, row.index);
            Line {
                id: slot.name(),
                y: start,
                size,
                content: Content::Page(Leaf {
                    slot,
                    size,
                    face: state.shelf.face(slot),
                }),
            }
        } else {
            let next = &state.books[row.book + 1];
            let mut look = PreviewLook::default();
            look.slot = next.thumbnail.clone();
            look.texture = next
                .thumbnail
                .clone()
                .filter(|path| model.files.cover_ready(path));
            look.icon = Some(nana_ui::icons_tabler::BOOK);
            Line {
                id: format!("read-after-{}", book.serial),
                y: start,
                size,
                content: Content::Between {
                    done: match book.name.is_empty() {
                        true => "这一本读完了".into(),
                        false => format!("{}读完了", book.name),
                    },
                    next: match &next.pages {
                        Some(Err(_)) => format!("{}打不开", next.name),
                        _ => format!("往下是{}", next.name),
                    },
                    reason: match &next.pages {
                        Some(Err(reason)) => Some(reason.clone()),
                        _ => None,
                    },
                    look,
                },
            }
        };
        lines.push(line);
    }
    lines
}

/// 滚动区和里面的一列。
pub(super) fn view(signals: ReadSignals, full: bool) -> AnyView {
    let stage = signals.stage;
    let blank = move || stage.with(|stage| stage.look.blank());
    let look = move || {
        let (width, height) = stage.with(|stage| stage.column).unwrap_or_default();
        Stack::column(0.0)
            .grow(0.0)
            .shrink(0.0)
            .with_layout(|layout| {
                layout.position = PositionSpec::Relative;
                layout.width = Some(LengthSpec::Px(width));
                layout.height = Some(LengthSpec::Px(height));
            })
            .node_style()
    };
    let list = signals
        .lines
        .keyed(id)
        .each(move |item| line(item, blank))
        .container(
            widget(Stack::column(0.0).style(untrack(look))).prop::<NodeStyle, StyleField>(look),
        );
    let centred = widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .align(AlignSpec::Center)
            .grow(0.0)
            .shrink(0.0),
    )
    .children((list,));
    widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.width = Some(LengthSpec::Fill);
        layout.min_height = Some(LengthSpec::Px(0.0));
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
    }))
    .children((centred,))
    .key(KEYS[usize::from(full)])
    .into_any()
}

type Cell = Item<Store<Vec<Line>>, String, Line>;

/// 一行，照它的位置放；画面换了只重建里面。
fn line(item: Cell, blank: impl Fn() -> PaintColor + Copy + Send + Sync + 'static) -> AnyView {
    let place = move || {
        let (y, (width, height)) = item
            .try_with(|line| (line.y, line.size))
            .unwrap_or_default();
        style::fixed(Stack::column(0.0), width, height)
            .with_layout(|layout| {
                layout.position = PositionSpec::Absolute;
                layout.offset_left = Some(LengthSpec::Px(0.0));
                layout.offset_top = Some(LengthSpec::Px(y));
            })
            .node_style()
    };
    let key = id(&item.get_untracked());
    let content = computed(move || item.try_with(|line| line.content.clone()));
    let content = dynamic(content, move |content: &Option<Content>| match content {
        Some(Content::Page(page)) => leaf(page, untrack(blank)),
        Some(Content::Between {
            done,
            next,
            reason,
            look,
        }) => between(done, next, reason.as_deref(), look),
        None => ().into_any(),
    });
    widget(Stack::column(0.0).style(untrack(place)))
        .prop::<NodeStyle, StyleField>(place)
        .children((content,))
        .key(format!("line-{key}"))
        .into_any()
}

/// 两本之间的一条：下一本的封面，旁边写读完了哪一本、往下是哪一本；下一本打不开时写原因。
fn between(done: &str, next: &str, reason: Option<&str>, look: &PreviewLook) -> AnyView {
    let text = |words: &str, size: f32, weight, opacity: f32| {
        let mut text = style::text(
            words,
            size,
            weight,
            SemanticColorRole::OnMedia,
            size * style::LINE_BODY,
        )
        .truncating();
        std::sync::Arc::make_mut(&mut text.style.layout).opacity = Some(opacity);
        widget(text)
    };
    let look = look.clone();
    let cover = thumbnail_box(
        move || look.clone(),
        COVER.0,
        COVER.1,
        RadiusTier::Md,
        "read-next-cover",
    );
    let words = widget(
        column(SpacingStep::Xs)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0)
            .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0))),
    )
    .children((
        text(done, 13.0, TextWeight::Regular, 0.7).key("read-done"),
        text(next, 22.0, TextWeight::Bold, 1.0).key("read-next"),
        reason.map(|reason| text(reason, 13.0, TextWeight::Regular, 0.7).key("read-next-reason")),
    ));
    widget(
        row(SpacingStep::PageTight)
            .align(AlignSpec::Center)
            .justify(JustifySpec::Center)
            .width(LengthSpec::Fill)
            .height(LengthSpec::Px(scroll::BETWEEN)),
    )
    .children((cover, words))
    .into_any()
}
