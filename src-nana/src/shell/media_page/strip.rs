//! 画面下面一排能换行的缩略图：一季的各集，或一套书的各卷。正在看的描一圈，底边是看过多少，缺的是虚线框。

use nana_ui::runtime::view::fields;
use nana_ui::runtime::view::{
    AnyView, IntoView, Item, Store, StoreList, StorePath, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, JustifySpec, LayoutBox, LengthSpec, ListItem, NodeStyle, PaintContext,
    Painter, RadiusTier, SemanticColorRole, Stack, TextHorizontalAlignment,
};
use nana_ui_core::{CursorSpec, OverflowSpec, PositionSpec, SpacingStep, TextWeight};

use super::{Medium, PageSignals};
use crate::shell::ShellViewModel;
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::style::{self, column, row};
use crate::shell::files_view::{PreviewLook, thumbnail_box};
use crate::shell::group_list::{self, GroupHead, GroupMessage, GroupRow, RowMark, group_message};
use crate::shell::inspect_view::image_stage::CurrentRing;
use crate::theme_map::tiers::{self, Edge};

/// 看过多少的那条线。
const LINE: f32 = 3.0;

/// 选集的一格。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct Episode {
    row: GroupRow,
    look: PreviewLook,
    /// 图下面的字：「4 潮位表」「第 4 卷」；缺的写「第 5 集」。
    caption: String,
}

pub(super) fn id(episode: &Episode) -> String {
    episode.row.key.clone()
}

/// 选集的头和每一格。只有一个文件时没有选集。
pub(super) fn list(model: &ShellViewModel) -> (Option<GroupHead>, Vec<Episode>) {
    let Some(medium) = super::medium(model) else {
        return Default::default();
    };
    let (head, rows) = group_list::episode_list(model);

    let episodes = rows
        .into_iter()
        .map(|row| {
            let mut look = PreviewLook::default();
            look.slot = row.thumbnail.clone();
            look.texture = row
                .thumbnail
                .clone()
                .filter(|path| model.files.cover_ready(path));
            look.icon = row.asset_id.is_some().then_some(medium.icon());
            Episode {
                caption: caption(&row, medium),
                look,
                row,
            }
        })
        .collect();
    (head, episodes)
}

/// 有编号时号写在名字前面；名字里已经写了这个号时不重复。书的封面窄，只写第几卷、第几话。
pub(super) fn caption(row: &GroupRow, medium: Medium) -> String {
    let Some(unit) = row.unit.as_deref() else {
        return row.title.clone();
    };
    if row.asset_id.is_none() {
        // 连着缺几集时标题里已经写了是哪几集。
        return match row.title.strip_prefix("缺第 ") {
            Some(span) => format!("第 {span}"),
            None => format!("第 {} {unit}", row.number),
        };
    }
    if medium == Medium::Book {
        return format!("第 {} {unit}", row.number);
    }
    // 只认末尾那段数字：「第 2 季 特别篇 3」里的 2 不是集号。
    let last = row
        .title
        .split(|letter: char| !letter.is_ascii_digit())
        .rfind(|part| !part.is_empty());
    let value = |text: &str| text.parse::<u64>().ok();
    let numbered = last.and_then(value).is_some() && last.and_then(value) == value(&row.number);
    if numbered {
        row.title.clone()
    } else {
        format!("{} {}", row.number, row.title)
    }
}

type Cell = Item<Store<Vec<Episode>>, String, Episode>;

/// 选集，放不下时换行。每一格 `size` 大，`here` 是现在该不该在这里出现。
pub(in crate::shell) fn strip(
    signals: PageSignals,
    size: (f32, f32),
    here: impl Fn() -> bool + Copy + Send + 'static,
) -> AnyView {
    let group = signals.group;
    signals
        .episodes
        .keyed(id)
        .each(move |item| cell(item, size))
        .container(
            widget(
                row(SpacingStep::PageTight)
                    .wrap(true)
                    .align(AlignSpec::Start)
                    .width(LengthSpec::Fill)
                    .min_width(LengthSpec::Px(0.0))
                    .grow(0.0)
                    .shrink(0.0),
            )
            .visible(move || group.with(Option::is_some) && here())
            .key("watch-episodes"),
        )
        .into_any()
}

