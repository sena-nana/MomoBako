//! 文件列表的虚拟行：只构建视口和预取范围内的卡片。
//!
//! 一组条目先排成「行」再交给 `each_virtual`：列表模式一张卡片一行；网格和自适应按列表
//! 宽度把卡片装进一行（行内、行间都隔 `Xxl`）；段落和版面一行是一块定高的板子（见 `board_lines.rs`）；瀑布流先按 CSS 多列的规则分好列，每列各自虚拟化。
//! 所有虚拟列表都跟着同一个列表滚动区滚动（`within`），行高按内容量（`measured`）。
//! 每一行下面都带组内间距，行高就等于估算值（卡片设计尺寸 + 间距），量过以后位置也不跳；
//! 最后一行多出来的间距由外层的负下边距抵掉。
//!
//! 列表常驻：行的身份（[`LineKey`]）是这一行每张卡片的条目键、外框尺寸和标题下的小字行数。
//! 身份没变的行一直留着，卡片的字段绑在卡片仓上；插入、删除、改名或换列宽重新装行时只有身份变了的行重建。
//! 展示方式变了，或者瀑布流的列数、列宽变了（列宽跟着列表宽度连续变），整组按新排法重建。

use std::sync::Arc;

use nana_ui::runtime::view::{
    AnyView, Computed, IntoView, NodeRef, Signal, computed, dynamic, each_virtual, widget,
};
use nana_ui::runtime::{AlignSpec, LengthSpec, SemanticColorRole, Stack};
use nana_ui_core::{PositionSpec, SpacingStep, TextWeight};

use super::super::ShellViewModel;
use super::super::files::{DisplayMode, FileContext, Folded, SortField, local_time};
use super::super::plugin_ui::{PluginUis, Preferences};
use super::board_lines;
use super::cards::{self, CardBox, CardCell, CardFace, Cards};
use super::style;
use crate::theme_map::tiers::{self, Edge};

/// 组内卡片的行列间距档。
pub(super) const GAP_STEP: SpacingStep = SpacingStep::Xxl;
/// 组内卡片的行列间距（默认主题），排行和估算用。
pub(super) const GAP: f32 = tiers::space_px(GAP_STEP);
/// 列表模式卡片之间的间距档。
const LIST_GAP_STEP: SpacingStep = SpacingStep::Md;
/// 列表模式卡片之间的间距（默认主题）。
const LIST_GAP: f32 = tiers::space_px(LIST_GAP_STEP);
/// 瀑布流的列宽。
pub(super) const MASONRY_COLUMN: f32 = 164.0;
/// 视口上下各多建 240px 的行，滚动时不露白，也不把视口以外太多的卡片建出来。
const OVERSCAN: f32 = 240.0;
/// 列表卡片：上下各一根发丝边，至少 72 高（`min-height: 72px`）。
const LIST_CARD_HEIGHT: f32 = cards::LIST_MIN_HEIGHT + tiers::hairline_px() * 2.0;

/// 行里一格的身份：条目键、外框尺寸（按位）、标题下的小字行数、由谁画和列表模式的列。小字行数变了卡片高度跟着变，
/// 按内容量高的虚拟行要整行重建、重新量。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct CellKey {
    key: Arc<str>,
    geometry: [u32; 5],
    at: Option<[u32; 2]>,
    lines: usize,
    tile: u64,
    columns: Arc<[SortField]>,
}

/// 一行的身份：这一行每张卡片的条目键和外框尺寸；板子再加上高度和段标题。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct LineKey(Arc<[CellKey]>, u32, Option<Heading>);

/// 段落布局里一段的标题，挂在这一段的第一块上。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Heading {
    pub title: String,
    pub detail: String,
    /// 在图片左边；否则在图片上面。
    pub aside: bool,
}

/// 虚拟列表的一行。虚拟列表每次同步都会克隆全部行，所以行放在 `Arc` 里，克隆只加引用计数。
#[derive(Debug)]
pub(super) struct CardLine {
    pub key: LineKey,
    pub cells: Vec<CardCell>,
    /// 定高的板子，高度含下面的间距；顺着排的行没有。
    pub board: Option<f32>,
    pub heading: Option<Heading>,
}

