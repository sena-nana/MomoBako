//! 把一页画成像素：先铺纸色，再照分页记下的几块把字、图和分隔线画上去，两页摊开时书缝一侧压一层淡影。

use nana_ui::nana_text::TextLayout;
use nana_ui::nana_text::raster::{
    GlyphImage, GlyphImageFormat, GlyphRenderMode, PlatformRasterizer, default_rasterizer,
    rasterize_layout,
};

use super::compose::compose;
use super::paginate::{Body, PieceKind, Typeset, body, lay};
use super::{Flow, Paper, engine};
use crate::backend::services::mutsuki_host::PluginImage;

/// 书缝的淡影有多宽、最深多少。
const FOLD: f32 = 50.0;
const FOLD_DEPTH: f32 = 0.07;
/// 一张画面最大多少像素高和宽。
const LARGEST: f32 = 8192.0;

/// 画好的一页。
pub(crate) struct Drawn {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// 画第几页。`fold` 时两页之间画书缝的影子；`scale` 是界面上一个点有几个像素；`picture` 按名字取书里的图，给的数是最长边要多少像素。
pub(crate) fn draw(
    typeset: &Typeset,
    index: usize,
    (paper, fold): (Paper, bool),
    scale: f32,
    picture: &dyn Fn(&str, u32) -> Result<PluginImage, String>,
) -> Result<Drawn, String> {
    let setting = &typeset.setting;
    let page = typeset.pages.get(index).ok_or("没有这一页")?;
    let (wide, tall) = (setting.page.0, page.height);
    let scale = scale.min(LARGEST / wide).min(LARGEST / tall).max(0.01);
    let mut canvas = Canvas::new(
        (wide * scale).round() as u32,
        (tall * scale).round() as u32,
        paper,
    );
    let on_right = setting.flow == Flow::Spread && index % 2 == 1;
    let area = body(setting);
    let left = if on_right { area.inner } else { area.outer };
    let mut rasterizer = default_rasterizer(engine::engine());
    for piece in &page.pieces {
        let Some(block) = typeset.contents.block(piece.section, piece.block) else {
            continue;
        };
        let top = page.top + piece.y;
        match &piece.kind {
            PieceKind::Lines { from, lines } => {
                let composed = compose(&typeset.contents, block, setting, area.width);
                let mut layout = lay(&composed).as_ref().clone();
                let Some(first) = layout.lines.get(*from).map(|line| line.bounds.y) else {
                    continue;
                };
                keep_lines(&mut layout, *from, lines.len());
                let origin = [(left + composed.left) * scale, (top - first) * scale];
                write(&mut canvas, &mut rasterizer, &layout, scale, origin);
            }
            PieceKind::Picture { size } => {
                let at = (left + (area.width - size.0) / 2.0, top);
                place_picture(&mut canvas, block, at, *size, scale, picture);
            }
            PieceKind::Rule => rule(
                &mut canvas,
                &area,
                setting.leading.line(setting.size),
                left,
                top,
                scale,
            ),
        }
    }
    if fold && setting.flow == Flow::Spread {
        canvas.fold(on_right, FOLD * scale);
    }
    Ok(Drawn {
        width: canvas.width,
        height: canvas.height,
        rgba: canvas.rgba,
    })
}

/// 只留下从第 `from` 行起的 `count` 行和它们的注音。
fn keep_lines(layout: &mut TextLayout, from: usize, count: usize) {
    let kept = from as u32..(from + count) as u32;
    layout.lines.retain(|line| kept.contains(&line.index));
    layout.rubies.retain(|ruby| kept.contains(&ruby.line));
}

fn write(
    canvas: &mut Canvas,
    rasterizer: &mut PlatformRasterizer,
    layout: &TextLayout,
    scale: f32,
    origin: [f32; 2],
) {
    let mode = GlyphRenderMode::Mask;
    for glyph in rasterize_layout(rasterizer, layout, scale, origin, mode) {
        canvas.glyph(glyph.at, &glyph.image);
    }
}

/// 取不出来的图垫一块淡色。
fn place_picture(
    canvas: &mut Canvas,
    block: &crate::backend::services::mutsuki_host::TextBlock,
    at: (f32, f32),
    size: (f32, f32),
    scale: f32,
    picture: &dyn Fn(&str, u32) -> Result<PluginImage, String>,
) {
    let pixels = |length: f32| (length * scale).round().max(1.0) as u32;
    let (width, height) = (pixels(size.0), pixels(size.1));
    let corner = [(at.0 * scale).round() as i32, (at.1 * scale).round() as i32];
    let name = block.picture.as_ref().map_or("", |picture| &picture.name);
    match picture(name, width.max(height)) {
        Ok(found) => {
            let filter = image::imageops::FilterType::CatmullRom;
            let fitted = found.image.resize_exact(width, height, filter).into_rgba8();
            for (x, y, pixel) in fitted.enumerate_pixels() {
                let [red, green, blue, alpha] = pixel.0;
                let at = [corner[0] + x as i32, corner[1] + y as i32];
                canvas.blend(at, [red, green, blue], alpha);
            }
        }
        Err(error) => {
            eprintln!("Nana 书里的图取不出来：{name}：{error}");
            canvas.tint(corner, (width, height), 20);
        }
    }
}

/// 段落之间的分隔线：正中一条短线。
fn rule(canvas: &mut Canvas, area: &Body, line: f32, left: f32, top: f32, scale: f32) {
    let width = (area.width * 0.3).round();
    let x = (left + (area.width - width) / 2.0) * scale;
    let y = (top + line) * scale;
    let size = ((width * scale) as u32, scale.round().max(1.0) as u32);
    canvas.tint([x.round() as i32, y.round() as i32], size, 96);
}

/// 不透明的一张画布。
struct Canvas {
    width: u32,
    height: u32,
    ink: [u8; 3],
    rgba: Vec<u8>,
}

impl Canvas {
    fn new(width: u32, height: u32, paper: Paper) -> Self {
        let (width, height) = (width.max(1), height.max(1));
        let [red, green, blue] = paper.paper;
        Self {
            width,
            height,
            ink: paper.ink,
            rgba: [red, green, blue, 0xff].repeat(width as usize * height as usize),
        }
    }

