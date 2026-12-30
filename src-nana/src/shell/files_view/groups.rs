//! 封面视图：一组一张卡片（专辑、艺术家、相机），或者列表展示方式下一组一行。
//!
//! 卡片宽度按列表宽均分，每列至少 [`COLUMN`] 宽；封面是正方形。行走虚拟列表，只建视口附近的。
//! 单击选中，右侧详情给出播放、打开和编辑；400 毫秒内连点直接打开。能多选、拖出去和右键，拿的都是整组。封面缩略图取自和组一一对应的
//! 代表文件行（见 `library_views/reduce.rs` 的 `show_covers`）。

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{
    AnyView, IntoView, NodeRef, Signal, Store, StoreList, StorePath, each_virtual, node_ref,
    signal, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, LengthSpec, ListItem, RadiusTier, SecondaryPress, SemanticColorRole, Stack,
};
use nana_ui_core::{SpacingStep, TextWeight};

use super::super::files::{FileContext, FileRow, FilesMessage, NavigationKey, fold};
use super::super::library_views::{LibraryViewMessage, ViewBody, words};
use super::super::pointer_gesture::{EntryKind, EntryNode, register_entry};
use super::super::{ShellMessage, ShellViewModel};
use super::cards::{self, GroupFace, PreviewLook, preview_box};
use super::style;
use super::virtual_rows::RowSlot;
use crate::backend::services::repository::{EntryGroup, FileBrowserEntry};
use crate::theme_map::tiers::{self, Edge};

/// 组卡片的键的开头，快捷键据此认出焦点在组卡片上。
pub(in crate::shell) const GROUP_CARD: &str = "library-group-";

/// 一组的卡片的键。
pub(in crate::shell) fn card_key(group_id: &str) -> String {
    format!("{GROUP_CARD}{}", style::key_part(group_id))
}

/// 一列至少多宽。
const COLUMN: f32 = 128.0;
/// 卡片之间的间距。
const GAP_STEP: SpacingStep = SpacingStep::Xl;
const GAP: f32 = tiers::space_px(GAP_STEP);
/// 列表展示方式的行距和封面边长。
const LIST_GAP_STEP: SpacingStep = SpacingStep::Md;
const LIST_COVER: f32 = 56.0;
/// 卡片内边距和边框，算封面边长用。
const CARD_INSET: f32 = tiers::space_px(SpacingStep::Md) + tiers::hairline_px();
/// 封面和文字之间、文字三行的高度，估行高用。
const TEXT_HEIGHT: f32 = tiers::space_px(SpacingStep::Md) + 22.0 + 18.6 * 2.0 + 8.0;
/// 视口上下多建的高度。
const OVERSCAN: f32 = 240.0;

/// 一张组卡片。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct GroupCard {
    id: Arc<str>,
    label: String,
    lead: String,
    tail: String,
    preview: PreviewLook,
    selected: bool,
}

type GroupCards = Store<Vec<GroupCard>>;

/// 一行：这一行的组和每张的宽。宽为 0 时是列表展示方式，一组占一行。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Line {
    ids: Vec<Arc<str>>,
    width: u32,
}

/// 封面视图的常驻信号。
#[derive(Clone, Copy)]
pub(super) struct GroupSignals {
    cards: GroupCards,
    lines: Signal<Vec<Line>>,
}

impl GroupSignals {
    pub(super) fn new(model: &ShellViewModel) -> Self {
        let signals = Self {
            cards: nana_ui::runtime::view::store(Vec::new()),
            lines: signal(Vec::new()),
        };
        signals.write(model);
        signals
    }

    pub(super) fn write(&self, model: &ShellViewModel) {
        let cards = project(model);
        let list = model.files.display_mode.is_list();
        let ids = cards.iter().map(|card| card.id.clone()).collect::<Vec<_>>();
        let (columns, width) = shape(super::list_width(model), list);
        let lines = ids
            .chunks(columns)
            .map(|ids| Line {
                ids: ids.to_vec(),
                width: width.to_bits(),
            })
            .collect::<Vec<_>>();
        let changed = untrack(|| self.cards.try_with(|old| *old != cards)).unwrap_or(false);
        if changed {
            self.cards.set(cards);
        }
        self.lines.try_set_if_changed(lines);
    }
}