impl CardLine {
    fn new(cells: Vec<CardCell>) -> Arc<Self> {
        Self::build(cells, None, None)
    }

    /// 一块板子：卡片按各自的坐标摆在里面。
    pub(super) fn board(cells: Vec<CardCell>, height: f32, heading: Option<Heading>) -> Arc<Self> {
        Self::build(cells, Some(height), heading)
    }

    fn build(cells: Vec<CardCell>, board: Option<f32>, heading: Option<Heading>) -> Arc<Self> {
        let key = cells
            .iter()
            .map(|cell| CellKey {
                key: cell.key.clone(),
                geometry: cell.geometry.bits(),
                at: cell.at.map(|(x, y)| [x.to_bits(), y.to_bits()]),
                lines: cell.lines,
                tile: cell.tile,
                columns: cell.columns.clone(),
            })
            .collect();
        Arc::new(Self {
            key: LineKey(key, board.unwrap_or(0.0).to_bits(), heading.clone()),
            cells,
            board,
            heading,
        })
    }
}

/// 同一身份的行画出来一样：卡片的字段另由卡片仓绑定。
impl PartialEq for CardLine {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for CardLine {}

/// 一组卡片的排法：展示方式，瀑布流再加列数和列宽。排法变了整组重建。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct GroupShape {
    pub mode: DisplayMode,
    pub columns: usize,
    pub column_width: f32,
}

impl Default for GroupShape {
    fn default() -> Self {
        Self {
            mode: DisplayMode::Adaptive,
            columns: 1,
            column_width: 0.0,
        }
    }
}

/// 一组卡片排好的行：每列一串（瀑布流以外只有一列），以及每列行高的估计。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct GroupLines {
    pub columns: Vec<Vec<Arc<CardLine>>>,
    pub estimates: Vec<f32>,
}

/// 排行用的条件：展示方式、列表内容宽、缩略图大小，以及各布局自己要的几样。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Packing {
    pub(super) mode: DisplayMode,
    pub(super) width: f32,
    pub(super) scale: f32,
    /// 段落分段用的今天。
    pub(super) today: i64,
    /// 还有没读到的下一页，段落最后一段的数目不是全部。
    pub(super) more: bool,
    /// 列表模式的列。
    pub(super) columns: Arc<[SortField]>,
    /// 插件画的卡片可以自己声明宽高比，用户选了哪个插件也算进来。
    pub(super) uis: PluginUis,
    pub(super) chosen: Preferences,
}

impl Packing {
    /// 这一刻文件列表的排行条件。
    pub(crate) fn of(model: &ShellViewModel, ctx: &FileContext) -> Self {
        let files = &model.files;
        Self {
            mode: files.display_mode,
            width: files
                .list_width
                .unwrap_or_else(|| super::estimated_list_width(model))
                .max(1.0),
            scale: files.thumbnail_scale.get(),
            today: local_time::today(),
            more: files.has_more && !ctx.is_virtual(),
            columns: Arc::default(),
            uis: model.admin.plugin_uis.clone(),
            chosen: model.player.preferences.clone(),
        }
    }

    /// 文件夹那一组：段落和版面只管素材，文件夹按自适应排。
    fn directories(&self) -> Self {
        let mode = match self.mode {
            DisplayMode::Timeline | DisplayMode::Modular => DisplayMode::Adaptive,
            mode => mode,
        };
        Self {
            mode,
            more: false,
            ..self.clone()
        }
    }

    /// 两组各自的条件：文件夹、文件。
    pub(super) fn groups(&self) -> [Self; 2] {
        [self.directories(), self.clone()]
    }
}

