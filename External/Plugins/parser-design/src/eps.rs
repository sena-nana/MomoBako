//! EPS 和没有 PDF 内容的老 AI。里面是一段程序，不解释它，只画文件自带的预览图：DOS 头里的 TIFF、WMF，
//! 或者写在注释里的黑白点阵和 XMP 小图。

use std::collections::HashSet;
use std::path::Path;

use image::RgbaImage;

use crate::canvas::{draw as draw_rows, Deadline, View};
use crate::document::{Document, Picture, Rect, Target};
use crate::{fonts, images, scan, xmp, Drawn};

/// 尺寸、字体这些写在开头的注释里。
const MAX_HEAD: u64 = 1024 * 1024;
/// 预览图最多这么大。
const MAX_PREVIEW: u64 = 64 * 1024 * 1024;

/// 带预览的 EPS 开头这四个字节。
const DOS_HEAD: [u8; 4] = [0xc5, 0xd0, 0xd3, 0xc6];

pub fn is(head: &[u8]) -> bool {
    head.starts_with(&DOS_HEAD) || head.starts_with(b"%!")
}

/// 自带的预览图。
enum Preview {
    /// 图片文件的内容。
    File(Vec<u8>),
    Pixels(RgbaImage),
}

struct Eps {
    /// 程序开头的一段，注释都在这里。
    head: Vec<u8>,
    preview: Option<Preview>,
}

fn load(path: &Path) -> Result<Eps, String> {
    let head = scan::read(path, 0, 32)?;
    if !is(&head) {
        return Err("不是 EPS 文件".into());
    }
    let mut preview = None;
    let mut start = 0;
    if head.starts_with(&DOS_HEAD) && head.len() >= 28 {
        let number = |at: usize| {
            let four = [head[at], head[at + 1], head[at + 2], head[at + 3]];
            u64::from(u32::from_le_bytes(four))
        };
        start = number(4);
        // 次序是程序、WMF、TIFF，各有位置和长度。
        let (wmf, tiff) = ((number(12), number(16)), (number(20), number(24)));
        if tiff.1 > 0 {
            let bytes = scan::read(path, tiff.0, tiff.1.min(MAX_PREVIEW))?;
            preview = logged(images::from_palette_tiff(&bytes))
                .map(|picture| picture.map_or(Preview::File(bytes), Preview::Pixels));
        } else if wmf.1 > 0 {
            let bytes = scan::read(path, wmf.0, wmf.1.min(MAX_PREVIEW))?;
            preview = logged(from_wmf(&bytes)).map(Preview::Pixels);
        }
    }
    let head = scan::read(path, start, MAX_HEAD)?;
    if preview.is_none() {
        preview = logged(from_comments(&head)).flatten().map(Preview::Pixels);
    }
    if preview.is_none() {
        let mut pictures = logged(xmp::find(path)).unwrap_or_default().pictures;
        preview = pictures.pop().map(Preview::File);
    }
    // 预览图读得出尺寸才算数。
    if let Some(Preview::File(bytes)) = &preview {
        if logged(images::size(bytes)).is_none() {
            preview = None;
        }
    }
    Ok(Eps { head, preview })
}

fn logged<T>(read: Result<T, String>) -> Option<T> {
    read.map_err(|error| eprintln!("design EPS preview skipped: {error}"))
        .ok()
}

/// 注释里写着的一项。
fn comment<'a>(lines: &[&'a str], key: &str) -> Option<&'a str> {
    let found = lines.iter().filter_map(|line| line.strip_prefix(key));
    let mut found = found.map(str::trim);
    found.find(|value| !value.is_empty() && !value.starts_with("(atend)"))
}

pub fn describe(path: &Path, document: &mut Document) -> Result<(), String> {
    let eps = load(path)?;
    let text = String::from_utf8_lossy(&eps.head);
    let lines = text.split(['\n', '\r']).collect::<Vec<_>>();
    let bounds = comment(&lines, "%%HiResBoundingBox:");
    let bounds = bounds.or_else(|| comment(&lines, "%%BoundingBox:"));
    let bounds = bounds.map(|bounds| {
        let numbers = bounds.split_whitespace().map(str::parse::<f64>);
        numbers.collect::<Result<Vec<_>, _>>().unwrap_or_default()
    });
    if let Some([left, bottom, right, top]) = bounds.as_deref() {
        let side = |from: &f64, to: &f64| (to - from).round().clamp(0.0, 1e6) as u32;
        (document.width, document.height) = (side(left, right), side(bottom, top));
    }
    let maker = comment(&lines, "%%Creator:").unwrap_or_default();
    let makers = [
        ("Illustrator", "Illustrator"),
        ("Photoshop", "Photoshop"),
        ("CorelDRAW", "CorelDRAW"),
        ("InDesign", "InDesign"),
        ("Inkscape", "Inkscape"),
    ];
    let known = makers.iter().find(|(word, _)| maker.contains(word));
    document.tool = known.map(|(_, name)| *name).or(document.tool);
    let modes = [("CMYK", "CMYK"), ("RGB", "RGB")];
    let colors = comment(&lines, "%%DocumentProcessColors:").unwrap_or_default();
    document.color_mode = if colors.contains("Cyan") || colors.contains("Magenta") {
        Some("CMYK")
    } else {
        let mode = comment(&lines, "%AI9_ColorModel:").map(|mode| modes[usize::from(mode == "1")]);
        mode.map(|(_, name)| name)
    };
    document.fonts = needed_fonts(&lines);
    match &eps.preview {
        Some(preview) => {
            document.picture = Picture::Preview;
            document.reason = Some("画的是文件自带的预览图，原稿要用做它的软件打开".into());
            if document.width == 0 || document.height == 0 {
                (document.width, document.height) = match preview {
                    Preview::File(bytes) => images::size(bytes)?,
                    Preview::Pixels(picture) => picture.dimensions(),
                };
            }
        }
        None => {
            document.reason = Some("文件里没有 PDF 内容，也没有预览图，要用做它的软件打开".into());
        }
    }
    Ok(())
}