fn project(model: &ShellViewModel) -> Vec<GroupCard> {
    let views = &model.library_views;
    let (Some(ViewBody::Groups(groups)), Some(view)) = (views.body(), views.view()) else {
        return Vec::new();
    };
    groups
        .iter()
        .enumerate()
        .map(|(index, group)| {
            let (lead, tail) = words::card_lines(view, views.unit(), group);
            GroupCard {
                id: group.group_id.as_str().into(),
                label: group.label.clone(),
                lead,
                tail,
                preview: cover(model, index),
                selected: views.is_chosen(&group.group_id),
            }
        })
        .collect()
}

/// 第 `index` 组的封面。代表文件的行还没换上时先画占位。
pub(super) fn cover(model: &ShellViewModel, index: usize) -> PreviewLook {
    model
        .files
        .category_rows
        .get(index)
        .map(PreviewLook::of)
        .unwrap_or_default()
}

/// 选着的前几组的封面，详情里叠成一摞。
pub(super) fn chosen_covers(model: &ShellViewModel, most: usize) -> Vec<PreviewLook> {
    let views = &model.library_views;
    let groups = views.groups().iter().enumerate();
    groups
        .filter(|(_, group)| views.is_chosen(&group.group_id))
        .take(most)
        .map(|(index, _)| cover(model, index))
        .collect()
}

/// 列表里 `paths` 所在的前几张卡片画着什么。折起来的一组只算一张，封面视图里 `paths` 是选着的组。
///
/// 从头找，凑够 `most` 张就停；找到的里有折起来的组时，再走一遍把它的成员收齐，封面才和列表里的一样。
pub(in crate::shell) fn card_looks(
    model: &ShellViewModel,
    paths: &[String],
    most: usize,
) -> Vec<PreviewLook> {
    if model.library_views.shows_groups() {
        return chosen_covers(model, most);
    }
    let folding = model.files.folds_groups();
    let group = |row: &FileRow| {
        let group = row.asset_group.as_ref();
        let group = group.filter(|group| folding && group.count > 1);
        group.map(|group| group.key.clone())
    };
    let paths = paths.iter().map(String::as_str).collect::<HashSet<_>>();
    let rows = model.files.listed_rows(&FileContext::from_model(model));
    let mut found: Vec<(&FileRow, Option<String>)> = Vec::new();
    for row in &rows {
        if found.len() == most {
            break;
        }
        if !paths.contains(row.path.as_str()) {
            continue;
        }
        let key = group(row);
        if key.is_none() || found.iter().all(|(_, other)| *other != key) {
            found.push((row, key));
        }
    }
    let keys = found.iter().filter_map(|(_, key)| key.as_ref());
    let keys = keys.collect::<HashSet<_>>();
    let folds = if keys.is_empty() {
        Vec::new()
    } else {
        let members = rows.iter().copied();
        fold(
            members.filter(|row| group(row).is_some_and(|key| keys.contains(&key))),
            true,
        )
    };
    let looks = found.iter().map(|(row, key)| {
        let mut folds = folds.iter();
        let card = folds.find(|card| key.is_some() && group(card.lead) == *key);
        card.map_or_else(|| PreviewLook::of(row), GroupFace::cover)
    });
    looks.collect()
}

/// 一组的代表文件，只为走文件行的缩略图队列。
pub(in crate::shell) fn cover_row(group: &EntryGroup) -> FileRow {
    let name = group
        .cover_path
        .rsplit('/')
        .next()
        .unwrap_or(&group.cover_path)
        .to_string();
    FileRow::from_entry(&FileBrowserEntry {
        work_folder: None,
        path: group.cover_path.clone(),
        extension: name
            .rsplit_once('.')
            .map(|(_, extension)| extension.to_lowercase()),
        name,
        kind: "file".into(),
        size_bytes: None,
        size_label: None,
        modified_at: None,
        asset_id: None,
        status: None,
        thumbnail_path: group.cover_thumbnail_path.clone(),
        thumbnail_custom: false,
        hardlink_group_id: None,
        hardlink_state: None,
        tags: Vec::new(),
        alias_paths: Vec::new(),
        folder_metadata: None,
        metadata: BTreeMap::new(),
        is_virtual: false,
        asset_kind: None,
        asset_group: None,
        thumbnail_size: None,
        provider_id: None,
        provider_item_id: None,
        source_payload: None,
        local_absolute_path: None,
    })
}