/// 把一组卡片按展示方式和列表内容宽排成行。
pub(super) fn pack(faces: &[Arc<CardFace>], packing: &Packing) -> (GroupShape, GroupLines) {
    let &Packing {
        mode, width, scale, ..
    } = packing;
    let columns = &packing.columns;
    let single = |lines: Vec<Arc<CardLine>>, estimate: f32| GroupLines {
        columns: vec![lines],
        estimates: vec![estimate],
    };
    // 板子的高度各不相同，没量过的按平均高估。
    let boards = |lines: Vec<Arc<CardLine>>| {
        let total = lines.iter().filter_map(|line| line.board).sum::<f32>();
        let average = (total / lines.len().max(1) as f32).max(1.0);
        single(lines, average)
    };
    let shape = GroupShape {
        mode,
        columns: 1,
        column_width: 0.0,
    };
    match mode {
        DisplayMode::List => (
            shape,
            single(list_lines(faces, columns), LIST_CARD_HEIGHT + LIST_GAP),
        ),
        DisplayMode::Grid => (
            shape,
            single(
                wrap_lines(faces, width, |_| cards::grid_box(scale)),
                cards::grid_box(scale).height + GAP,
            ),
        ),
        DisplayMode::Adaptive => (
            shape,
            single(
                wrap_lines(faces, width, |face| {
                    cards::adaptive_box(face.aspect(), scale)
                }),
                cards::tile_height(cards::ADAPTIVE_PREVIEW * scale, 0) + GAP,
            ),
        ),
        DisplayMode::Masonry => masonry(faces, width, scale),
        DisplayMode::Timeline => (shape, boards(board_lines::timeline(faces, packing))),
        DisplayMode::Modular => (shape, boards(board_lines::modular(faces, packing))),
    }
}

/// 一格：条目键、类型、路径和外框尺寸。
pub(super) fn cell(face: &CardFace, geometry: CardBox) -> CardCell {
    CardCell {
        key: face.key.clone(),
        kind: face.kind.clone(),
        path: face.path.clone(),
        geometry,
        lines: face.body_lines(),
        tile: face.tile_stamp(),
        columns: Arc::default(),
        at: None,
    }
}

/// 列表模式：一张卡片一行。
fn list_lines(faces: &[Arc<CardFace>], columns: &Arc<[SortField]>) -> Vec<Arc<CardLine>> {
    faces
        .iter()
        .map(|face| {
            CardLine::new(vec![CardCell {
                columns: columns.clone(),
                // 列表不用插件的画面。
                tile: 0,
                ..cell(face, cards::LIST_BOX)
            }])
        })
        .collect()
}

/// 网格和自适应：按卡片自身宽度顺序装行，和 flex-wrap / `repeat(auto-fill, 148px)` 一样靠左排。
///
/// 算法：当前行已有卡片时，加上间距和下一张的宽度超过列表宽就换行；每行至少一张，
/// 窄到放不下一张时那一张单独成行。
fn wrap_lines(
    faces: &[Arc<CardFace>],
    width: f32,
    geometry: impl Fn(&CardFace) -> CardBox,
) -> Vec<Arc<CardLine>> {
    let width = width.max(1.0);
    let mut rows: Vec<Vec<CardCell>> = Vec::new();
    let mut used = 0.0;
    for face in faces {
        let card = geometry(face);
        let start_new = rows
            .last()
            .is_none_or(|cells| !cells.is_empty() && used + GAP + card.width > width + 0.01);
        if start_new {
            rows.push(Vec::new());
            used = card.width;
        } else {
            used += GAP + card.width;
        }
        if let Some(cells) = rows.last_mut() {
            cells.push(cell(face, card));
        }
    }
    rows.into_iter().map(CardLine::new).collect()
}

/// 瀑布流：和 CSS `column-width: 164px; column-gap: 14px` 一样定列数和列宽，条目按顺序装进各列。
/// 卡片下面留 14，最后一张也留。每列的估计行高是这一列的平均高。
fn masonry(faces: &[Arc<CardFace>], width: f32, scale: f32) -> (GroupShape, GroupLines) {
    let (count, column_width) = masonry_columns(width, scale);
    let heights = faces
        .iter()
        .map(|face| board_lines::masonry_box(face.ratio(), column_width).height + GAP)
        .collect::<Vec<_>>();
    let split = balanced_columns(&heights, count);
    let mut group = GroupLines::default();
    let mut start = 0;
    for end in split {
        group
            .estimates
            .push(heights[start..end].iter().sum::<f32>() / (end - start).max(1) as f32);
        group.columns.push(
            faces[start..end]
                .iter()
                .map(|face| {
                    CardLine::new(vec![cell(
                        face,
                        board_lines::masonry_box(face.ratio(), column_width),
                    )])
                })
                .collect(),
        );
        start = end;
    }
    let shape = GroupShape {
        mode: DisplayMode::Masonry,
        columns: group.columns.len(),
        column_width,
    };
    (shape, group)
}

