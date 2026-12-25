//! 画 `COLR` 表的彩色字形：一层层的纯色和渐变，带裁剪、变形和混合。

use tiny_skia::{
    BlendMode, Color, FillRule, GradientStop, LinearGradient, Mask, Paint, Path, PathBuilder,
    Pixmap, PixmapMut, PixmapPaint, Point, RadialGradient, Rect, Shader, SpreadMode, SweepGradient,
    Transform,
};
use ttf_parser::{
    colr::{self, ClipBox, CompositeMode, GradientExtend, GradientStopsIter},
    Face, GlyphId, RgbaColor,
};

use crate::{color_cost, glyph};

/// 一个字最多画这么多步，图层和裁剪最多叠这么深。层可以互相引用，坏文件能写出画不完的字。
const MAX_STEPS: u32 = 2_000;
const MAX_NESTED: usize = 16;
const MAX_STOPS: usize = 256;

/// 用第一个调色板画，跟随文字颜色的部分用 `ink`。
pub fn paint(face: &Face, glyph: GlyphId, canvas: &mut PixmapMut, place: Transform, ink: Color) {
    let Some(sheet) = Pixmap::new(canvas.width(), canvas.height()) else {
        return;
    };
    if !color_cost::affordable(face, glyph) {
        eprintln!("color glyph refers to too many layers, giving up on the file");
        std::panic::resume_unwind(Box::new(()));
    }
    let mut painter = Painter {
        face,
        place,
        saved: Vec::new(),
        path: None,
        clips: Vec::new(),
        sheets: vec![(sheet, BlendMode::SourceOver)],
        steps: 0,
    };
    let ink = ink.to_color_u8();
    let ink = RgbaColor::new(ink.red(), ink.green(), ink.blue(), ink.alpha());
    face.paint_color_glyph(glyph, 0, ink, &mut painter);
    // 坏文件可能没把图层收完。
    while painter.sheets.len() > 1 {
        colr::Painter::pop_layer(&mut painter);
    }
    let sheet = &painter.sheets[0].0;
    let plain = PixmapPaint::default();
    canvas.draw_pixmap(0, 0, sheet.as_ref(), &plain, Transform::identity(), None);
}

struct Painter<'f, 'a> {
    face: &'f Face<'a>,
    /// 现在的坐标换到画布像素。
    place: Transform,
    saved: Vec<Transform>,
    /// 最近一次取的轮廓，已经是画布像素。
    path: Option<Path>,
    /// 叠着的裁剪，每一层都已经和外面的取过交集。
    clips: Vec<Mask>,
    /// 叠着的图层，和各自收回去时怎么混合。
    sheets: Vec<(Pixmap, BlendMode)>,
    steps: u32,
}

impl Painter<'_, '_> {
    /// 回调停不下来，只能中断：外面的 `handle_call` 接着，按坏文件报错。
    fn step(&mut self) {
        self.steps += 1;
        let nested = self
            .sheets
            .len()
            .max(self.clips.len())
            .max(self.saved.len());
        if self.steps > MAX_STEPS || nested > MAX_NESTED * 4 || self.sheets.len() > MAX_NESTED {
            eprintln!("color glyph takes too many steps, giving up on the file");
            std::panic::resume_unwind(Box::new(()));
        }
    }

    fn clip_to(&mut self, path: Option<Path>) {
        self.step();
        let sheet = &self.sheets[0].0;
        let Some(mut mask) = Mask::new(sheet.width(), sheet.height()) else {
            return;
        };
        if let Some(path) = path {
            mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
            if let Some(outer) = self.clips.last() {
                let pixels = mask.data_mut().iter_mut().zip(outer.data());
                for (pixel, outer) in pixels {
                    *pixel = (u16::from(*pixel) * u16::from(*outer) / 255) as u8;
                }
            }
        }
        self.clips.push(mask);
    }

