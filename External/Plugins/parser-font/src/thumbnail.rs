//! 缩略图：近白的底，两个大字，下面一行小字，都用这款字体自己的字。

use serde_json::{json, Value};
use std::path::Path;
use tiny_skia::{Color, Pixmap, Rect, Transform};
use ttf_parser::{Face, Tag};

use crate::{
    charset::{self, Charset},
    glyph::{self, Look},
    sample,
    source::FontFile,
};

const PAPER: [u8; 3] = [0xF4, 0xF4, 0xF1];
const INK: [u8; 3] = [0x1A, 0x1A, 0x1F];
/// 边长的上限。宿主要得再大也只画这么大，缩略图和预览都够用。
const MAX_EDGE: u32 = 1024;
const SMALL_TEXT: &str = "Aa 0123";
/// 小字写不出那一行时，改写样张里的几个字。
const SMALL_CHARS: usize = 6;

/// 大字和小字放在哪，都是占边长的几分之几。右下角留给宿主写款数。
const LEFT: f32 = 0.085;
const BIG_SIZE: f32 = 0.42;
const BIG_WIDTH: f32 = 0.80;
const BIG_HEIGHT: f32 = 0.46;
const BIG_MIDDLE: f32 = 0.32;
const SMALL_SIZE: f32 = 0.115;
const SMALL_WIDTH: f32 = 0.60;
const SMALL_HEIGHT: f32 = 0.16;
const SMALL_MIDDLE: f32 = 0.82;

/// 画第一款，写成 PNG，交回宽高。
pub fn draw(file: &FontFile, edge: u32, output: &Path) -> Result<Value, String> {
    let mut face = file.face(0)?;
    // 可变字体的默认样子常是最细的，画常规的那个字重。
    let regular = face.variation_axes().into_iter().any(|axis| {
        axis.tag == Tag::from_bytes(b"wght") && (axis.min_value..=axis.max_value).contains(&400.0)
    });
    if regular {
        face.set_variation(Tag::from_bytes(b"wght"), 400.0);
    }
    let sample = sample::pick(&face, &Charset::read(&face));
    if sample.big.is_empty() {
        return Err("这款字体里没有能画出来的字".into());
    }

    let edge = edge.clamp(16, MAX_EDGE);
    let mut canvas = Pixmap::new(edge, edge).ok_or("画布开不出来")?;
    canvas.fill(Color::from_rgba8(PAPER[0], PAPER[1], PAPER[2], 255));
    let mut line = |line: Line, size, width, height, middle| {
        line.draw(&face, &mut canvas, size, width, height, middle);
    };
    line(
        Line::set(&face, &sample.big),
        BIG_SIZE,
        BIG_WIDTH,
        BIG_HEIGHT,
        BIG_MIDDLE,
    );
    line(
        Line::set(&face, &small_text(&face, &sample)),
        SMALL_SIZE,
        SMALL_WIDTH,
        SMALL_HEIGHT,
        SMALL_MIDDLE,
    );
    let png = canvas
        .encode_png()
        .map_err(|error| format!("缩略图存不成图片（{error}）"))?;
    std::fs::write(output, png).map_err(|error| format!("缩略图写不出来（{error}）"))?;
    Ok(json!({ "width": edge, "height": edge }))
}

/// 「Aa 0123」里画得出来的部分；没有拉丁字母的字体（图标、表情）接着写样张。
fn small_text(face: &Face, sample: &sample::Sample) -> Vec<char> {
    let draws = |c: &char| *c == ' ' || glyph::draws(face, *c);
    let plain = SMALL_TEXT.chars().filter(draws).collect::<Vec<_>>();
    let rest = sample.text.chars().filter(|c| !sample.big.contains(c));
    let rest = rest.filter(draws).take(SMALL_CHARS).collect::<Vec<_>>();
    if plain.contains(&'A') || rest.is_empty() {
        return plain;
    }
    rest
}

/// 排好的一行：每个字的画法和横着的位置，坐标是字体单位。
struct Line<'a> {
    glyphs: Vec<(Look<'a>, f32)>,
    /// 有墨的地方，向上为正。
    ink: Option<Rect>,
}

impl<'a> Line<'a> {
    /// 按字宽一个挨一个往右排。不连写，也不调字距：只有几个字，看的是字形。
    fn set(face: &'a Face<'a>, text: &[char]) -> Self {
        let em = f32::from(face.units_per_em());
        let mut glyphs = Vec::new();
        let mut ink = None::<Rect>;
        let mut x = 0.0;
        for c in text {
            let Some(glyph) = charset::glyph(face, *c) else {
                x += em / 4.0;
                continue;
            };
            if let Some(look) = glyph::look(face, glyph) {
                let area = glyph::bounds(face, &look)
                    .and_then(|area| area.transform(Transform::from_translate(x, 0.0)));
                ink = match (ink, area) {
                    (Some(ink), Some(area)) => ink.join(&area),
                    (ink, area) => ink.or(area),
                };
                glyphs.push((look, x));
            }
            x += face.glyph_hor_advance(glyph).map_or(em, f32::from);
        }
        Self { glyphs, ink }
    }

    /// 左边对齐，按有墨的地方上下居中；太宽太高时缩小到放得下。
    fn draw(
        self,
        face: &Face,
        canvas: &mut Pixmap,
        size: f32,
        width: f32,
        height: f32,
        middle: f32,
    ) {
        let Some(ink) = self.ink else {
            return;
        };
        let edge = canvas.width() as f32;
        let em = f32::from(face.units_per_em());
        let scale = (edge * size / em)
            .min(edge * width / ink.width())
            .min(edge * height / ink.height());
        let left = edge * LEFT - ink.left() * scale;
        let baseline = edge * middle + (ink.top() + ink.bottom()) / 2.0 * scale;
        let color = Color::from_rgba8(INK[0], INK[1], INK[2], 255);
        for (look, x) in &self.glyphs {
            let place = Transform::from_row(scale, 0.0, 0.0, -scale, left + x * scale, baseline);
            glyph::paint(face, look, &mut canvas.as_mut(), place, color);
        }
    }
}
