//! 时间线视图：按月分段、等高排满一行的图片，右侧一列年份可以跳转。
//!
//! 图片是文件列表里的条目：选择、拖动、右键菜单和框选都用卡片那一套（`cards.rs` 的 `entry_item`），
//! 只是画面换成一张没有文字的图。
//!
//! 排行算法：同一个月的图片按顺序往一行里放，每张宽 = 行高 × 宽高比。放到这一行按 [`HEIGHT`] 高排会
//! 超出时，比较「带上这张、行变矮」和「不带这张、行变高」哪个离 [`HEIGHT`] 近，取近的，再把行高调到
//! 正好排满。每个月的最后一行不拉伸。文件按时间倒序一页一页读回来，读到哪排到哪。

use std::cell::RefCell;
use std::sync::Arc;

use nana_ui::runtime::VirtualAlignment;
use nana_ui::runtime::view::{
    AnyView, IntoView, NodeRef, Signal, VirtualListRef, each, each_virtual, signal,
    virtual_list_ref, widget,
};
use nana_ui::runtime::{
    AlignSpec, LengthSpec, ScrollAxes, ScrollView, SegmentedControl, SegmentedOption,
    SegmentedOptionChosen, SelectionChrome, SelectionOrientation, SemanticColorRole, Stack,
};
use nana_ui_core::{SpacingStep, TextWeight};

use super::super::ShellViewModel;
use super::super::files::FileRow;
use super::super::library_kind::{LibraryView, ViewLayout};
use super::super::library_views::{ViewBody, first_key, words};
use super::cards::{self, Cards};
use super::style;
use super::virtual_rows::RowSlot;
use crate::backend::services::repository::date_bucket;
use crate::theme_map::tiers::{self, Edge};

/// 图片行的目标高度，和不带下一张时最多拉到多高。
const HEIGHT: f32 = 104.0;
const MAX_HEIGHT: f32 = 150.0;
/// 图片之间、行之间的间距。
const GAP_STEP: SpacingStep = SpacingStep::Md;
const GAP: f32 = tiers::space_px(GAP_STEP);
/// 月份标题的高度，和它上面留的空（第一个月不留）。
const MONTH_HEIGHT: f32 = 22.0;
const MONTH_GAP_STEP: SpacingStep = SpacingStep::Xl;
/// 右侧年份列占的宽，含和图片之间的空。
const YEARS_WIDTH: f32 = 88.0;
/// 列表窄于这么多就不显示年份列。
const YEARS_MIN_LIST: f32 = 360.0;
/// 视口上下多建的高度。
const OVERSCAN: f32 = 320.0;

/// 一行的身份，也是全部内容：月份标题，或者一行图片。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum LineKey {
    Month {
        bucket: Option<Arc<str>>,
        count: usize,
        /// 量词，见 `LibraryViewsState::unit`。
        unit: Arc<str>,
        first: bool,
    },
    Tiles {
        height: u32,
        tiles: Vec<Tile>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Tile {
    key: Arc<str>,
    path: Arc<str>,
    width: u32,
}

/// 虚拟列表每次同步都克隆全部行，行放在 `Arc` 里。
type Line = Arc<LineKey>;

/// 排行要的一张图片。
#[derive(Clone, Debug, PartialEq)]
struct Shot {
    key: Arc<str>,
    path: Arc<str>,
    aspect: f32,
    bucket: Option<Arc<str>>,
}

/// 年份列的一项：年份（没有日期时为 `None`）和它第一个月的那一行。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Year {
    label: String,
    line: Line,
}

/// 排行的输入。
#[derive(Clone, Default, PartialEq)]
struct Input {
    shots: Vec<Shot>,
    counts: Vec<(String, usize)>,
    missing: usize,
    /// 数文件用的量词。
    unit: Arc<str>,
    width: f32,
    /// 右边放不放年份列。
    years: bool,
}

/// 排好的一份。
#[derive(Default)]
struct Packed {
    lines: Vec<Line>,
    years: Vec<Year>,
    show_years: bool,
}

/// 上次排的结果和它的来历。几万张照片时每次写投影都重排太慢，行的版本没变就接着用。
struct Layout {
    version: u64,
    /// 已经看过的 [`super::super::files::RowList::edits`] 条数。
    seen: usize,
    view: String,
    input: Input,
    packed: Arc<Packed>,
}