    fn shader(&self, paint: colr::Paint) -> Option<Shader<'static>> {
        let coords = self.face.variation_coordinates();
        let place = self.place;
        match paint {
            colr::Paint::Solid(color) => Some(Shader::SolidColor(rgba(color))),
            colr::Paint::LinearGradient(line) => {
                let (stops, first, last) = stops(line.stops(0, coords))?;
                let start = Point::from_xy(line.x0, line.y0);
                let end = straighten(
                    start,
                    Point::from_xy(line.x1, line.y1),
                    Point::from_xy(line.x2, line.y2),
                );
                let at = |t: f32| start + scaled(end - start, t);
                let mode = spread(line.extend);
                LinearGradient::new(at(first), at(last), gradient(stops), mode, place)
            }
            colr::Paint::RadialGradient(ring) => {
                let (stops, first, last) = stops(ring.stops(0, coords))?;
                let start = Point::from_xy(ring.x0, ring.y0);
                let end = Point::from_xy(ring.x1, ring.y1);
                let at = |t: f32| start + scaled(end - start, t);
                let radius = |t: f32| (ring.r0 + (ring.r1 - ring.r0) * t).max(0.0);
                RadialGradient::new(
                    at(first),
                    radius(first),
                    at(last),
                    radius(last),
                    gradient(stops),
                    spread(ring.extend),
                    place,
                )
            }
            colr::Paint::SweepGradient(sweep) => {
                let (mut stops, first, last) = stops(sweep.stops(0, coords))?;
                // 角度的单位是半圈。
                let turn = sweep.end_angle - sweep.start_angle;
                let at = |t: f32| (sweep.start_angle + turn * t) * 180.0;
                let (mut from, mut to) = (at(first), at(last));
                if from > to {
                    (from, to) = (to, from);
                    let turned = stops.into_iter().rev();
                    stops = turned.map(|(at, color)| (1.0 - at, color)).collect();
                }
                let center = Point::from_xy(sweep.center_x, sweep.center_y);
                SweepGradient::new(
                    center,
                    from,
                    to,
                    gradient(stops),
                    spread(sweep.extend),
                    place,
                )
            }
        }
    }
}

impl<'a> colr::Painter<'a> for Painter<'_, 'a> {
    fn outline_glyph(&mut self, glyph: GlyphId) {
        self.step();
        let path = glyph::outline(self.face, glyph);
        self.path = path.and_then(|path| path.transform(self.place));
    }

    /// 没有裁剪时填最近的轮廓；有裁剪时轮廓已经在裁剪里，铺满就行。
    fn paint(&mut self, paint: colr::Paint<'a>) {
        self.step();
        let Some(shader) = self.shader(paint) else {
            return;
        };
        let paint = Paint {
            shader,
            anti_alias: true,
            ..Default::default()
        };
        let clip = self.clips.last();
        let Some((sheet, _)) = self.sheets.last_mut() else {
            return;
        };
        let whole = Rect::from_xywh(0.0, 0.0, sheet.width() as f32, sheet.height() as f32);
        let whole = whole.map(PathBuilder::from_rect);
        let path = if clip.is_some() { &whole } else { &self.path };
        if let Some(path) = path {
            sheet.fill_path(path, &paint, FillRule::Winding, Transform::identity(), clip);
        }
    }

    fn push_clip(&mut self) {
        let path = self.path.clone();
        self.clip_to(path);
    }

