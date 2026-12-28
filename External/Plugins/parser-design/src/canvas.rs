//! 画面：一行一行读进来，边读边缩到要的大小，几亿像素的图也只占最后那张小图的内存。

use std::path::Path;
use std::time::{Duration, Instant};

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder};

use crate::document::Rect;

/// 画出来最长的边，再要大也只画这么大。宿主的全屏预览要的就是这么多。
pub const MAX_EDGE: u32 = 8192;
/// 宿主单次调用限 30 秒，留几秒写文件。
const DRAWING_TIME: Duration = Duration::from_secs(22);

/// 画到什么时候为止。
#[derive(Clone, Copy)]
pub struct Deadline(Instant);

impl Deadline {
    pub fn new() -> Self {
        Self(Instant::now() + DRAWING_TIME)
    }

    #[cfg(test)]
    pub fn passed() -> Self {
        Self(Instant::now())
    }

    pub fn check(self) -> Result<(), String> {
        if self.over() {
            return Err("画面太大，规定时间里画不完".into());
        }
        Ok(())
    }

    pub fn over(self) -> bool {
        Instant::now() >= self.0
    }
}

/// 从上到下一行一行交出 RGBA，颜色没有乘透明度。行号只会越来越大，可以跳着要。
pub trait Rows {
    fn read(&mut self, row: u32, rgba: &mut [u8]) -> Result<(), String>;
}

/// 要画的是画面上哪一块，画成多大。
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub x: f64,
    pub y: f64,
    /// 横着和竖着各缩成原来的多少，不超过 1。
    across: f64,
    down: f64,
    pub width: u32,
    pub height: u32,
}

impl View {
    /// 把一块画面缩到最长边不超过 `edge`，不放大。
    pub fn fit(place: Rect, edge: u32) -> Self {
        let edge = edge.clamp(1, MAX_EDGE);
        let longest = place.width.max(place.height).max(1);
        let scale = (f64::from(edge) / f64::from(longest)).min(1.0);
        let side = |side: u32| ((f64::from(side) * scale).round() as u32).clamp(1, edge);
        let (width, height) = (side(place.width), side(place.height));
        Self {
            x: place.x as f64,
            y: place.y as f64,
            across: f64::from(width) / f64::from(place.width.max(1)),
            down: f64::from(height) / f64::from(place.height.max(1)),
            width,
            height,
        }
    }

    pub fn pixels(&self) -> usize {
        self.width as usize * self.height as usize
    }
}