    /// 在一个像素上盖 `alpha` 深的颜色，画布外面的不管。
    fn blend(&mut self, [x, y]: [i32; 2], color: [u8; 3], alpha: u8) {
        if alpha == 0 || x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let at = (y as usize * self.width as usize + x as usize) * 4;
        let alpha = u32::from(alpha);
        for (under, over) in self.rgba[at..at + 3].iter_mut().zip(color) {
            let mixed = u32::from(*under) * (255 - alpha) + u32::from(over) * alpha;
            *under = ((mixed + 127) / 255) as u8;
        }
    }

    fn glyph(&mut self, at: [i32; 2], glyph: &GlyphImage) {
        let row = glyph.width as usize;
        for y in 0..glyph.height as usize {
            for x in 0..row {
                let spot = [at[0] + x as i32, at[1] + y as i32];
                let index = y * row + x;
                match glyph.format {
                    GlyphImageFormat::Mask => {
                        self.blend(spot, self.ink, glyph.data[index]);
                    }
                    GlyphImageFormat::ColorRgba => {
                        let pixel = &glyph.data[index * 4..index * 4 + 4];
                        self.blend(spot, [pixel[0], pixel[1], pixel[2]], pixel[3]);
                    }
                    // 没要过逐子像素的。
                    GlyphImageFormat::SubpixelRgb => {}
                }
            }
        }
    }

    /// 一块淡淡的字色。
    fn tint(&mut self, [left, top]: [i32; 2], (width, height): (u32, u32), alpha: u8) {
        for y in 0..height as i32 {
            for x in 0..width as i32 {
                self.blend([left + x, top + y], self.ink, alpha);
            }
        }
    }

    /// 书缝那一侧往里淡下去的影子。
    fn fold(&mut self, on_left: bool, reach: f32) {
        let reach = reach.min(self.width as f32).max(1.0);
        for step in 0..reach as u32 {
            let depth = (1.0 - step as f32 / reach) * FOLD_DEPTH * 255.0;
            let x = if on_left { step } else { self.width - 1 - step };
            for y in 0..self.height as i32 {
                self.blend([x as i32, y], [0, 0, 0], depth.round() as u8);
            }
        }
    }
}