    fn push_clip_box(&mut self, area: ClipBox) {
        let area = Rect::from_ltrb(area.x_min, area.y_min, area.x_max, area.y_max);
        let path = area.map(PathBuilder::from_rect);
        self.clip_to(path.and_then(|path| path.transform(self.place)));
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn push_layer(&mut self, mode: CompositeMode) {
        self.step();
        let sheet = &self.sheets[0].0;
        if let Some(sheet) = Pixmap::new(sheet.width(), sheet.height()) {
            self.sheets.push((sheet, blend(mode)));
        }
    }

    fn pop_layer(&mut self) {
        if self.sheets.len() < 2 {
            return;
        }
        let Some((sheet, blend_mode)) = self.sheets.pop() else {
            return;
        };
        let paint = PixmapPaint {
            blend_mode,
            ..Default::default()
        };
        if let Some((below, _)) = self.sheets.last_mut() {
            let clip = self.clips.last();
            below.draw_pixmap(0, 0, sheet.as_ref(), &paint, Transform::identity(), clip);
        }
    }

    fn push_transform(&mut self, inner: ttf_parser::Transform) {
        self.step();
        self.saved.push(self.place);
        let inner = Transform::from_row(inner.a, inner.b, inner.c, inner.d, inner.e, inner.f);
        self.place = self.place.pre_concat(inner);
    }

    fn pop_transform(&mut self) {
        if let Some(place) = self.saved.pop() {
            self.place = place;
        }
    }
}

type Stops = Vec<(f32, Color)>;

/// 色标，位置缩放到 0 到 1，和原来的首尾位置。字体里的色标可以在 0 到 1 外面，渐变的两端要跟着挪。
fn stops(raw: GradientStopsIter) -> Option<(Stops, f32, f32)> {
    let raw = raw.take(MAX_STOPS);
    let mut stops = raw
        .map(|stop| (stop.stop_offset, rgba(stop.color)))
        .collect::<Stops>();
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (first, last) = (stops.first()?.0, stops.last()?.0);
    let width = last - first;
    if width <= 0.0 {
        return Some((vec![*stops.last()?], first, last));
    }
    for (at, _) in &mut stops {
        *at = (*at - first) / width;
    }
    Some((stops, first, last))
}

fn gradient(stops: Stops) -> Vec<GradientStop> {
    let stops = stops.into_iter();
    stops
        .map(|(at, color)| GradientStop::new(at, color))
        .collect()
}

/// 线性渐变的第三个点定颜色带的方向，和它连线垂直的那一截才是渐变的长度。
fn straighten(start: Point, end: Point, side: Point) -> Point {
    let (along, side) = (end - start, side - start);
    let across = Point::from_xy(-side.y, side.x);
    let length = across.dot(across);
    if length <= 0.0 {
        return end;
    }
    start + scaled(across, along.dot(across) / length)
}

fn scaled(mut point: Point, scale: f32) -> Point {
    point.scale(scale);
    point
}

fn spread(extend: GradientExtend) -> SpreadMode {
    match extend {
        GradientExtend::Pad => SpreadMode::Pad,
        GradientExtend::Repeat => SpreadMode::Repeat,
        GradientExtend::Reflect => SpreadMode::Reflect,
    }
}

fn rgba(color: RgbaColor) -> Color {
    Color::from_rgba8(color.red, color.green, color.blue, color.alpha)
}

fn blend(mode: CompositeMode) -> BlendMode {
    match mode {
        CompositeMode::Clear => BlendMode::Clear,
        CompositeMode::Source => BlendMode::Source,
        CompositeMode::Destination => BlendMode::Destination,
        CompositeMode::SourceOver => BlendMode::SourceOver,
        CompositeMode::DestinationOver => BlendMode::DestinationOver,
        CompositeMode::SourceIn => BlendMode::SourceIn,
        CompositeMode::DestinationIn => BlendMode::DestinationIn,
        CompositeMode::SourceOut => BlendMode::SourceOut,
        CompositeMode::DestinationOut => BlendMode::DestinationOut,
        CompositeMode::SourceAtop => BlendMode::SourceAtop,
        CompositeMode::DestinationAtop => BlendMode::DestinationAtop,
        CompositeMode::Xor => BlendMode::Xor,
        CompositeMode::Plus => BlendMode::Plus,
        CompositeMode::Screen => BlendMode::Screen,
        CompositeMode::Overlay => BlendMode::Overlay,
        CompositeMode::Darken => BlendMode::Darken,
        CompositeMode::Lighten => BlendMode::Lighten,
        CompositeMode::ColorDodge => BlendMode::ColorDodge,
        CompositeMode::ColorBurn => BlendMode::ColorBurn,
        CompositeMode::HardLight => BlendMode::HardLight,
        CompositeMode::SoftLight => BlendMode::SoftLight,
        CompositeMode::Difference => BlendMode::Difference,
        CompositeMode::Exclusion => BlendMode::Exclusion,
        CompositeMode::Multiply => BlendMode::Multiply,
        CompositeMode::Hue => BlendMode::Hue,
        CompositeMode::Saturation => BlendMode::Saturation,
        CompositeMode::Color => BlendMode::Color,
        CompositeMode::Luminosity => BlendMode::Luminosity,
    }
}