/// 几列、每张多宽。
fn shape(width: f32, list: bool) -> (usize, f32) {
    if list {
        return (1, 0.0);
    }
    let count = (((width + GAP) / (COLUMN + GAP)).floor() as usize).max(1);
    let card = (width - GAP * (count - 1) as f32) / count as f32;
    (count, card.max(1.0).floor())
}

fn line_height(card: f32) -> f32 {
    if card > 0.0 {
        card + TEXT_HEIGHT + GAP
    } else {
        LIST_COVER + CARD_INSET * 2.0 + tiers::space_px(LIST_GAP_STEP)
    }
}

/// 全部卡片的位置，键盘移动用，还没建出来的也在里面。`path` 是组的标识。
pub(in crate::shell) fn slots(model: &ShellViewModel) -> Vec<RowSlot> {
    slots_at(model, super::list_width(model))
}

/// 列表内容宽是 `width` 时全部卡片的位置。
pub(in crate::shell) fn slots_at(model: &ShellViewModel, width: f32) -> Vec<RowSlot> {
    let (columns, card) = shape(width, model.files.display_mode.is_list());
    let height = line_height(card);
    model
        .library_views
        .groups()
        .iter()
        .enumerate()
        .map(|(index, group)| RowSlot {
            path: group.group_id.clone(),
            x: (index % columns) as f32 * (card + GAP),
            y: (index / columns) as f32 * height,
            width: if card > 0.0 { card } else { width },
            height: height - GAP,
        })
        .collect()
}

/// 方向键从选中的组移到哪一组。
pub(in crate::shell) fn next_group(
    model: &ShellViewModel,
    direction: NavigationKey,
) -> Option<String> {
    let current = model.library_views.primary_group();
    super::super::files::next_slot(
        &slots(model),
        current.map(|group| group.group_id.as_str()),
        direction,
    )
}

/// 封面视图的内容，跟着外层滚动区虚拟化。
pub(super) fn group_grid(signals: GroupSignals, scroll: NodeRef) -> AnyView {
    let height = signals.lines.with_untracked(|lines| {
        line_height(lines.first().map_or(0.0, |line| f32::from_bits(line.width)))
    });
    let cards = signals.cards;
    each_virtual(signals.lines, Line::clone, height, move |line| {
        line_view(&line, cards)
    })
    .measured()
    .overscan(OVERSCAN)
    .within(scroll)
    .key("library-groups")
    .into_any()
}

fn line_view(line: &Line, cards: GroupCards) -> AnyView {
    let width = f32::from_bits(line.width);
    let views = line
        .ids
        .iter()
        .map(|id| card(id, width, cards))
        .collect::<Vec<_>>();
    let gap = if width > 0.0 { GAP_STEP } else { LIST_GAP_STEP };
    widget(
        style::row(GAP_STEP)
            .align(AlignSpec::Start)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .with_layout(move |layout| tiers::padding(layout, &[Edge::Bottom], gap)),
    )
    .children(views)
    .into_any()
}

/// 点了一张组卡片：连点打开，否则选中。
fn activation(group_id: &str) -> ShellMessage {
    ShellMessage::LibraryView(match super::grid::second_click(group_id) {
        Some(group_id) => LibraryViewMessage::OpenGroup {
            group_id,
            select_all: false,
        },
        None => LibraryViewMessage::SelectGroup(group_id.to_string()),
    })
}

