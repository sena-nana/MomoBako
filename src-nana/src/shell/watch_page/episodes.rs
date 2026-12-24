//! 画面下面：这一集的名字、第几集和动作排在一行，再下面是一排能换行的缩略图选集。

use nana_ui::icons_tabler::PLUS;
use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{
    AnyView, IntoView, Item, Store, StoreList, StorePath, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, JustifySpec, LayoutBox, LengthSpec, ListItem, NodeStyle, PaintContext,
    Painter, RadiusTier, SemanticColorRole, Stack, TextHorizontalAlignment,
};
use nana_ui_core::{CursorSpec, OverflowSpec, PositionSpec, SpacingStep, TextWeight};

use super::WatchSignals;
use crate::shell::ShellViewModel;
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::style::{self, column, row};
use crate::shell::files_view::{PreviewLook, thumbnail_box};
use crate::shell::group_list::{
    self, GroupHead, GroupMessage, GroupRow, RowMark, group_message, playlist_menu,
};
use crate::shell::inspect_view::image_stage::CurrentRing;
use crate::shell::inspect_view::{file_actions, preview_folder, preview_name};
use crate::shell::work_page::{PageParts, plain, plus_mark};
use crate::theme_map::tiers::{self, Edge};

/// 一格缩略图的宽高。
const WIDTH: f32 = 122.0;
const HEIGHT: f32 = 69.0;
/// 看过多少的那条线。
const LINE: f32 = 3.0;

/// 这一集叫什么、第几集。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct NameView {
    title: String,
    /// 「第 4 集，已看 3 集」；没有组时是所在的文件夹。
    line: String,
}

impl NameView {
    pub(super) fn project(model: &ShellViewModel) -> Self {
        if !super::shown(model) {
            return Self::default();
        }
        let (_, rows) = group_list::episode_list(model);
        let title = rows.into_iter().find(|row| row.current);
        Self {
            title: title.map_or_else(|| preview_name(model), |row| row.title),
            line: group_list::episode_line(model).unwrap_or_else(|| preview_folder(model)),
        }
    }
}

/// 选集的一格。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Episode {
    row: GroupRow,
    look: PreviewLook,
    /// 图下面的字：「4 潮位表」；缺的写「第 5 集」。
    caption: String,
}

pub(super) fn id(episode: &Episode) -> String {
    episode.row.key.clone()
}

/// 选集的头和每一格。只有一个文件时没有选集。
pub(super) fn list(model: &ShellViewModel) -> (Option<GroupHead>, Vec<Episode>) {
    if !super::shown(model) {
        return Default::default();
    }
    let (head, rows) = group_list::episode_list(model);
    let unit = group_list::unit(model);
    let episodes = rows
        .into_iter()
        .map(|row| {
            let mut look = PreviewLook::default();
            look.slot = row.thumbnail.clone();
            look.texture = row
                .thumbnail
                .clone()
                .filter(|path| model.files.cover_ready(path));
            look.icon = row.asset_id.is_some().then_some(super::PLACEHOLDER);
            Episode {
                caption: caption(&row, unit),
                look,
                row,
            }
        })
        .collect();
    (head, episodes)
}

/// 有编号时号写在名字前面；名字里已经写了这个号时不重复。
pub(super) fn caption(row: &GroupRow, unit: Option<&str>) -> String {
    let Some(unit) = unit else {
        return row.title.clone();
    };
    if row.asset_id.is_none() {
        // 连着缺几集时标题里已经写了是哪几集。
        return match row.title.strip_prefix("缺第 ") {
            Some(span) => format!("第 {span}"),
            None => format!("第 {} {unit}", row.number),
        };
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

/// 名字和第几集在左，加入播放集和这个文件的菜单在右。
pub(super) fn name_line(signals: WatchSignals, parts: PageParts) -> AnyView {
    let (name, group) = (signals.name, signals.group);
    let title = style::wrapping(style::text(
        "",
        22.0,
        TextWeight::Bold,
        SemanticColorRole::Text,
        22.0 * 1.35,
    ));
    let words = widget(
        column(SpacingStep::Xs)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0)
            .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0))),
    )
    .children((
        widget(title)
            .prop::<String, fields::text::value>(move || name.with(|name| name.title.clone()))
            .key("watch-title"),
        widget(style::subline(""))
            .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || {
                name.with(|name| name.line.clone())
            })
            .key("watch-line"),
    ));
    let add = widget(row(SpacingStep::Xs).grow(0.0).shrink(0.0))
        .visible(move || group.with(Option::is_some))
        .children((playlist_menu(
            group,
            plain(PLUS, "加入播放集").style,
            plus_mark(),
        ),));
    widget(
        row(SpacingStep::Md)
            .align(AlignSpec::Start)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .grow(0.0)
            .shrink(0.0),
    )
    .children((words, add, file_actions(parts.head)))
    .key("watch-name")
    .into_any()
}

type Cell = Item<Store<Vec<Episode>>, String, Episode>;

/// 选集，放不下时换行。
pub(super) fn strip(signals: WatchSignals) -> AnyView {
    let group = signals.group;
    signals
        .episodes
        .keyed(id)
        .each(cell)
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
            .visible(move || group.with(Option::is_some))
            .key("watch-episodes"),
        )
        .into_any()
}

fn cell(item: Cell) -> AnyView {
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
            WIDTH,
            HEIGHT,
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
                layout.width = Some(LengthSpec::Px(WIDTH * seen()));
            })
            .node_style()
    };
    let line = widget(Stack::column(0.0).style(untrack(progress)))
        .prop::<NodeStyle, StyleField>(progress)
        .visible(move || seen() > 0.0)
        .key(format!("watch-seen-{key}"));
    let face = widget(
        style::fixed(Stack::column(0.0), WIDTH, HEIGHT)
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
        let frame = style::fixed(Stack::column(0.0), WIDTH, HEIGHT).radius(RadiusTier::Lg);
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
        layout.width = Some(LengthSpec::Px(WIDTH));
        layout.max_width = Some(LengthSpec::Px(WIDTH));
        text
    };
    let caption = widget(untrack(caption_look))
        .prop::<String, fields::text::value>(move || {
            item.try_with(|one| one.caption.clone()).unwrap_or_default()
        })
        .prop::<NodeStyle, StyleField>(move || caption_look().style)
        .key(format!("watch-caption-{key}"));
    widget(column(SpacingStep::Sm).with_layout(|layout| {
        layout.width = Some(LengthSpec::Px(WIDTH));
        layout.min_width = Some(LengthSpec::Px(WIDTH));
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
