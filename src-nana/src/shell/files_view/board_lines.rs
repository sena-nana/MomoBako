//! 段落和版面两种布局排成虚拟行。
//!
//! 一行是一块定高的板子，卡片在里面按坐标摆放。段落一行图或一片拼图是一块，段标题挂在这一段的
//! 第一块上；版面一片填满的格子是一块。排法的算法在 `arrange.rs`，分段在 `segments.rs`。

use std::sync::Arc;

use super::arrange::{self, Spans};
use super::cards::{CardBox, CardFace, CardLook, RING};
use super::segments::segments;
use super::virtual_rows::{CardLine, Heading, Packing, cell};

/// 段标题的列宽，和它与图片之间的空隙。
const ASIDE_WIDTH: f32 = 112.0;
const ASIDE_GAP: f32 = 20.0;
/// 窄到这个宽度以下时标题排到图片上面，占这么高。
const ASIDE_MIN_WIDTH: f32 = 600.0;
const HEADING_HEIGHT: f32 = 44.0;
/// 标题挂在左边时，第一块至少和标题一样高。
const ASIDE_MIN_HEIGHT: f32 = 48.0;
/// 段与段之间。
const SEGMENT_GAP: f32 = 34.0;
/// 最近一段开头的拼图：列宽、行高、行数和间距。
const MOSAIC_COLUMN: f32 = 150.0;
const MOSAIC_ROW: f32 = 186.0;
const MOSAIC_ROWS: usize = 2;
const MOSAIC_GAP: f32 = 12.0;
/// 近一段和更早各段的行高、间距。
const NEAR_ROW: (f32, f32) = (112.0, 8.0);
const FAR_ROW: (f32, f32) = (58.0, 5.0);

/// 版面的列宽、行高和间距。
const MODULE_COLUMN: f32 = 135.0;
const MODULE_ROW: f32 = 78.0;
const MODULE_GAP: f32 = 12.0;
const MODULE_ROWS: usize = 6;

/// 段落：最近一段先拼一片大图，其余按行排；越早的段行越矮。
pub(super) fn timeline(faces: &[Arc<CardFace>], packing: &Packing) -> Vec<Arc<CardLine>> {
    let aside = packing.width >= ASIDE_MIN_WIDTH;
    let left = if aside { ASIDE_WIDTH + ASIDE_GAP } else { 0.0 };
    let width = (packing.width - left).max(1.0);
    let segments = segments(faces, packing.today);
    let last = segments.len().saturating_sub(1);
    let mut lines = Vec::new();
    for (index, segment) in segments.iter().enumerate() {
        let mut rows: Vec<(f32, Vec<Slot>, f32)> = Vec::new();
        let mut rest = segment.faces.as_slice();
        if index == 0 {
            let (height, slots, used) = mosaic(rest, width, packing.scale);
            rest = &rest[used..];
            rows.push((height, slots, NEAR_ROW.1));
        }
        let (target, gap) = if index < 2 { NEAR_ROW } else { FAR_ROW };
        rows.extend(justified(rest, width, target * packing.scale, gap));
        let count = rows.len();
        let more = index == last && packing.more;
        let detail = format!(
            "{} 项{}",
            segment.faces.len(),
            if more { "以上" } else { "" }
        );
        for (row, (height, slots, gap)) in rows.into_iter().enumerate() {
            let heading = (row == 0).then(|| Heading {
                title: segment.title.clone(),
                detail: detail.clone(),
                aside,
            });
            let top = if heading.is_some() && !aside {
                HEADING_HEIGHT
            } else {
                0.0
            };
            let height = match &heading {
                Some(_) if aside => height.max(ASIDE_MIN_HEIGHT),
                _ => height + top,
            };
            let below = match (row + 1 == count, index == last) {
                (true, true) => 0.0,
                (true, false) => SEGMENT_GAP,
                _ => gap,
            };
            let cells = slots.iter().map(|slot| slot.cell(left, top)).collect();
            lines.push(CardLine::board(cells, height + below, heading));
        }
    }
    lines
}