thread_local! {
    static LAYOUT: RefCell<Option<Layout>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy)]
pub(super) struct TimelineSignals {
    packed: Signal<Arc<Packed>>,
    lines: Signal<Vec<Line>>,
    years: Signal<Vec<Year>>,
    show_years: Signal<bool>,
}

impl TimelineSignals {
    pub(super) fn new(model: &ShellViewModel) -> Self {
        let signals = Self {
            packed: signal(Arc::default()),
            lines: signal(Vec::new()),
            years: signal(Vec::new()),
            show_years: signal(false),
        };
        signals.write(model);
        signals
    }

    pub(super) fn write(&self, model: &ShellViewModel) {
        let packed = packed(model);
        if self
            .packed
            .with_untracked(|current| Arc::ptr_eq(current, &packed))
        {
            return;
        }
        self.show_years.try_set_if_changed(packed.show_years);
        self.years.try_set_if_changed(packed.years.clone());
        self.lines.try_set_if_changed(packed.lines.clone());
        self.packed.set(packed);
    }
}

/// 现在的排法。行没换过、改过的行不影响排法、宽度和每月总数也没变时直接用上次的。
fn packed(model: &ShellViewModel) -> Arc<Packed> {
    thread_local! {
        static EMPTY: Arc<Packed> = Arc::default();
    }
    let Some(view) = model
        .library_views
        .view()
        .filter(|view| view.layout == ViewLayout::Timeline && showing(model))
    else {
        return EMPTY.with(Arc::clone);
    };
    LAYOUT.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some(layout) = &mut *slot {
            if layout.current(model, view) {
                return layout.packed.clone();
            }
        }
        let input = input(model, view);
        let rows = &model.files.category_rows;
        let packed = match slot.take() {
            Some(layout) if layout.input == input => layout.packed,
            _ => {
                let lines = pack(&input);
                Arc::new(Packed {
                    years: years(&lines),
                    lines,
                    show_years: input.years,
                })
            }
        };
        *slot = Some(Layout {
            version: rows.version(),
            seen: rows.edits().len(),
            view: view.id.clone(),
            input,
            packed: packed.clone(),
        });
        packed
    })
}

impl Layout {
    fn current(&mut self, model: &ShellViewModel, view: &LibraryView) -> bool {
        let rows = &model.files.category_rows;
        let (width, years) = measure(model);
        let views = &model.library_views;
        let same = self.version == rows.version()
            && self.view == view.id
            && self.input.width == width
            && self.input.years == years
            && self.input.missing == views.counts().1
            && *self.input.unit == *views.unit()
            && self.input.counts.len() == views.groups().len()
            && self
                .input
                .counts
                .iter()
                .zip(views.groups())
                .all(|((label, count), group)| *label == group.label && *count == group.count);
        let edits = rows.edits();
        let kept = same
            && edits
                .get(self.seen..)
                .unwrap_or_default()
                .iter()
                .all(|&index| {
                    rows.get(index).map(|row| shot(row, view)).as_ref()
                        == self.input.shots.get(index)
                });
        if kept {
            self.seen = edits.len();
        }
        kept
    }
}

/// 正在画时间线：时间线视图，而且没有选列表展示方式。
pub(super) fn showing(model: &ShellViewModel) -> bool {
    matches!(model.library_views.body(), Some(ViewBody::Timeline))
        && !model.files.display_mode.is_list()
}

/// 图片区的宽，和右边放不放年份列。
fn measure(model: &ShellViewModel) -> (f32, bool) {
    let width = super::list_width(model);
    let years = width >= YEARS_MIN_LIST;
    (if years { width - YEARS_WIDTH } else { width }, years)
}

fn input(model: &ShellViewModel, view: &LibraryView) -> Input {
    let (width, years) = measure(model);
    Input {
        shots: model
            .files
            .category_rows
            .iter()
            .map(|row| shot(row, view))
            .collect(),
        counts: model
            .library_views
            .groups()
            .iter()
            .map(|group| (group.label.clone(), group.count))
            .collect(),
        missing: model.library_views.counts().1,
        unit: model.library_views.unit().into(),
        width,
        years,
    }
}