fn cell(item: Cell, (width, height): (f32, f32)) -> AnyView {
    let first = item.get_untracked();
    let key = style::key_part(&first.row.key);
    let missing = first.row.asset_id.is_none();
    let current = move || item.try_with(|one| one.row.current).unwrap_or_default();
    // 看完的线是满的，看到一半的画到那里。
    let seen = move || {
        item.try_with(|one| match (one.row.mark, one.row.percent) {
            (RowMark::Finished, _) => 1.0,
            (_, Some(percent)) => percent as f32 / 100.0,
            _ => 0.0,
        })
        .unwrap_or_default()
    };
    let inside = if missing {
        let mut word = style::small_muted("缺");
        word.style.text_horizontal_alignment = TextHorizontalAlignment::Center;
        widget(word).into_any()
    } else {
        let look = move || item.try_with(|one| one.look.clone()).unwrap_or_default();
        thumbnail_box(
            look,
            width,
            height,
            RadiusTier::Lg,
            &format!("episode-{key}"),
        )
    };
    let progress = move || {
        Stack::column(0.0)
            .surface(SemanticColorRole::Accent)
            .height(LengthSpec::Px(LINE))
            .with_layout(|layout| {
                layout.position = PositionSpec::Absolute;
                layout.offset_left = Some(LengthSpec::Px(0.0));
                layout.offset_bottom = Some(LengthSpec::Px(0.0));
                layout.width = Some(LengthSpec::Px(width * seen()));
            })
            .node_style()
    };
    let line = widget(Stack::column(0.0).style(untrack(progress)))
        .prop::<NodeStyle, StyleField>(progress)
        .visible(move || seen() > 0.0)
        .key(format!("watch-seen-{key}"));
    let face = widget(
        style::fixed(Stack::column(0.0), width, height)
            .align(AlignSpec::Center)
            .justify(JustifySpec::Center)
            .with_layout(|layout| {
                layout.position = PositionSpec::Relative;
                layout.overflow_x = OverflowSpec::Hidden;
                layout.overflow_y = OverflowSpec::Hidden;
            }),
    )
    .children((inside, line));
    let frame = move || {
        let frame = style::fixed(Stack::column(0.0), width, height).radius(RadiusTier::Lg);
        let frame = if missing {
            frame.painter(Gap)
        } else {
            frame.painter(CurrentRing { current: current() })
        };
        frame
            .with_layout(|layout| {
                layout.cursor = (!missing).then_some(CursorSpec::Pointer);
            })
            .node_style()
    };
    let spoken = move || {
        item.try_with(|one| {
            let state = match one.row.mark {
                RowMark::None => "",
                RowMark::Finished => "，已完成",
                RowMark::Playing => "，正在播放",
            };
            if one.row.asset_id.is_none() {
                format!("缺{}", one.caption)
            } else {
                format!("{}{state}", one.caption)
            }
        })
        .unwrap_or_default()
    };
    let asset_id = first.row.asset_id.clone();
    let mut entry = ListItem::new(String::new()).read_only(missing);
    entry.style = untrack(frame);
    let entry = widget(entry)
        .prop::<NodeStyle, StyleField>(frame)
        .prop::<String, fields::list_item::accessible_name>(spoken)
        .content(face)
        .key(format!("watch-episode-{key}"))
        .on_cx(move |_, _: &Activate, cx| {
            if let Some(asset_id) = asset_id.as_ref().filter(|_| !untrack(current)) {
                cx.dispatch_program_all(group_message(GroupMessage::Open(asset_id.clone())));
            }
        });
    let caption_look = move || {
        let (weight, role) = match (missing, current()) {
            (true, _) => (TextWeight::Regular, SemanticColorRole::Muted),
            (_, true) => (TextWeight::Bold, SemanticColorRole::Text),
            _ => (TextWeight::Regular, SemanticColorRole::Text),
        };
        let mut text = style::text("", 13.0, weight, role, 13.0 * style::LINE_BODY).truncating();
        let layout = std::sync::Arc::make_mut(&mut text.style.layout);
        layout.width = Some(LengthSpec::Px(width));
        layout.max_width = Some(LengthSpec::Px(width));
        text
    };
    let caption = widget(untrack(caption_look))
        .prop::<String, fields::text::value>(move || {
            item.try_with(|one| one.caption.clone()).unwrap_or_default()
        })
        .prop::<NodeStyle, StyleField>(move || caption_look().style)
        .key(format!("watch-caption-{key}"));
    widget(column(SpacingStep::Sm).with_layout(|layout| {
        layout.width = Some(LengthSpec::Px(width));
        layout.min_width = Some(LengthSpec::Px(width));
        layout.flex_grow = Some(0.0);
        layout.flex_shrink = Some(0.0);
        // 当前那一格的描边在格子外面。
        tiers::padding(layout, &[Edge::Top], SpacingStep::Xs);
    }))
    .children((entry, caption))
    .key(format!("watch-cell-{key}"))
    .into_any()
}

/// 缺的那一格：虚线框。
#[derive(Clone, Copy, Debug)]
struct Gap;

impl Painter for Gap {
    /// 沿四边画一段段短线，段长和空一样，两端都落在角上；圆角小，直接画到角。
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let bounds = cx.bounds();
        let width = tiers::hairline_px();
        let mut dash = |x: f32, y: f32, width: f32, height: f32| {
            let rect = LayoutBox {
                x: bounds.x + x,
                y: bounds.y + y,
                width,
                height,
            };
            cx.rounded_rect(
                rect,
                0.0,
                nana_ui::runtime::BoxPaint::fill(SemanticColorRole::BorderStrong),
            );
        };
        for (start, length) in dashes(bounds.width) {
            dash(start, 0.0, length, width);
            dash(start, bounds.height - width, length, width);
        }
        for (start, length) in dashes(bounds.height) {
            dash(0.0, start, width, length);
            dash(bounds.width - width, start, width, length);
        }
        cx.draw_default();
    }

    fn paint_key(&self) -> u64 {
        13
    }
}

/// 一条边上每段短线的起点和长。段和空交替，头尾都是段，所以一共奇数份。
fn dashes(length: f32) -> impl Iterator<Item = (f32, f32)> {
    const DASH: f32 = 4.0;
    let parts = ((length / DASH).round().max(1.0) as usize) | 1;
    let part = length / parts as f32;
    (0..parts)
        .step_by(2)
        .map(move |index| (index as f32 * part, part))
}
