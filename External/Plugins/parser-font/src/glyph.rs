//! 一个字形怎么画：彩色的一层层画，图片的贴上去，别的填轮廓。

use tiny_skia::{
    Color, FillRule, FilterQuality, IntSize, Paint, Path, PathBuilder, Pixmap, PixmapMut,
    PixmapPaint, Rect, Transform,
};
use ttf_parser::{Face, GlyphId, OutlineBuilder, RasterGlyphImage, RasterImageFormat, Tag};

use crate::{
    charset::{self, u16_at, u32_at},
    color,
};

/// 一个轮廓最多这么多段。正常的字最多几千段。
const MAX_SEGMENTS: u32 = 200_000;
/// 一个字最多由这么多个部件拼成，部件里还能有部件。
const MAX_PARTS: u32 = 2_000;
const MAX_PART_DEPTH: u32 = 16;
/// 字体里带的图片，一边最多这么多像素。
const MAX_PICTURE_EDGE: u32 = 1024;
/// 挑图片时想要的字号，像素。
const PICTURE_SIZE: u16 = 256;

/// 字形的三种来源。
pub enum Look<'a> {
    /// `COLR` 表里一层层上色的。
    Layers(GlyphId),
    /// `CBDT` 或 `sbix` 表里的图片。
    Picture(Box<Picture<'a>>),
    /// 普通轮廓，坐标是字体单位，向上为正。
    Outline(Path),
}

pub struct Picture<'a> {
    image: RasterGlyphImage<'a>,
    pixels: Pixmap,
}

/// 有没有彩色的字。
pub fn is_colored(face: &Face) -> bool {
    let tables = face.tables();
    tables.colr.is_some() || tables.cbdt.is_some() || tables.sbix.is_some()
}

/// 这个字是不是收了、画出来有东西。
pub fn draws(face: &Face, c: char) -> bool {
    charset::glyph(face, c).is_some_and(|glyph| look(face, glyph).is_some())
}

/// 怎么画这个字形；空白的和画不了的为空。
pub fn look<'a>(face: &'a Face<'a>, glyph: GlyphId) -> Option<Look<'a>> {
    if face.is_color_glyph(glyph) {
        return Some(Look::Layers(glyph));
    }
    let picture = face
        .glyph_raster_image(glyph, PICTURE_SIZE)
        .and_then(|image| {
            let pixels = decode(&image)?;
            Some(Look::Picture(Box::new(Picture { image, pixels })))
        });
    picture.or_else(|| outline(face, glyph).map(Look::Outline))
}

/// 字形占的地方，字体单位，向上为正。
pub fn bounds(face: &Face, look: &Look) -> Option<Rect> {
    match look {
        Look::Outline(path) => Some(path.bounds()),
        Look::Picture(picture) => {
            let scale = f32::from(face.units_per_em()) / f32::from(picture.image.pixels_per_em);
            let (x, y) = (f32::from(picture.image.x), f32::from(picture.image.y));
            Rect::from_xywh(
                x * scale,
                y * scale,
                picture.pixels.width() as f32 * scale,
                picture.pixels.height() as f32 * scale,
            )
        }
        // 每层各有各的大小，按这个字占的宽和字体的上下高算。
        Look::Layers(glyph) => {
            let width = f32::from(face.glyph_hor_advance(*glyph).filter(|w| *w > 0)?);
            let (top, bottom) = (f32::from(face.ascender()), f32::from(face.descender()));
            Rect::from_ltrb(0.0, bottom.min(top), width, top.max(bottom))
        }
    }
}

/// 把字形画上去。`place` 把字体单位换到画布的像素。
pub fn paint(face: &Face, look: &Look, canvas: &mut PixmapMut, place: Transform, ink: Color) {
    match look {
        Look::Layers(glyph) => color::paint(face, *glyph, canvas, place, ink),
        Look::Outline(path) => {
            let mut paint = Paint::default();
            paint.set_color(ink);
            canvas.fill_path(path, &paint, FillRule::Winding, place, None);
        }
        Look::Picture(picture) => {
            let Some(area) = bounds(face, look) else {
                return;
            };
            // 图片从左上角往下数，字体单位向上为正，先翻过来。
            let place = place.pre_concat(Transform::from_row(
                area.width() / picture.pixels.width() as f32,
                0.0,
                0.0,
                -area.height() / picture.pixels.height() as f32,
                area.left(),
                area.bottom(),
            ));
            let paint = PixmapPaint {
                quality: FilterQuality::Bilinear,
                ..Default::default()
            };
            canvas.draw_pixmap(0, 0, picture.pixels.as_ref(), &paint, place, None);
        }
    }
}

/// 字形的轮廓；没有东西可画或复杂得离谱的为空。
pub fn outline(face: &Face, glyph: GlyphId) -> Option<Path> {
    if !parts_within_limit(face, glyph) {
        eprintln!("glyph {} is made of too many parts, skipped", glyph.0);
        return None;
    }
    let mut pen = Pen::default();
    face.outline_glyph(glyph, &mut pen)?;
    let path = pen.path.finish()?;
    let bounds = path.bounds();
    (bounds.width() > 0.0 && bounds.height() > 0.0).then_some(path)
}

#[derive(Default)]
struct Pen {
    path: PathBuilder,
    segments: u32,
}

