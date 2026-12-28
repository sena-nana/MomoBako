//! 解码图标和封面。尺寸和内存都有上限。

use std::io::{BufRead, Cursor, Seek};
use std::path::Path;

use image::{ImageReader, Limits, RgbaImage};

use crate::source::small_file;

/// 封面文件最多这么大。
const MAX_FILE: u64 = 64 * 1024 * 1024;
const MAX_SIDE: u32 = 12_000;
/// 解码最多用这么多内存。
const MAX_MEMORY: u64 = 256 * 1024 * 1024;

/// 按内容认格式，解成 RGBA；解不开的没有。
pub fn decode(reader: impl BufRead + Seek) -> Option<RgbaImage> {
    let mut reader = ImageReader::new(reader).with_guessed_format().ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_MEMORY);
    reader.limits(limits);
    match reader.decode() {
        Ok(image) if image.width() > 0 && image.height() > 0 => Some(image.into_rgba8()),
        Ok(_) => None,
        Err(error) => {
            eprintln!("picture not decoded: {error}");
            None
        }
    }
}

pub fn from_bytes(bytes: &[u8]) -> Option<RgbaImage> {
    // `.icns` 里新一些的尺寸直接放着 PNG，取最大的一张。
    if bytes.starts_with(b"icns") {
        return from_bytes(apple_icon(bytes)?);
    }
    decode(Cursor::new(bytes))
}

pub fn from_file(path: &Path) -> Option<RgbaImage> {
    match small_file(path, MAX_FILE) {
        Ok(bytes) => from_bytes(&bytes),
        Err(error) => {
            eprintln!("picture not read {}: {error}", path.display());
            None
        }
    }
}

fn apple_icon(bytes: &[u8]) -> Option<&[u8]> {
    let mut at = 8;
    let mut best: Option<&[u8]> = None;
    while let Some(len) = crate::source::u32_be(bytes, at + 4) {
        let len = len as usize;
        let Some(data) = at.checked_add(len).and_then(|end| bytes.get(at + 8..end)) else {
            break;
        };
        let bigger = best.is_none_or(|best| data.len() > best.len());
        if data.starts_with(b"\x89PNG") && bigger {
            best = Some(data);
        }
        at += len.max(8);
    }
    best
}