/// 缩好的一小块，`x`、`y` 是它在画出来的图上的位置。
#[derive(Clone, Debug)]
pub struct Tile {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// 一个源像素（或一行）落在目标的哪一格，占这一格和下一格各多少。
#[derive(Clone, Copy)]
struct Share {
    at: i64,
    here: f32,
    next: f32,
}

fn share(start: f64, length: f64) -> Share {
    let at = start.floor();
    let here = length.min(at + 1.0 - start);
    let next = length - here;
    Share {
        at: at as i64,
        here: here as f32,
        // 除不尽留下的零头不算，否则边上会多出一圈。
        next: if next > 1e-7 { next as f32 } else { 0.0 },
    }
}

/// 把放在 `place` 的一块像素按面积平均缩进 `view`；落在外面时是 `None`。
///
/// 每个目标像素是它盖住的源像素按面积和透明度加权的平均，先横着加进一行，再竖着加进一两行。
/// 缩得很小时隔几行取一行，每格至少还有四行，看不出差别，几十亿像素的图也来得及。
pub fn paint(
    rows: &mut dyn Rows,
    place: Rect,
    view: &View,
    deadline: Deadline,
) -> Result<Option<Tile>, String> {
    let (left, top) = (place.x as f64 - view.x, place.y as f64 - view.y);
    let range = |start: f64, length: u32, scale: f64, most: u32| {
        let from = (start * scale + 1e-6).floor().clamp(0.0, f64::from(most));
        let to = ((start + f64::from(length)) * scale - 1e-6).ceil();
        (from as u32, to.clamp(from, f64::from(most)) as u32)
    };
    let (x0, x1) = range(left, place.width, view.across, view.width);
    let (y0, y1) = range(top, place.height, view.down, view.height);
    if x0 >= x1 || y0 >= y1 || place.is_empty() {
        return Ok(None);
    }
    let (width, height) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let columns = (0..place.width)
        .map(|column| {
            let start = (left + f64::from(column)) * view.across - f64::from(x0);
            share(start + 1e-9, view.across)
        })
        .collect::<Vec<_>>();
    let step = ((0.25 / view.down).floor() as u32).max(1);
    // 只读和画面相交的行。
    let first = (-top).floor().clamp(0.0, f64::from(place.height)) as u32 / step * step;
    let last = (f64::from(view.height) / view.down - top)
        .ceil()
        .clamp(0.0, f64::from(place.height)) as u32;

    let mut source = vec![0_u8; place.width as usize * 4];
    let mut line = vec![0_f32; width * 4];
    // 正在加的那一行和下一行。
    let mut sums = [vec![0_f32; width * 4], vec![0_f32; width * 4]];
    let mut current = 0_i64;
    let mut rgba = vec![0_u8; width * height * 4];
    for (count, row) in (first..last).step_by(step as usize).enumerate() {
        if count % 64 == 0 {
            deadline.check()?;
        }
        rows.read(row, &mut source)?;
        gather(&source, &columns, &mut line);
        let tall = step.min(place.height - row);
        let start = (top + f64::from(row)) * view.down - f64::from(y0);
        let share = share(start + 1e-9, view.down * f64::from(tall));
        while current < share.at {
            settle(&sums[0], &mut rgba, current, width);
            sums.swap(0, 1);
            sums[1].fill(0.0);
            current += 1;
        }
        for (sum, weight) in sums.iter_mut().zip([share.here, share.next]) {
            // 落在画面上边之外的那一部分不要。
            if weight > 0.0 && share.at == current {
                for (sum, value) in sum.iter_mut().zip(&line) {
                    *sum += value * weight;
                }
            }
        }
        if share.at < current && share.next > 0.0 && share.at + 1 == current {
            for (sum, value) in sums[0].iter_mut().zip(&line) {
                *sum += value * share.next;
            }
        }
    }
    settle(&sums[0], &mut rgba, current, width);
    settle(&sums[1], &mut rgba, current + 1, width);
    Ok(Some(Tile {
        x: x0,
        y: y0,
        width: width as u32,
        height: height as u32,
        rgba,
    }))
}

/// 一行源像素横着缩，颜色先乘上透明度。
fn gather(source: &[u8], columns: &[Share], line: &mut [f32]) {
    line.fill(0.0);
    let width = (line.len() / 4) as i64;
    for (pixel, share) in source.chunks_exact(4).zip(columns) {
        if pixel[3] == 0 {
            continue;
        }
        for (at, weight) in [(share.at, share.here), (share.at + 1, share.next)] {
            if weight <= 0.0 || at < 0 || at >= width {
                continue;
            }
            let alpha = f32::from(pixel[3]) * weight;
            let to = &mut line[at as usize * 4..at as usize * 4 + 4];
            to[0] += f32::from(pixel[0]) * alpha;
            to[1] += f32::from(pixel[1]) * alpha;
            to[2] += f32::from(pixel[2]) * alpha;
            to[3] += alpha;
        }
    }
}

/// 加满的一行写进结果，颜色除回透明度。
fn settle(sum: &[f32], rgba: &mut [u8], row: i64, width: usize) {
    let Ok(row) = usize::try_from(row) else {
        return;
    };
    let from = row * width * 4;
    let Some(line) = rgba.get_mut(from..from + width * 4) else {
        return;
    };
    for (to, sum) in line.chunks_exact_mut(4).zip(sum.chunks_exact(4)) {
        if sum[3] > 0.0 {
            for channel in 0..3 {
                to[channel] = (sum[channel] / sum[3] + 0.5) as u8;
            }
            to[3] = (sum[3] + 0.5) as u8;
        }
    }
}

/// 画好的一张图。
#[derive(Debug)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Canvas {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            rgba: vec![0; width as usize * height as usize * 4],
        }
    }

    /// 把一小块原样放上去，盖掉下面的。正好铺满时不另占内存。
    pub fn place(&mut self, tile: Tile) {
        if (tile.width, tile.height) == (self.width, self.height) {
            self.rgba = tile.rgba;
            return;
        }
        let row = tile.width as usize * 4;
        for (line, source) in tile.rgba.chunks_exact(row).enumerate() {
            let at = (tile.y as usize + line) * self.width as usize + tile.x as usize;
            self.rgba[at * 4..at * 4 + row].copy_from_slice(source);
        }
    }

    /// 写成 PNG，压得快比压得小要紧，宿主读完就删。
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let file = std::fs::File::create(path).map_err(|error| format!("写不出来（{error}）"))?;
        let file = std::io::BufWriter::new(file);
        PngEncoder::new_with_quality(file, CompressionType::Fast, FilterType::Sub)
            .write_image(
                &self.rgba,
                self.width,
                self.height,
                ExtendedColorType::Rgba8,
            )
            .map_err(|error| format!("写不出来（{error}）"))
    }
}

/// 画一整块：读出来缩好，铺在透明的画布上。
pub fn draw(
    rows: &mut dyn Rows,
    place: Rect,
    view: &View,
    deadline: Deadline,
) -> Result<Canvas, String> {
    let tile = paint(rows, place, view, deadline)?;
    let mut canvas = Canvas::new(view.width, view.height);
    if let Some(tile) = tile {
        canvas.place(tile);
    }
    Ok(canvas)
}

/// 由一格一格的方块拼成的画面，一次只留一排方块。`tile(列, 行, RGBA)` 填好一格，每格都按整格的大小给。
pub struct Tiled<F> {
    pub width: u32,
    pub edge: u32,
    tile: F,
    band: Option<u32>,
    pixels: Vec<u8>,
    one: Vec<u8>,
}

impl<F: FnMut(u32, u32, &mut [u8]) -> Result<(), String>> Tiled<F> {
    pub fn new(width: u32, edge: u32, tile: F) -> Self {
        let columns = width.div_ceil(edge) as usize;
        let one = edge as usize * edge as usize * 4;
        Self {
            width,
            edge,
            tile,
            band: None,
            pixels: vec![0; columns * one],
            one: vec![0; one],
        }
    }
}

impl<F: FnMut(u32, u32, &mut [u8]) -> Result<(), String>> Rows for Tiled<F> {
    fn read(&mut self, row: u32, rgba: &mut [u8]) -> Result<(), String> {
        let band = row / self.edge;
        let columns = self.width.div_ceil(self.edge);
        let stride = columns as usize * self.edge as usize * 4;
        let narrow = self.edge as usize * 4;
        if self.band != Some(band) {
            self.band = None;
            for column in 0..columns {
                self.one.fill(0);
                (self.tile)(column, band, &mut self.one)?;
                for (line, source) in self.one.chunks_exact(narrow).enumerate() {
                    let at = line * stride + column as usize * narrow;
                    self.pixels[at..at + narrow].copy_from_slice(source);
                }
            }
            self.band = Some(band);
        }
        let at = (row % self.edge) as usize * stride;
        rgba.copy_from_slice(&self.pixels[at..at + rgba.len()]);
        Ok(())
    }
}
