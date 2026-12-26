//! 文件里自带的整张图或小图：PNG 一行一行解，别的整张解开，都有大小上限。

use std::io::Cursor;

use image::{DynamicImage, ImageDecoder, ImageReader, Limits, RgbaImage};
use png::{ColorType, Transformations};

use crate::canvas::{draw as draw_rows, Deadline, Rows, View};
use crate::document::{Document, Rect, Target};
use crate::Drawn;

/// 整张解开的图最多占这么多内存。
const MOST_BYTES: u64 = 256 * 1024 * 1024;
/// 每边最多这么长。
const MAX_SIDE: u32 = 100_000;
/// 画板的长宽比和预览图差在这个比例以内，才当预览图画的就是这几个画板。
const SAME_SHAPE: f64 = 0.02;

fn unreadable(error: impl std::fmt::Display) -> String {
    format!("自带的图读不出来（{error}）")
}

/// 图有多大，只看开头。
pub fn size(bytes: &[u8]) -> Result<(u32, u32), String> {
    let reader = ImageReader::new(Cursor::new(bytes));
    let reader = reader.with_guessed_format().map_err(unreadable)?;
    let (width, height) = reader.into_dimensions().map_err(unreadable)?;
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return Err("自带的图尺寸不对".into());
    }
    Ok((width, height))
}

/// 画图的一部分，`part` 以图自己的像素计，没有就是整张。
pub fn draw(
    bytes: &[u8],
    part: Option<Rect>,
    edge: u32,
    deadline: Deadline,
) -> Result<Drawn, String> {
    let (width, height) = size(bytes)?;
    let whole = Rect::new(0, 0, width, height);
    let part = part.unwrap_or(whole);
    let view = View::fit(part, edge);
    let mut rows = rows(bytes, width)?;
    Ok(Drawn {
        canvas: draw_rows(rows.as_mut(), whole, &view, deadline)?,
        width: part.width,
        height: part.height,
    })
}

/// 任何一种能读的图，一行一行交出来。
pub fn rows<'a>(bytes: &'a [u8], width: u32) -> Result<Box<dyn Rows + 'a>, String> {
    if let Some(rows) = PngRows::new(bytes)? {
        return Ok(Box::new(rows));
    }
    let reader = ImageReader::new(Cursor::new(bytes));
    let mut reader = reader.with_guessed_format().map_err(unreadable)?;
    reader.limits(limits());
    let picture = reader.decode().map_err(unreadable)?;
    Ok(Box::new(Whole::new(picture, width)?))
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MOST_BYTES);
    limits
}

/// 带颜色表的 TIFF，Photoshop 给 EPS 配的预览就是这种，图片库不认。只读不压缩和 PackBits 的一页。
pub fn from_palette_tiff(bytes: &[u8]) -> Result<Option<RgbaImage>, String> {
    let little = bytes.starts_with(b"II*\0");
    if !little && !bytes.starts_with(b"MM\0*") {
        return Ok(None);
    }
    let number = |at: usize, size: usize| {
        let part = bytes.get(at..at.checked_add(size)?)?;
        let add = |sum: usize, byte: &u8| sum << 8 | usize::from(*byte);
        Some(if little {
            part.iter().rev().fold(0, add)
        } else {
            part.iter().fold(0, add)
        })
    };
    let start = number(4, 4).ok_or("自带的图不完整")?;
    // 一项的全部数值，只认两字节和四字节的整数。
    let field = |tag: usize| {
        let count = number(start, 2)?;
        let entry = (0..count).map(|index| start + 2 + index * 12);
        let entry = entry.into_iter().find(|at| number(*at, 2) == Some(tag))?;
        let size = if number(entry + 2, 2)? == 3 { 2 } else { 4 };
        let many = number(entry + 4, 4)?.min(MAX_SIDE as usize);
        let inside = size * many <= 4;
        let from = if inside {
            entry + 8
        } else {
            number(entry + 8, 4)?
        };
        (0..many)
            .map(|at| number(from + at * size, size))
            .collect::<Option<Vec<_>>>()
    };
    let one = |tag: usize, default: usize| {
        field(tag)
            .and_then(|all| all.first().copied())
            .unwrap_or(default)
    };
    if one(262, 0) != 3 {
        return Ok(None);
    }
    let (width, height, depth) = (one(256, 0), one(257, 0), one(258, 1));
    let squeezed = one(259, 1);
    let sound = (1..=8192).contains(&width) && (1..=8192).contains(&height);
    let colors = field(320).unwrap_or_default();
    if !sound || !matches!(depth, 1 | 4 | 8) || colors.len() != 3 << depth {
        return Err("自带的图是不认得的 TIFF".into());
    }
    let row = (width * depth).div_ceil(8);
    let each = one(278, height).clamp(1, height);
    let starts = field(273).unwrap_or_default();
    let sizes = field(279).unwrap_or_default();
    let mut indexes = vec![0_u8; row * height];
    let strips = indexes
        .chunks_mut(row * each)
        .zip(starts.iter().zip(&sizes));
    for (strip, (from, size)) in strips {
        let packed = from
            .checked_add(*size)
            .and_then(|end| bytes.get(*from..end));
        let packed = packed.ok_or("自带的图不完整")?;
        match squeezed {
            1 => {
                let count = strip.len().min(packed.len());
                strip[..count].copy_from_slice(&packed[..count]);
            }
            32773 => crate::psd::unpack_bits(packed, strip),
            _ => return Err("自带的 TIFF 是不认得的压缩方式".into()),
        }
    }
    let many = 1 << depth;
    Ok(Some(RgbaImage::from_fn(
        width as u32,
        height as u32,
        |x, y| {
            let bit = x as usize * depth;
            let byte = usize::from(indexes[y as usize * row + bit / 8]);
            let index = byte >> (8 - depth - bit % 8) & (many - 1);
            let [red, green, blue] = [0, 1, 2].map(|part| (colors[part * many + index] >> 8) as u8);
            image::Rgba([red, green, blue, 255])
        },
    )))
}