/// 一组卡片的视图：按排法建一次，排法变了整组重建。`key` 是这组列表在内容里的名字。
pub(super) fn group_view(
    shape: Signal<GroupShape>,
    lines: Signal<GroupLines>,
    cards: Cards,
    scroll: NodeRef,
    key: &'static str,
) -> AnyView {
    dynamic(shape, move |shape: &GroupShape| {
        shaped(*shape, lines, cards, scroll, key)
    })
    .into_any()
}

fn shaped(
    shape: GroupShape,
    lines: Signal<GroupLines>,
    cards: Cards,
    scroll: NodeRef,
    key: &'static str,
) -> AnyView {
    match shape.mode {
        DisplayMode::Masonry => masonry_view(shape, lines, cards, scroll, key),
        DisplayMode::List => {
            virtual_lines(lines, shape.mode, Some(LIST_GAP_STEP), cards, scroll, key)
        }
        // 板子的高度已经含下面的间距。
        mode @ (DisplayMode::Timeline | DisplayMode::Modular) => {
            virtual_lines(lines, mode, None, cards, scroll, key)
        }
        mode => virtual_lines(lines, mode, Some(GAP_STEP), cards, scroll, key),
    }
}

/// 一列的行：组里的行变了才重算，这一列的行没变时虚拟列表不动。
fn column(lines: Signal<GroupLines>, index: usize) -> Computed<Vec<Arc<CardLine>>> {
    computed(move || lines.with(|group| group.columns.get(index).cloned().unwrap_or_default()))
}

/// 这一列的估计行高，建列表时取一次：它只用于还没量过的行。
fn estimate(lines: Signal<GroupLines>, index: usize, fallback: f32) -> f32 {
    lines.with_untracked(|group| group.estimates.get(index).copied().unwrap_or(fallback))
}

/// 把行交给 `each_virtual`：跟外层列表滚动，按内容量行高。每行下面带 `gap`，估算行高是
/// 卡片高加间距；外层用 `-gap` 的下边距抵掉最后一行多出的间距，和不虚拟化时的排法一样。
fn virtual_lines(
    lines: Signal<GroupLines>,
    mode: DisplayMode,
    gap: Option<SpacingStep>,
    cards: Cards,
    scroll: NodeRef,
    key: &'static str,
) -> AnyView {
    let height = estimate(lines, 0, 1.0);
    let list = each_virtual(
        column(lines, 0),
        |line: &Arc<CardLine>| line.key.clone(),
        height,
        move |line| match (line.board, gap) {
            (Some(height), _) => board_view(&line, height, mode, cards),
            (None, gap) => line_view(&line, mode, gap.unwrap_or(GAP_STEP), cards),
        },
    )
    .measured()
    // 板子高度各不相同又事先知道，没建出来的也要占对位置，滚动才不跳。
    .row_estimate(move |line| line.board.unwrap_or(height))
    .overscan(OVERSCAN)
    .within(scroll)
    .key(key);
    widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .with_layout(move |layout| {
                let Some(gap) = gap else {
                    return;
                };
                // 抵掉最后一行下面的间距：负的一档，主题换刻度时跟着变。
                layout.margin_bottom = Some(LengthSpec::Px(-tiers::space_px(gap)));
                layout.theme.margin_bottom = Some(nana_ui_core::ThemeExpr {
                    constant: 0.0,
                    terms: vec![(nana_ui_core::ThemeToken::Space(gap), -1.0)],
                });
            }),
    )
    .children((list,))
    .key(format!("{key}-frame"))
    .into_any()
}