fn shot(row: &FileRow, view: &LibraryView) -> Shot {
    let unit = view
        .group_by
        .first()
        .and_then(|field| field.split_once(':'))
        .map_or("month", |(_, unit)| unit);
    let bucket = row
        .metadata
        .get(first_key(view))
        .and_then(|value| value.as_str())
        .and_then(|text| date_bucket(text, unit));
    Shot {
        key: row.key().into(),
        path: row.path.as_str().into(),
        aspect: cards::aspect(row.pixel_width, row.pixel_height),
        bucket: bucket.map(Into::into),
    }
}

/// 按月分段排行。同一个月总是一段，先后按第一次出现，没有日期的放最后。
fn pack(input: &Input) -> Vec<Line> {
    let mut months: Vec<(Option<Arc<str>>, Vec<&Shot>)> = Vec::new();
    let mut undated = Vec::new();
    for shot in &input.shots {
        let Some(bucket) = &shot.bucket else {
            undated.push(shot);
            continue;
        };
        // 文件已经按时间排好，几乎总是最后一段。
        match months
            .iter_mut()
            .rev()
            .find(|(month, _)| month.as_ref() == Some(bucket))
        {
            Some((_, shots)) => shots.push(shot),
            None => months.push((Some(bucket.clone()), vec![shot])),
        }
    }
    if !undated.is_empty() {
        months.push((None, undated));
    }
    let mut lines = Vec::new();
    for (index, (bucket, shots)) in months.into_iter().enumerate() {
        let known = match &bucket {
            Some(bucket) => input
                .counts
                .iter()
                .find(|(label, _)| **label == **bucket)
                .map_or(0, |(_, count)| *count),
            None => input.missing,
        };
        lines.push(Arc::new(LineKey::Month {
            bucket,
            count: known.max(shots.len()),
            unit: input.unit.clone(),
            first: index == 0,
        }));
        lines.extend(tile_lines(&shots, input.width));
    }
    lines
}

fn tile_lines(shots: &[&Shot], width: f32) -> Vec<Line> {
    let width = width.max(1.0);
    let mut lines = Vec::new();
    let mut start = 0;
    let mut ratio = 0.0;
    // 这几张排满一行时的行高。
    let height_of = |ratio: f32, count: usize| (width - GAP * (count - 1) as f32) / ratio;
    for (index, shot) in shots.iter().enumerate() {
        let count = index - start + 1;
        let with = height_of(ratio + shot.aspect, count);
        if with > HEIGHT {
            ratio += shot.aspect;
            continue;
        }
        let without = if count > 1 {
            height_of(ratio, count - 1)
        } else {
            f32::MAX
        };
        if without <= MAX_HEIGHT && without - HEIGHT < HEIGHT - with {
            lines.push(tiles(&shots[start..index], without));
            start = index;
            ratio = shot.aspect;
        } else {
            lines.push(tiles(&shots[start..=index], with));
            start = index + 1;
            ratio = 0.0;
        }
    }
    if start < shots.len() {
        lines.push(tiles(&shots[start..], HEIGHT));
    }
    lines
}

fn tiles(shots: &[&Shot], height: f32) -> Line {
    Arc::new(LineKey::Tiles {
        height: height.to_bits(),
        tiles: shots
            .iter()
            .map(|shot| Tile {
                key: shot.key.clone(),
                path: shot.path.clone(),
                width: (height * shot.aspect).to_bits(),
            })
            .collect(),
    })
}

fn years(lines: &[Line]) -> Vec<Year> {
    let mut years: Vec<Year> = Vec::new();
    for line in lines {
        let LineKey::Month { bucket, .. } = &**line else {
            continue;
        };
        let label = year_label(bucket.as_deref());
        if years.iter().all(|year| year.label != label) {
            years.push(Year {
                label,
                line: line.clone(),
            });
        }
    }
    years
}

fn year_label(bucket: Option<&str>) -> String {
    bucket
        .map(|bucket| bucket.split('-').next().unwrap_or(bucket).to_string())
        .unwrap_or_else(|| words::month(None))
}

fn line_height(line: &LineKey) -> f32 {
    match line {
        LineKey::Month { first, .. } => {
            let above = if *first {
                0.0
            } else {
                tiers::space_px(MONTH_GAP_STEP)
            };
            above + MONTH_HEIGHT + GAP
        }
        LineKey::Tiles { height, .. } => f32::from_bits(*height) + GAP,
    }
}

