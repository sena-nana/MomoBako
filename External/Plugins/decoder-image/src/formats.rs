//! 按文件内容认格式，交给对应的解码器。
//!
//! 扩展名靠不住：手机导出的 `.heic` 有时其实是 JPEG，`.heif` 里装的也可能是 AV1。

use std::io::Cursor;

use image::{DynamicImage, ImageDecoder, ImageReader};

use crate::{avif, heic, raw};

/// 文件里装的是什么。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Format {
    Avif,
    Heic,
    /// 普通位图，扩展名写错了。
    Plain,
    /// 相机 RAW，或者认不出来的：只找里面带的 JPEG。
    Raw,
}

/// 认格式。
///
/// HEIC 和 AVIF 用同一种容器，开头是 `ftyp`，后面 4 字节一个品牌：第一个是主品牌，第二个 4 字节是版本，其余是
/// 兼容品牌。品牌里有 `avif` 就是 AVIF；佳能的 CR3 也是这种容器，品牌是 `crx `。
pub(crate) fn detect(bytes: &[u8]) -> Format {
    if bytes.get(4..8) == Some(b"ftyp") {
        let size = bytes
            .first_chunk::<4>()
            .map_or(0, |size| u32::from_be_bytes(*size) as usize);
        let brands = bytes.get(8..size.min(bytes.len())).unwrap_or_default();
        let has = |wanted: &[&[u8; 4]]| {
            brands
                .chunks_exact(4)
                .any(|brand| wanted.iter().any(|wanted| brand == *wanted))
        };
        return if has(&[b"crx "]) {
            Format::Raw
        } else if has(&[b"avif", b"avis"]) {
            Format::Avif
        } else {
            Format::Heic
        };
    }
    // TIFF 开头的可能是 RAW（CR2、NEF、ARW、DNG 都是），宿主自己会解真正的 TIFF，不送来。
    match image::guess_format(bytes) {
        Ok(image::ImageFormat::Tiff) | Err(_) => Format::Raw,
        Ok(_) => Format::Plain,
    }
}

/// 解码并摆正。`max_edge` 只用来在相机 RAW 的几张预览图里挑够大的一张，缩小由调用方做。
pub(crate) fn decode(bytes: &[u8], max_edge: u32) -> Result<DynamicImage, String> {
    match detect(bytes) {
        Format::Avif => avif::decode(bytes),
        Format::Heic => heic::decode(bytes),
        Format::Plain => plain(bytes),
        Format::Raw => raw::decode(bytes, max_edge),
    }
}

fn plain(bytes: &[u8]) -> Result<DynamicImage, String> {
    let read = || -> image::ImageResult<DynamicImage> {
        let mut decoder = ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()?
            .into_decoder()?;
        let orientation = decoder.orientation()?;
        image::Limits::default().reserve(decoder.total_bytes())?;
        let mut image = DynamicImage::from_decoder(decoder)?;
        image.apply_orientation(orientation);
        Ok(image)
    };
    read().map_err(|error| error.to_string())
}