/// 没有文件头的 BMP，图元文件里存的就是它。
pub fn from_dib(bytes: &[u8]) -> Result<RgbaImage, String> {
    let decoder = image::codecs::bmp::BmpDecoder::new_without_file_header(Cursor::new(bytes));
    let mut decoder = decoder.map_err(unreadable)?;
    decoder.set_limits(limits()).map_err(unreadable)?;
    if decoder.total_bytes() > MOST_BYTES {
        return Err("自带的图太大".into());
    }
    let picture = DynamicImage::from_decoder(decoder).map_err(unreadable)?;
    Ok(picture.into_rgba8())
}

/// 已经整张在内存里的。
pub struct Whole {
    rgba: Vec<u8>,
    row: usize,
}

impl Whole {
    fn new(picture: DynamicImage, width: u32) -> Result<Self, String> {
        if picture.width() != width {
            return Err("自带的图尺寸不对".into());
        }
        Ok(Self::from(picture.into_rgba8()))
    }
}

impl From<RgbaImage> for Whole {
    fn from(picture: RgbaImage) -> Self {
        Self {
            row: picture.width() as usize * 4,
            rgba: picture.into_raw(),
        }
    }
}

impl Rows for Whole {
    fn read(&mut self, row: u32, rgba: &mut [u8]) -> Result<(), String> {
        let from = row as usize * self.row;
        let line = self.rgba.get(from..from + self.row).ok_or("图不完整")?;
        rgba.copy_from_slice(line);
        Ok(())
    }
}

/// 不隔行的 PNG，一次只解一行。
struct PngRows<'a> {
    reader: png::Reader<Cursor<&'a [u8]>>,
    color: ColorType,
    next: u32,
}

impl<'a> PngRows<'a> {
    /// 不是 PNG 或是隔行的，交回 `None`，由别的办法整张解。
    fn new(bytes: &'a [u8]) -> Result<Option<Self>, String> {
        if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Ok(None);
        }
        let limits = png::Limits {
            bytes: MOST_BYTES as usize,
        };
        let mut decoder = png::Decoder::new_with_limits(Cursor::new(bytes), limits);
        decoder.set_transformations(
            Transformations::EXPAND | Transformations::STRIP_16 | Transformations::ALPHA,
        );
        let reader = decoder.read_info().map_err(unreadable)?;
        if reader.info().interlaced {
            return Ok(None);
        }
        let (color, _) = reader.output_color_type();
        Ok(Some(Self {
            reader,
            color,
            next: 0,
        }))
    }
}

impl Rows for PngRows<'_> {
    fn read(&mut self, row: u32, rgba: &mut [u8]) -> Result<(), String> {
        while self.next < row {
            self.reader.next_row().map_err(unreadable)?;
            self.next += 1;
        }
        self.next = row + 1;
        let line = self.reader.next_row().map_err(unreadable)?;
        let line = line.ok_or("自带的图不完整")?;
        match self.color {
            ColorType::Rgba => rgba.copy_from_slice(line.data()),
            ColorType::GrayscaleAlpha => {
                for (to, from) in rgba.chunks_exact_mut(4).zip(line.data().chunks_exact(2)) {
                    to.copy_from_slice(&[from[0], from[0], from[0], from[1]]);
                }
            }
            _ => return Err("自带的图是不认得的颜色格式".into()),
        }
        Ok(())
    }
}

/// 只有一张自带的小图时怎么画：整张直接画；画板要预览图正好画着这几个画板才切得出来；图层画不了。
pub fn draw_preview(
    document: &Document,
    bytes: &[u8],
    target: &Target,
    edge: u32,
    deadline: Deadline,
) -> Result<Drawn, String> {
    let part = match target {
        Target::Whole => None,
        Target::Layer(_) => return Err("这种文件里的图层不能单独画".into()),
        Target::Board(index) => {
            let board = document.board(*index)?;
            let (width, height) = size(bytes)?;
            if !same_shape((document.width, document.height), (width, height)) {
                return Err("文件里只有整张的小图，单个画板画不出来".into());
            }
            let scale = f64::from(width) / f64::from(document.width.max(1));
            let near = |value: f64| (value * scale).round();
            let (x, y) = (near(board.x as f64), near(board.y as f64));
            let right = near(board.x as f64 + f64::from(board.width));
            let bottom = near(board.y as f64 + f64::from(board.height));
            let part = Rect::from_edges(y as i64, x as i64, bottom as i64, right as i64);
            if part.is_empty() {
                return Err("这个画板在小图上小得看不见".into());
            }
            Some(part)
        }
    };
    draw(bytes, part, edge, deadline)
}

pub fn same_shape(a: (u32, u32), b: (u32, u32)) -> bool {
    let shape = |(width, height): (u32, u32)| f64::from(width) / f64::from(height.max(1));
    let (a, b) = (shape(a), shape(b));
    // 小图四舍五入会差一个像素，太窄的图按比例看会差很多。
    (a - b).abs() <= SAME_SHAPE * a.max(b)
}