/// 全部图片在内容里的位置，键盘移动和框选用，还没建出来的也在里面。
pub(super) fn slots(model: &ShellViewModel) -> Vec<RowSlot> {
    let mut slots = Vec::new();
    let mut y = 0.0;
    for line in &packed(model).lines {
        if let LineKey::Tiles { height, tiles } = &**line {
            let mut x = 0.0;
            for tile in tiles {
                let width = f32::from_bits(tile.width);
                slots.push(RowSlot {
                    path: tile.path.to_string(),
                    x,
                    y,
                    width,
                    height: f32::from_bits(*height),
                });
                x += width + GAP;
            }
        }
        y += line_height(line);
    }
    slots
}

/// 时间线的句柄：跳到某一年，和现在看到哪一年。
#[derive(Clone)]
pub(super) struct TimelineHandle {
    list: VirtualListRef<Line>,
    current: Signal<String>,
}

impl TimelineHandle {
    pub(super) fn new(signals: TimelineSignals) -> Self {
        let first = signals
            .years
            .with_untracked(|years| years.first().map(|year| year.label.clone()));
        Self {
            list: virtual_list_ref(),
            current: signal(first.unwrap_or_default()),
        }
    }

    /// 滚动以后，把视口顶上那一行所在的年份标出来。
    pub(super) fn follow(&self, signals: TimelineSignals) {
        let Some((top, _)) = self.list.first_visible() else {
            return;
        };
        let label = signals.lines.with_untracked(|lines| {
            let at = lines.iter().position(|line| *line == top)?;
            lines[..=at].iter().rev().find_map(|line| match &**line {
                LineKey::Month { bucket, .. } => Some(year_label(bucket.as_deref())),
                LineKey::Tiles { .. } => None,
            })
        });
        if let Some(label) = label {
            self.current.try_set_if_changed(label);
        }
    }
}

/// 时间线的图片，跟着外层滚动区虚拟化。
pub(super) fn timeline(
    signals: TimelineSignals,
    cards: Cards,
    scroll: NodeRef,
    handle: &TimelineHandle,
) -> AnyView {
    each_virtual(signals.lines, Line::clone, HEIGHT + GAP, move |line| {
        line_view(&line, cards)
    })
    .measured()
    .overscan(OVERSCAN)
    .within(scroll)
    .list_ref(handle.list.clone())
    .key("library-timeline")
    .into_any()
}

fn line_view(line: &LineKey, cards: Cards) -> AnyView {
    match line {
        LineKey::Month {
            bucket,
            count,
            unit,
            first,
        } => month_view(bucket.as_deref(), words::files(unit, *count), *first),
        LineKey::Tiles { height, tiles } => {
            let height = f32::from_bits(*height);
            let views = tiles
                .iter()
                .map(|tile| {
                    let width = f32::from_bits(tile.width);
                    cards::photo_tile(&tile.key, &tile.path, width, height, cards)
                })
                .collect::<Vec<_>>();
            widget(
                style::row(GAP_STEP)
                    .align(AlignSpec::Start)
                    .with_layout(|layout| tiers::padding(layout, &[Edge::Bottom], GAP_STEP)),
            )
            .children(views)
            .into_any()
        }
    }
}

fn month_view(bucket: Option<&str>, amount: String, first: bool) -> AnyView {
    widget(
        style::row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .with_layout(move |layout| {
                if !first {
                    tiers::padding(layout, &[Edge::Top], MONTH_GAP_STEP);
                }
                tiers::padding(layout, &[Edge::Bottom], GAP_STEP);
            }),
    )
    .children((
        widget(
            style::text(
                words::month(bucket),
                14.0,
                TextWeight::Bold,
                SemanticColorRole::Text,
                MONTH_HEIGHT,
            )
            .nowrap(true),
        ),
        widget(style::small_muted(amount).nowrap(true)),
    ))
    .into_any()
}