/// 版面：每张卡片按自己的比例和内容占不同形状的格子。
pub(super) fn modular(faces: &[Arc<CardFace>], packing: &Packing) -> Vec<Arc<CardLine>> {
    let unit = MODULE_COLUMN * packing.scale;
    let columns = (((packing.width + MODULE_GAP) / (unit + MODULE_GAP)).floor() as usize).max(2);
    let spans = faces
        .iter()
        .map(|face| module_spans(face))
        .collect::<Vec<_>>();
    let blocks = arrange::pack_blocks(&spans, columns, MODULE_ROWS);
    let metrics = Metrics {
        column: (packing.width - MODULE_GAP * (columns - 1) as f32) / columns as f32,
        row: MODULE_ROW * packing.scale,
        gap: MODULE_GAP,
    };
    let last = blocks.len().saturating_sub(1);
    blocks
        .iter()
        .enumerate()
        .map(|(index, block)| {
            let cells = block
                .items
                .iter()
                .map(|item| {
                    let face = &faces[item.index];
                    metrics.slot(face, item, module_look(face)).cell(0.0, 0.0)
                })
                .collect();
            let below = if index == last { 0.0 } else { MODULE_GAP };
            CardLine::board(cells, metrics.height(block.rows) + below, None)
        })
        .collect()
}

/// 摆好的一张卡片，坐标相对图片区。
struct Slot<'a> {
    face: &'a CardFace,
    x: f32,
    y: f32,
    geometry: CardBox,
}

impl Slot<'_> {
    fn cell(&self, left: f32, top: f32) -> super::cards::CardCell {
        let mut cell = cell(self.face, self.geometry);
        cell.at = Some((self.x + left, self.y + top));
        cell
    }
}

/// 格子的尺寸。
struct Metrics {
    column: f32,
    row: f32,
    gap: f32,
}

impl Metrics {
    fn height(&self, rows: usize) -> f32 {
        rows as f32 * (self.row + self.gap) - self.gap
    }

    fn slot<'a>(&self, face: &'a CardFace, item: &arrange::Placed, look: CardLook) -> Slot<'a> {
        let width = item.columns as f32 * (self.column + self.gap) - self.gap;
        Slot {
            face,
            x: item.column as f32 * (self.column + self.gap),
            y: item.row as f32 * (self.row + self.gap),
            geometry: CardBox::board(width, self.height(item.rows), look),
        }
    }
}

/// 最近一段开头的拼图：只取放得进一块的那几张。返回高度、位置和用掉的张数。
fn mosaic(faces: &[Arc<CardFace>], width: f32, scale: f32) -> (f32, Vec<Slot<'_>>, usize) {
    let unit = MOSAIC_COLUMN * scale;
    let columns = (((width + MOSAIC_GAP) / (unit + MOSAIC_GAP)).floor() as usize).max(2);
    // 一块最多这么多张，多出来的不用参与排。
    let candidates = &faces[..faces.len().min(columns * MOSAIC_ROWS + 1)];
    let spans = candidates
        .iter()
        .enumerate()
        .map(|(index, face)| mosaic_spans(index, face))
        .collect::<Vec<_>>();
    let metrics = Metrics {
        column: (width - MOSAIC_GAP * (columns - 1) as f32) / columns as f32,
        row: MOSAIC_ROW * scale,
        gap: MOSAIC_GAP,
    };
    let Some(block) = arrange::pack_blocks(&spans, columns, MOSAIC_ROWS)
        .into_iter()
        .next()
    else {
        return (0.0, Vec::new(), 0);
    };
    let slots = block
        .items
        .iter()
        .map(|item| metrics.slot(&faces[item.index], item, CardLook::Captioned))
        .collect::<Vec<_>>();
    (metrics.height(block.rows), slots, block.items.len())
}