/// 一行卡片，下面留 `gap`。列表模式竖排（只有一张），其余横排靠左、顶端对齐。
fn line_view(line: &CardLine, mode: DisplayMode, gap: SpacingStep, cards: Cards) -> AnyView {
    let frame = if mode.is_list() {
        Stack::column(0.0)
    } else {
        style::row(GAP_STEP).align(AlignSpec::Start)
    };
    let views = line
        .cells
        .iter()
        .map(|cell| cards::card(cell, mode, cards))
        .collect::<Vec<_>>();
    widget(
        frame
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .with_layout(move |layout| {
                tiers::padding(layout, &[Edge::Bottom], gap);
            }),
    )
    .children(views)
    .into_any()
}

/// 一块定高的板子：卡片按坐标摆，段标题在左边或上面。
fn board_view(line: &CardLine, height: f32, mode: DisplayMode, cards: Cards) -> AnyView {
    let heading = line.heading.as_ref().map(|heading| {
        let texts = (
            widget(
                style::text(
                    heading.title.clone(),
                    16.0,
                    TextWeight::Bold,
                    SemanticColorRole::Text,
                    22.0,
                )
                .nowrap(true),
            ),
            widget(style::small_muted(heading.detail.clone()).nowrap(true)),
        );
        let frame = if heading.aside {
            Stack::column(0.0)
        } else {
            style::row(SpacingStep::Md).align(AlignSpec::Center)
        };
        widget(frame.with_layout(|layout| {
            layout.position = PositionSpec::Absolute;
            layout.offset_left = Some(LengthSpec::Px(0.0));
            layout.offset_top = Some(LengthSpec::Px(0.0));
        }))
        .children(texts)
        .into_any()
    });
    let views = heading
        .into_iter()
        .chain(line.cells.iter().map(|cell| cards::card(cell, mode, cards)))
        .collect::<Vec<_>>();
    widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .height(LengthSpec::Px(height))
            .min_width(LengthSpec::Px(0.0))
            .with_layout(|layout| layout.position = PositionSpec::Relative),
    )
    .children(views)
    .into_any()
}

/// 瀑布流：每列各自虚拟化，列宽固定。
fn masonry_view(
    shape: GroupShape,
    lines: Signal<GroupLines>,
    cards: Cards,
    scroll: NodeRef,
    key: &'static str,
) -> AnyView {
    let columns = (0..shape.columns)
        .map(|index| {
            let height = estimate(lines, index, 1.0);
            let list = each_virtual(
                column(lines, index),
                |line: &Arc<CardLine>| line.key.clone(),
                height,
                move |line| masonry_cell(&line, cards),
            )
            .measured()
            .row_estimate(move |line| match line.cells.first() {
                Some(cell) if cell.geometry.height > 0.0 => cell.geometry.height + GAP,
                _ => height,
            })
            .overscan(OVERSCAN)
            .within(scroll)
            .key(format!("{key}-col-{index}"));
            widget(
                Stack::column(0.0)
                    .width(LengthSpec::Px(shape.column_width))
                    .grow(0.0)
                    .shrink(0.0),
            )
            .children((list,))
            .key(format!("{key}-column-{index}"))
            .into_any()
        })
        .collect::<Vec<_>>();
    widget(
        style::row(GAP_STEP)
            .align(AlignSpec::Start)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children(columns)
    .into_any()
}

/// 瀑布流的一格：卡片撑满列宽，下面留 `Xxl`。
fn masonry_cell(line: &CardLine, cards: Cards) -> AnyView {
    let views = line
        .cells
        .iter()
        .map(|cell| cards::card(cell, DisplayMode::Masonry, cards))
        .collect::<Vec<_>>();
    widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .with_layout(|layout| tiers::margin(layout, &[Edge::Bottom], GAP_STEP)),
    )
    .children(views)
    .into_any()
}