/// 右侧的年份列。点一年滚到那一年最近的月份。
pub(super) fn year_column(signals: TimelineSignals, handle: TimelineHandle) -> AnyView {
    let current = handle.current;
    let options = each(signals.years, Year::clone, move |year: Year| {
        let (label, list) = (year.label.clone(), handle.list.clone());
        widget(SegmentedOption::new(year.label.clone()))
            .selected(move || current.with(|current| *current == label))
            .key(format!("timeline-year-{}", style::key_part(&year.label)))
            .on_cx(move |_, _: &SegmentedOptionChosen, _| {
                list.scroll_to(&year.line, VirtualAlignment::Start);
                current.try_set_if_changed(year.label.clone());
            })
    });
    let mut strip = SegmentedControl::new()
        .label("年份")
        .chrome(SelectionChrome::Tabs);
    strip.orientation = SelectionOrientation::Vertical;
    {
        let layout = Arc::make_mut(&mut strip.style.layout);
        layout.direction = Some(nana_ui_core::FlexDirection::Column);
        layout.align_items = AlignSpec::End;
    }
    strip.style.set_control_height(None);
    let years = widget(
        Stack::column(0.0)
            .align(AlignSpec::End)
            .with_layout(|layout| {
                tiers::padding(layout, &[Edge::Top], SpacingStep::Xxxl);
                tiers::padding(layout, &[Edge::Right], SpacingStep::PageTight);
            }),
    )
    .children((widget(strip).children((options,)).key("timeline-years"),));
    // 年份多或者窗口矮时自己滚动，不盖住状态条。
    widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.width = Some(LengthSpec::Px(YEARS_WIDTH));
        layout.min_height = Some(LengthSpec::Px(0.0));
        layout.flex_grow = Some(0.0);
        layout.flex_shrink = Some(0.0);
    }))
    .visible(signals.show_years)
    .children((years,))
    .key("timeline-year-column")
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shots(list: &[(&str, f32)]) -> Vec<Shot> {
        list.iter()
            .enumerate()
            .map(|(index, (bucket, aspect))| Shot {
                key: format!("file:{index}").into(),
                path: format!("{index}.jpg").into(),
                aspect: *aspect,
                bucket: (!bucket.is_empty()).then(|| (*bucket).into()),
            })
            .collect()
    }

    fn input(list: &[(&str, f32)]) -> Input {
        Input {
            shots: shots(list),
            width: 420.0,
            ..Input::default()
        }
    }

    /// 除了每个月最后一行，图片正好排满一行，行高离目标不远。
    #[test]
    fn full_lines_fill_the_width() {
        let lines = pack(&input(&[("2026-10", 1.5); 20]));
        let rows = lines
            .iter()
            .filter_map(|line| match &**line {
                LineKey::Tiles { height, tiles } => Some((f32::from_bits(*height), tiles)),
                LineKey::Month { .. } => None,
            })
            .collect::<Vec<_>>();
        assert!(rows.len() > 3);
        for (height, tiles) in &rows[..rows.len() - 1] {
            let used = tiles
                .iter()
                .map(|tile| f32::from_bits(tile.width))
                .sum::<f32>()
                + GAP * (tiles.len() - 1) as f32;
            assert!((used - 420.0).abs() < 0.5, "{used}");
            assert!((70.0..=MAX_HEIGHT).contains(height), "{height}");
        }
        let placed = rows.iter().map(|(_, tiles)| tiles.len()).sum::<usize>();
        assert_eq!(placed, 20, "一张不多一张不少");
    }

    /// 没有日期的不管夹在哪里都排在最后，同一个月只有一段，年份按出现的先后。
    #[test]
    fn months_are_grouped_and_undated_goes_last() {
        let lines = pack(&input(&[
            ("2026-10", 1.0),
            ("", 1.0),
            ("2026-07", 1.0),
            ("2024-01", 1.0),
            ("2026-10", 1.0),
        ]));
        let months = lines
            .iter()
            .filter_map(|line| match &**line {
                LineKey::Month { bucket, count, .. } => {
                    Some((words::month(bucket.as_deref()), *count))
                }
                LineKey::Tiles { .. } => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            months,
            [
                ("2026 年 10 月".into(), 2),
                ("2026 年 7 月".into(), 1),
                ("2024 年 1 月".into(), 1),
                ("无日期".into(), 1),
            ]
        );
        let labels = years(&lines)
            .into_iter()
            .map(|year| year.label)
            .collect::<Vec<_>>();
        assert_eq!(labels, ["2026", "2024", "无日期"]);
    }
}