impl Pen {
    /// 轮廓回调停不下来，只能中断：外面的 `handle_call` 接着，按坏文件报错。
    fn count(&mut self) {
        self.segments += 1;
        if self.segments > MAX_SEGMENTS {
            eprintln!("glyph outline is absurdly long, giving up on the file");
            std::panic::resume_unwind(Box::new(()));
        }
    }
}

impl OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.count();
        self.path.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.count();
        self.path.line_to(x, y);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.count();
        self.path.quad_to(x1, y1, x, y);
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.count();
        self.path.cubic_to(x1, y1, x2, y2, x, y);
    }

    fn close(&mut self) {
        self.path.close();
    }
}

/// 拼合字形里的部件总数在不在上限内。
///
/// ttf-parser 只限层数：每层引用下一层两次，三十二层就是几十亿次，而且最里面可以是空的，画笔数不到。
fn parts_within_limit(face: &Face, glyph: GlyphId) -> bool {
    let table = |tag| face.raw_face().table(Tag::from_bytes(tag));
    let (Some(glyf), Some(loca), Some(head)) = (table(b"glyf"), table(b"loca"), table(b"head"))
    else {
        return true;
    };
    let long = u16_at(head, 50) == Some(1);
    let mut left = MAX_PARTS;
    count_parts(
        &|glyph| glyph_data(glyf, loca, long, glyph),
        glyph.0,
        0,
        &mut left,
    )
}

fn glyph_data<'a>(glyf: &'a [u8], loca: &[u8], long: bool, glyph: u16) -> Option<&'a [u8]> {
    let at = |index: usize| match long {
        true => u32_at(loca, index * 4).map(|offset| offset as usize),
        false => u16_at(loca, index * 2).map(|offset| usize::from(offset) * 2),
    };
    glyf.get(at(usize::from(glyph))?..at(usize::from(glyph) + 1)?)
}

fn count_parts<'a>(
    data: &impl Fn(u16) -> Option<&'a [u8]>,
    glyph: u16,
    depth: u32,
    left: &mut u32,
) -> bool {
    const WORDS: u16 = 0x0001;
    const SCALE: u16 = 0x0008;
    const MORE: u16 = 0x0020;
    const TWO_SCALES: u16 = 0x0040;
    const TWO_BY_TWO: u16 = 0x0080;
    // 轮廓数是负的才是拼合的。
    let composite = |bytes: &&[u8]| u16_at(bytes, 0).is_some_and(|contours| contours > 0x7FFF);
    let Some(bytes) = data(glyph).filter(composite) else {
        return true;
    };
    let mut at = 10;
    while let (Some(flags), Some(part)) = (u16_at(bytes, at), u16_at(bytes, at + 2)) {
        if *left == 0 || depth >= MAX_PART_DEPTH {
            return false;
        }
        *left -= 1;
        if !count_parts(data, part, depth + 1, left) {
            return false;
        }
        at += 4 + if flags & WORDS != 0 { 4 } else { 2 };
        at += match flags {
            _ if flags & TWO_BY_TWO != 0 => 8,
            _ if flags & TWO_SCALES != 0 => 4,
            _ if flags & SCALE != 0 => 2,
            _ => 0,
        };
        if flags & MORE == 0 {
            break;
        }
    }
    true
}

/// 解出字体里带的图片。黑白点阵是给老屏幕用的，不当图片，去填轮廓。
fn decode(image: &RasterGlyphImage) -> Option<Pixmap> {
    let within = |edge: u32| (1..=MAX_PICTURE_EDGE).contains(&edge);
    match image.format {
        RasterImageFormat::PNG => {
            // PNG 的宽高在文件头里，太大的不解。
            let (width, height) = (u32_at(image.data, 16)?, u32_at(image.data, 20)?);
            if !within(width) || !within(height) || image.pixels_per_em == 0 {
                return None;
            }
            Pixmap::decode_png(image.data).ok()
        }
        RasterImageFormat::BitmapPremulBgra32 if image.pixels_per_em > 0 => {
            let (width, height) = (u32::from(image.width), u32::from(image.height));
            if !within(width) || !within(height) {
                return None;
            }
            let mut pixels = image.data.to_vec();
            for pixel in pixels.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            Pixmap::from_vec(pixels, IntSize::from_wh(width, height)?)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每个部件都引用自己两次：层数和总数都有上限，不会翻倍翻到没完。
    #[test]
    fn nested_parts_are_counted() {
        // 轮廓数 -1、八字节外框，两个部件，各带两字节偏移，前一个后面还有。
        let mut twice = vec![0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0];
        twice.extend([0, 0x20, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0]);
        let mut left = MAX_PARTS;
        assert!(!count_parts(&|_| Some(&twice[..]), 1, 0, &mut left));

        // 每层引用下一层两次，最里面是空的。
        let table = |glyph: u16| {
            let mut bytes = twice.clone();
            bytes[13] = glyph as u8 + 1;
            bytes[19] = glyph as u8 + 1;
            bytes
        };
        let tables = (0..15).map(table).collect::<Vec<_>>();
        let data = |glyph: u16| tables.get(usize::from(glyph)).map(Vec::as_slice);
        let mut left = MAX_PARTS;
        assert!(!count_parts(&data, 0, 0, &mut left));
        assert_eq!(left, 0);
        let mut left = MAX_PARTS;
        assert!(count_parts(&data, 10, 0, &mut left));
    }
}