/// CSS 多列的列数和列宽：能放下几列 164 宽（按缩略图大小放缩，含 14 间距）就放几列，至少一列，
/// 再把宽度均分。
pub(super) fn masonry_columns(width: f32, scale: f32) -> (usize, f32) {
    let width = width.max(1.0);
    let count = (((width + GAP) / (MASONRY_COLUMN * scale + GAP)).floor() as usize).max(1);
    let column = ((width - GAP * (count - 1) as f32) / count as f32).max(1.0);
    (count, column)
}

/// 按顺序把条目切成至多 `count` 列，让最高的一列尽量矮（CSS 多列的列平衡）。返回每列的结束下标。
///
/// 算法：列高上限越大越容易装下，「能否在 `count` 列内顺序装完」对上限单调。最矮的上限
/// 落在「最高的单条」和「总高」之间，二分到 0.01px 以内，再按这个上限顺序装填。
/// 每次装填 O(n)，二分至多 48 次；总高很大时 f32 的间隔会大于 0.01，所以次数要封顶。
pub(super) fn balanced_columns(heights: &[f32], count: usize) -> Vec<usize> {
    if heights.is_empty() {
        return Vec::new();
    }
    let count = count.max(1);
    let tallest = heights.iter().copied().fold(0.0_f32, f32::max);
    let total = heights.iter().sum::<f32>().max(tallest);
    if let Some(split) = pack_columns(heights, count, tallest) {
        return split;
    }
    let (mut low, mut high) = (tallest, total);
    for _ in 0..48 {
        if high - low <= 0.01 {
            break;
        }
        let middle = low + (high - low) / 2.0;
        if pack_columns(heights, count, middle).is_some() {
            high = middle;
        } else {
            low = middle;
        }
    }
    pack_columns(heights, count, high).unwrap_or_else(|| {
        eprintln!(
            "Nana 瀑布流分列没有找到可行高度，退回单列：{} 条",
            heights.len()
        );
        vec![heights.len()]
    })
}