/// 两端对齐的几行，各张只画图。
fn justified(
    faces: &[Arc<CardFace>],
    width: f32,
    target: f32,
    gap: f32,
) -> Vec<(f32, Vec<Slot<'_>>, f32)> {
    let aspects = faces.iter().map(|face| face.ratio()).collect::<Vec<_>>();
    arrange::justified_rows(&aspects, width, target, gap)
        .into_iter()
        .map(|row| {
            let mut x = 0.0;
            let slots = row
                .items
                .iter()
                .map(|item| {
                    let slot = Slot {
                        face: &faces[item.index],
                        x,
                        y: 0.0,
                        geometry: CardBox::board(
                            item.width,
                            row.height,
                            picture_look(&faces[item.index]),
                        ),
                    };
                    x += item.width + gap;
                    slot
                })
                .collect();
            (row.height, slots, gap)
        })
        .collect()
}

/// 宽图、竖图的分界。
const WIDE: f32 = 1.3;
const TALL: f32 = 0.8;

/// 拼图里的形状：第一张最大，其余按比例横着或竖着占两格。
fn mosaic_spans(index: usize, face: &CardFace) -> Spans {
    match face.ratio() {
        _ if index == 0 => &[(2, 2), (1, 2), (1, 1)],
        ratio if ratio >= WIDE => &[(2, 1), (1, 1)],
        ratio if ratio <= TALL => &[(1, 2), (1, 1)],
        _ => &[(1, 1)],
    }
}

/// 版面里怎么画：成组的带标题和成员，没有画面的是一条，其余见 [`picture_look`]。
fn module_look(face: &CardFace) -> CardLook {
    if face.group.is_some() {
        CardLook::Panel
    } else if face.pictureless() {
        CardLook::Bar
    } else {
        picture_look(face)
    }
}

/// 有画面的单个素材：宿主自己画时名字可以写在图上；插件画的不往上写，下面留一行名字。
fn picture_look(face: &CardFace) -> CardLook {
    if face.tile.is_some() {
        CardLook::Captioned
    } else {
        CardLook::Bare
    }
}

/// 版面里的形状。同样比例的图每三张有一张放大，让疏密有变化；按条目键挑，插入删除时别的卡片不变形。
fn module_spans(face: &CardFace) -> Spans {
    let feature = face.key.bytes().fold(0_u32, |sum, byte| {
        sum.wrapping_mul(31).wrapping_add(byte.into())
    }) % 3
        == 0;
    match (module_look(face), face.ratio()) {
        (CardLook::Panel, _) => &[(3, 2), (2, 2)],
        (CardLook::Bar, _) => &[(3, 1), (2, 1)],
        (_, ratio) if ratio >= WIDE && feature => &[(3, 3), (2, 2), (1, 1)],
        (_, ratio) if ratio >= WIDE => &[(2, 2), (1, 1)],
        (_, ratio) if ratio <= TALL && feature => &[(2, 4), (1, 2), (1, 1)],
        (_, ratio) if ratio <= TALL => &[(1, 2), (1, 1)],
        _ if feature => &[(2, 3), (1, 2), (1, 1)],
        _ => &[(1, 2), (1, 1)],
    }
}

/// 列宽 `width` 的瀑布流里，这张卡片的外框。
pub(super) fn masonry_card(face: &CardFace, width: f32) -> CardBox {
    super::cards::masonry_height(face).map_or_else(
        || masonry_box(face.ratio(), width),
        |height| CardBox::board(width, height, CardLook::Bare),
    )
}

/// 列宽 `width` 的瀑布流卡片：图撑满列宽，下面一行标题。
fn masonry_box(ratio: f32, width: f32) -> CardBox {
    let picture = (width - RING * 2.0).max(1.0) / ratio;
    CardBox::board(
        width,
        picture + RING * 2.0 + super::cards::CAPTION_HEIGHT,
        CardLook::Captioned,
    )
}