/// `%%DocumentFonts` 和 `%%DocumentNeededResources: font 名字`，一行写不下时后面几行以 `%%+` 开头。
fn needed_fonts(lines: &[&str]) -> Vec<crate::document::Font> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    let mut listing = false;
    for line in lines {
        let rest = if let Some(rest) = line.strip_prefix("%%+") {
            rest
        } else {
            listing = ["%%Document", "%%PageFonts:", "%%PageResources:"]
                .iter()
                .any(|key| line.starts_with(key));
            line.split_once(':').map_or("", |(_, rest)| rest)
        };
        if !listing {
            continue;
        }
        let bare = line.starts_with("%%DocumentFonts:")
            || line.starts_with("%%DocumentNeededFonts:")
            || line.starts_with("%%DocumentSuppliedFonts:");
        let rest = rest.trim();
        let names = match rest.strip_prefix("font ") {
            Some(names) => names,
            None if bare => rest,
            None => continue,
        };
        for name in names.split_whitespace().filter(|name| *name != "(atend)") {
            if seen.insert(name.to_string()) {
                found.extend(fonts::from_name(name));
            }
        }
    }
    found
}

pub fn draw(path: &Path, target: &Target, edge: u32, deadline: Deadline) -> Result<Drawn, String> {
    if *target != Target::Whole {
        return Err("文件里只有整张的预览图".into());
    }
    let preview = load(path)?.preview;
    match preview.ok_or("文件里没有 PDF 内容，也没有预览图，画不出来")? {
        Preview::File(bytes) => images::draw(&bytes, None, edge, deadline),
        Preview::Pixels(picture) => {
            let (width, height) = picture.dimensions();
            let place = Rect::new(0, 0, width, height);
            let view = View::fit(place, edge);
            let mut rows = images::Whole::from(picture);
            Ok(Drawn {
                canvas: draw_rows(&mut rows, place, &view, deadline)?,
                width,
                height,
            })
        }
    }
}

/// WMF 预览多半只是包着一张位图，取最大的那张；真用线条画的画不了。
fn from_wmf(bytes: &[u8]) -> Result<RgbaImage, String> {
    let short = |at: usize| {
        Some(usize::from(u16::from_le_bytes([
            *bytes.get(at)?,
            *bytes.get(at + 1)?,
        ])))
    };
    let long = |at: usize| Some(short(at)? | short(at + 2)? << 16);
    // 有的在前面多一个 22 字节的头。
    let start = if bytes.starts_with(&[0xd7, 0xcd, 0xc6, 0x9a]) {
        22
    } else {
        0
    };
    let mut at = start + short(start + 2).unwrap_or(9) * 2;
    let mut best: Option<&[u8]> = None;
    while let (Some(size), Some(kind)) = (long(at), short(at + 4)) {
        if size < 3 || kind == 0 {
            break;
        }
        let end = at + size * 2;
        // 三种贴位图的记录，位图前面的参数各不一样长。
        let head = match kind {
            0x0f43 => 28,
            0x0b41 => 26,
            0x0d33 => 24,
            0x0940 => 22,
            _ => 0,
        };
        if head > 0 {
            if let Some(dib) = bytes.get(at + head..end.min(bytes.len())) {
                if best.is_none_or(|best| dib.len() > best.len()) {
                    best = Some(dib);
                }
            }
        }
        at = end;
    }
    images::from_dib(best.ok_or("WMF 预览里没有位图")?)
}

/// 注释里的点阵：`%%BeginPreview: 宽 高 位数 行数`，后面每行 `% ` 加十六进制，数大的是黑。
fn from_comments(head: &[u8]) -> Result<Option<RgbaImage>, String> {
    let Some(at) = memchr::memmem::find(head, b"%%BeginPreview:") else {
        return Ok(None);
    };
    let text = String::from_utf8_lossy(&head[at..]);
    let mut lines = text.lines();
    let first = lines.next().unwrap_or_default();
    let numbers = first.split_whitespace().skip(1).map(str::parse::<u32>);
    let numbers = numbers.collect::<Result<Vec<_>, _>>();
    let numbers = numbers.map_err(|error| format!("预览图的参数不对（{error}）"))?;
    let [width, height, depth, ..] = numbers[..] else {
        return Err("预览图的参数不对".into());
    };
    let sound = (1..=4096).contains(&width) && (1..=4096).contains(&height);
    if !sound || !matches!(depth, 1 | 2 | 4 | 8) {
        return Err("预览图的参数不对".into());
    }
    let mut bits = Vec::new();
    for line in lines.take_while(|line| !line.starts_with("%%EndPreview")) {
        let digits = line.chars().filter_map(|digit| digit.to_digit(16));
        bits.extend(digits.map(|digit| digit as u8));
    }
    // 每行补齐到整字节，也就是两个十六进制数字。
    let row = ((width * depth).div_ceil(8) * 2) as usize;
    let most = (1_u32 << depth) - 1;
    Ok(Some(RgbaImage::from_fn(width, height, |x, y| {
        let line = y as usize * row;
        let bit = (x * depth) as usize;
        let four = |at: usize| u32::from(bits.get(line + at).copied().unwrap_or(0));
        let ink = if depth == 8 {
            four(bit / 4) << 4 | four(bit / 4 + 1)
        } else {
            four(bit / 4) >> (4 - depth as usize - bit % 4) & most
        };
        let light = 255 - (ink * 255 / most) as u8;
        image::Rgba([light, light, light, 255])
    })))
}