/// 一条卡片在列表内容里的位置。坐标相对这组内容的左上角，不含列表内边距；
/// 调用方用一张已经挂上的卡片把它们平移到和布局盒同一个坐标系。
#[derive(Clone, Debug)]
pub(crate) struct RowSlot {
    pub path: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// 按虚拟列表的排法给出全部卡片的位置，包括还没建出来的行。
///
/// `split_directories` 为真时文件夹和文件分成两组，中间留分隔线，和文件列表的三段一样。
/// 高度用卡片自己的尺寸，不用「视口上下 240px」里已经挂上的节点。
pub(crate) fn row_slots(
    rows: &[Folded<'_>],
    packing: &Packing,
    split_directories: bool,
) -> Vec<RowSlot> {
    let faces = rows
        .iter()
        .map(|card| {
            Arc::new(
                cards::CardFace::of(card.lead)
                    .with_group(card)
                    .with_tile_shape(card.lead, &packing.uis, &packing.chosen)
                    .with_collected(collected_day(card.lead, packing.mode)),
            )
        })
        .collect::<Vec<_>>();
    let (directories, files): (Vec<_>, Vec<_>) = if split_directories {
        faces
            .into_iter()
            .partition(|face| &*face.kind == "directory")
    } else {
        (Vec::new(), faces)
    };
    let width = packing.width;
    let [folders, assets] = packing.groups();
    let (directory_shape, directory_lines) = pack(&directories, &folders);
    let (file_shape, file_lines) = pack(&files, &assets);
    let mut slots = Vec::new();
    let mut y = 0.0;
    if !directories.is_empty() {
        y = place_group(&directory_shape, &directory_lines, 0.0, width, &mut slots);
        if !files.is_empty() {
            // 段间距、分隔线上下各 `Xxs` 再加一根发丝线，再一段间距。
            y += GAP + tiers::space_px(SpacingStep::Xxs) * 2.0 + tiers::hairline_px() + GAP;
        }
    }
    if !files.is_empty() {
        place_group(&file_shape, &file_lines, y, width, &mut slots);
    }
    slots
}

/// 段落要的收集日期：元数据里的入库时间，没有时用修改时间。别的展示方式不算。
pub(in crate::shell) fn collected_day(
    row: &super::super::files::FileRow,
    mode: DisplayMode,
) -> Option<i64> {
    if mode != DisplayMode::Timeline {
        return None;
    }
    row.metadata
        .get("addedToLibraryAt")
        .and_then(serde_json::Value::as_str)
        .and_then(local_time::local_day)
        .or_else(|| local_time::local_day(&row.modified_at))
}

/// 把一组行摆进内容坐标，返回这一组的底边（最后一行多出来的间距已经扣掉）。
fn place_group(
    shape: &GroupShape,
    lines: &GroupLines,
    origin_y: f32,
    list_width: f32,
    slots: &mut Vec<RowSlot>,
) -> f32 {
    if shape.mode == DisplayMode::Masonry {
        return place_masonry(shape, lines, origin_y, slots);
    }
    let gap = if shape.mode.is_list() { LIST_GAP } else { GAP };
    let rows = lines.columns.first().map(Vec::as_slice).unwrap_or(&[]);
    if rows.is_empty() {
        return origin_y;
    }
    let mut y = origin_y;
    for line in rows {
        if let Some(height) = line.board {
            slots.extend(line.cells.iter().map(|cell| {
                let (x, top) = cell.at.unwrap_or_default();
                RowSlot {
                    path: cell.path.to_string(),
                    x,
                    y: y + top,
                    width: cell.geometry.width,
                    height: cell.geometry.height,
                }
            }));
            y += height;
            continue;
        }
        let mut x = 0.0;
        let mut row_height = 0.0_f32;
        for (index, cell) in line.cells.iter().enumerate() {
            if index > 0 {
                x += gap;
            }
            let height = slot_height(cell, shape.mode);
            let width = if cell.geometry.width > 0.0 {
                cell.geometry.width
            } else {
                list_width
            };
            slots.push(RowSlot {
                path: cell.path.to_string(),
                x,
                y,
                width,
                height,
            });
            x += width;
            row_height = row_height.max(height);
        }
        y += row_height + gap;
    }
    if rows.iter().all(|line| line.board.is_some()) {
        y
    } else {
        y - gap
    }
}

/// 瀑布流：各列从同一高度往下排，列宽按排法均分。
fn place_masonry(
    shape: &GroupShape,
    lines: &GroupLines,
    origin_y: f32,
    slots: &mut Vec<RowSlot>,
) -> f32 {
    let mut bottom = origin_y;
    for (index, column) in lines.columns.iter().enumerate() {
        let x = index as f32 * (shape.column_width + GAP);
        let mut y = origin_y;
        for line in column {
            let Some(cell) = line.cells.first() else {
                continue;
            };
            let height = slot_height(cell, DisplayMode::Masonry);
            let width = if cell.geometry.width > 0.0 {
                cell.geometry.width
            } else {
                shape.column_width.max(1.0)
            };
            slots.push(RowSlot {
                path: cell.path.to_string(),
                x,
                y,
                width,
                height,
            });
            y += height + GAP;
        }
        bottom = bottom.max(y - GAP);
    }
    bottom
}

/// 卡片高度。列表的外框高度是 0（随内容），按虚拟行用的 74 算；瀑布流的外框高度也是 0，按缩略图和标题区算。
fn slot_height(cell: &cards::CardCell, mode: DisplayMode) -> f32 {
    if mode.is_list() {
        return LIST_CARD_HEIGHT;
    }
    if cell.geometry.height > 0.0 {
        return cell.geometry.height;
    }
    cards::tile_height(cell.geometry.preview_height, cell.lines)
}

/// 在 `limit` 高度内顺序装填，装得下就返回各列结束下标。
fn pack_columns(heights: &[f32], count: usize, limit: f32) -> Option<Vec<usize>> {
    let mut split = Vec::new();
    let mut used = 0.0;
    for (index, height) in heights.iter().enumerate() {
        if used > 0.0 && used + height > limit + 0.01 {
            split.push(index);
            used = 0.0;
            if split.len() >= count {
                return None;
            }
        }
        used += height;
    }
    split.push(heights.len());
    Some(split)
}

#[cfg(test)]
mod tests;