/// 一张组卡片。`width` 为 0 时横排成一行。
fn card(id: &Arc<str>, width: f32, cards: GroupCards) -> AnyView {
    let item = cards
        .keyed((|card: &GroupCard| card.id.clone()) as fn(&GroupCard) -> Arc<str>)
        .at(id);
    let list = width <= 0.0;
    let current = untrack(|| item.try_with(GroupCard::clone));
    let Some(current) = current else {
        eprintln!("Nana 组卡片不在投影里：{id}");
        return ().into_any();
    };
    let key = style::key_part(id);
    let read = move |pick: fn(&GroupCard) -> String| {
        move || item.try_with(|card| pick(card)).unwrap_or_default()
    };
    let title = style::text(
        current.label.clone(),
        14.0,
        TextWeight::Bold,
        SemanticColorRole::Text,
        21.7,
    )
    .truncating();
    let texts = widget(
        style::column(SpacingStep::Xxs)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .shrink(1.0),
    )
    .children((
        widget(title)
            .prop::<String, fields::text::value>(read(|card| card.label.clone()))
            .key("title"),
        widget(style::small_muted(current.lead.clone()).truncating())
            .prop::<String, HiddenWhenEmpty<fields::text::value>>(read(|card| card.lead.clone()))
            .key("lead"),
        widget(style::small_muted(current.tail.clone()).truncating())
            .prop::<String, fields::text::value>(read(|card| card.tail.clone()))
            .key("tail"),
    ));
    let side = if list {
        LIST_COVER
    } else {
        (width - CARD_INSET * 2.0).max(1.0)
    };
    let preview = preview_box(
        move || {
            item.try_with(|card| card.preview.clone())
                .unwrap_or_default()
        },
        Some(side),
        side,
        28.0,
        RadiusTier::Md,
        &key,
    );
    let inner = if list {
        style::row(SpacingStep::Xl).align(AlignSpec::Center)
    } else {
        style::column(SpacingStep::Md)
    };
    let card_ref = node_ref();
    let group_id = id.to_string();
    register_entry(
        card_ref,
        EntryNode {
            kind: EntryKind::Card { directory: false },
            path: group_id.clone(),
        },
    );
    let drag = cards::drag_handler(group_id.clone(), card_ref, activation);
    let menu_target = group_id.clone();
    let entry = widget(
        ListItem::new(current.label)
            .selected(current.selected)
            .style(cards::card_surface()),
    )
    .prop::<String, fields::list_item::label>(read(|card| card.label.clone()))
    .prop::<bool, fields::list_item::selected>(move || {
        item.try_with(|card| card.selected).unwrap_or(false)
    })
    .content(
        widget(inner.width(LengthSpec::Fill).min_width(LengthSpec::Px(0.0)))
            .children((preview, texts))
            .into_any(),
    )
    .key(card_key(id))
    .node_ref(card_ref)
    .on_cx(move |_, _: &Activate, cx| cx.dispatch_program_all(activation(&group_id)))
    .on_cx(drag)
    .on_cx(move |_, event: &SecondaryPress, cx| {
        cx.dispatch_program_all(super::file_message(FilesMessage::OpenEntryMenu {
            path: menu_target.clone(),
            x: event.x,
            y: event.y,
        }));
    });
    let frame = Stack::column(0.0).grow(0.0).shrink(0.0);
    let frame = if list {
        frame.width(LengthSpec::Fill).min_width(LengthSpec::Px(0.0))
    } else {
        frame.width(LengthSpec::Px(width))
    };
    widget(frame).children((entry,)).into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::services::repository::AssetGroup;
    use std::time::{Duration, Instant};

    /// 十万件里拖着折起来的一组和一张图：先后照列表，组只算一张、用组里有封面的那个；凑够就不往下找。
    #[test]
    fn the_pile_stops_at_the_first_few_cards() {
        let mut model = crate::shell::acceptance_scene("live-files-plain");
        let group = |position| AssetGroup {
            key: "番剧".into(),
            count: 2,
            position,
            label: "番剧".into(),
            title: "番剧".into(),
            subtitle: None,
            unit: None,
            noun: None,
            missing: Vec::new(),
        };
        let mut rows = (0..100_000)
            .map(|index| FileRow {
                path: format!("{index}.png"),
                kind: "file".into(),
                ..FileRow::default()
            })
            .collect::<Vec<_>>();
        rows[1].asset_group = Some(group(1));
        rows[99_999].asset_group = Some(group(2));
        rows[99_999].thumbnail_path = Some("封面.png".into());
        model.files.current_path = String::new();
        model.files.rows = rows.into();
        assert!(model.files.folds_groups());
        let pile = |paths: &[&str]| {
            let paths = paths.iter().map(|path| path.to_string());
            card_looks(&model, &paths.collect::<Vec<_>>(), 3)
        };
        let looks = pile(&["5.png", "99999.png", "1.png"]);
        assert_eq!(looks.len(), 2, "一组只算一张");
        assert!(looks[0].slot.is_some(), "组用有封面的成员");
        assert!(looks[1].slot.is_none());
        assert!(pile(&["没有.png"]).is_empty());
        let all = (0..100_000).map(|index| format!("{index}.png"));
        let all = all.collect::<Vec<_>>();
        let started = Instant::now();
        assert_eq!(card_looks(&model, &all, 3).len(), 3);
        let took = started.elapsed();
        eprintln!("十万件全拖着，凑一摞：{took:?}");
        assert!(took < Duration::from_millis(400), "{took:?}");
    }
}
