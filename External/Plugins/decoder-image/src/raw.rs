//! 相机 RAW：不解传感器数据，取相机写在文件里的 JPEG 预览图，按拍摄方向摆正。
//!
//! 各家把预览图放在不同的地方（TIFF 的子目录、厂商备注、CR3 的盒子、RAF 的文件头），但都是完整的 JPEG，
//! 所以不逐家解析，直接在文件里找。传感器数据里碰巧出现 JPEG 开头的，按 JPEG 的段结构走一遍就排除了。

use std::io::Cursor;

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageReader};

/// 一张内嵌的 JPEG：在文件里的位置和宽高。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Preview {
    pub start: usize,
    pub width: u32,
    pub height: u32,
}

impl Preview {
    fn edge(self) -> u32 {
        self.width.max(self.height)
    }
}

/// 取最合适的一张预览图。解不开就换下一张，都解不开时交回最后的原因。
pub(crate) fn decode(bytes: &[u8], max_edge: u32) -> Result<DynamicImage, String> {
    let mut last = "文件里没有带预览图".to_string();
    for preview in ranked(previews(bytes), max_edge) {
        match read(bytes, preview) {
            Ok(image) => return Ok(image),
            Err(error) => last = format!("带的预览图解不开：{error}"),
        }
    }
    Err(last)
}

/// 去掉拼块，再把先用的排前面：够大的里面最小的一张（省时间），都不够大时最大的一张。
pub(crate) fn ranked(mut previews: Vec<Preview>, max_edge: u32) -> Vec<Preview> {
    // 有损 DNG 的主图是一块块同样大小的 JPEG，单独一块不是整张画面。
    let sizes = previews.clone();
    previews.retain(|preview| {
        let same =
            |other: &&Preview| (other.width, other.height) == (preview.width, preview.height);
        sizes.iter().filter(same).count() < 3
    });
    previews.sort_by_key(|preview| {
        let edge = preview.edge();
        if edge >= max_edge {
            (false, edge)
        } else {
            (true, u32::MAX - edge)
        }
    });
    previews
}

/// 解一张预览图并摆正。预览图自己带方向时听它的，没有时听 RAW 文件的。
fn read(bytes: &[u8], preview: Preview) -> Result<DynamicImage, String> {
    let read = || -> image::ImageResult<DynamicImage> {
        let reader = ImageReader::with_format(
            Cursor::new(&bytes[preview.start..]),
            image::ImageFormat::Jpeg,
        );
        let mut decoder = reader.into_decoder()?;
        let own = decoder
            .exif_metadata()
            .ok()
            .flatten()
            .and_then(|exif| tiff_orientation(&exif));
        image::Limits::default().reserve(decoder.total_bytes())?;
        let mut image = DynamicImage::from_decoder(decoder)?;
        let turn = own.or_else(|| container_orientation(bytes));
        if let Some(orientation) = turn.and_then(Orientation::from_exif) {
            image.apply_orientation(orientation);
        }
        Ok(image)
    };
    read().map_err(|error| error.to_string())
}

/// 找出文件里所有普通（非无损）的 JPEG。
///
/// 每个 `FF D8 FF` 都当成可能的开头，按段走到帧头读出宽高，再走到扫描开头为止，中间有一处不合规就不算。
/// 传感器数据常常也是 JPEG，但用的是无损编码（SOF3），在这里跳过。
pub(crate) fn previews(bytes: &[u8]) -> Vec<Preview> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(next) = find(&bytes[at..], &[0xFF, 0xD8, 0xFF]) {
        let start = at + next;
        if let Some((width, height)) = jpeg_size(&bytes[start..]) {
            found.push(Preview {
                start,
                width,
                height,
            });
        }
        at = start + 2;
    }
    found
}

/// `needle` 在 `data` 里第一次出现的位置。先按首字节跳，几十兆的文件也很快。
fn find(data: &[u8], needle: &[u8; 3]) -> Option<usize> {
    let mut at = 0;
    loop {
        at += data.get(at..)?.iter().position(|byte| *byte == needle[0])?;
        if data[at..].starts_with(needle) {
            return Some(at);
        }
        at += 1;
    }
}

/// 从 JPEG 开头走到扫描数据，交回帧头里的宽高。
fn jpeg_size(data: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2;
    let mut size = None;
    // 正常的 JPEG 在扫描以前只有十几段。
    for _ in 0..256 {
        if *data.get(at)? != 0xFF {
            return None;
        }
        let marker = *data.get(at + 1)?;
        let length = usize::from(number16(data, at + 2, true)?);
        if length < 2 {
            return None;
        }
        match marker {
            // 段与段之间可以垫 FF。
            0xFF => {
                at += 1;
                continue;
            }
            // 基线、扩展和渐进式。宽高在精度后面，先高后宽。
            0xC0..=0xC2 => {
                if *data.get(at + 4)? != 8 {
                    return None;
                }
                let height = u32::from(number16(data, at + 5, true)?);
                let width = u32::from(number16(data, at + 7, true)?);
                size = (width > 0 && height > 0).then_some((width, height));
            }
            0xDA => return size,
            // 量化表、哈夫曼表、重启间隔、应用段和注释。
            0xC4 | 0xDB | 0xDD | 0xE0..=0xEF | 0xFE => {}
            _ => return None,
        }
        at += 2 + length;
    }
    None
}

/// RAW 文件自己写的拍摄方向：多数 RAW 整个就是 TIFF；CR3 把同样的内容放在 `CMT1` 盒子里。
fn container_orientation(bytes: &[u8]) -> Option<u8> {
    tiff_orientation(bytes).or_else(|| {
        // CMT1 在文件开头的 moov 里，不用往后找。
        let head = &bytes[..bytes.len().min(1024 * 1024)];
        let at = head.windows(4).position(|name| name == b"CMT1")?;
        tiff_orientation(&bytes[at + 4..])
    })
}

/// 从 TIFF 的第一个目录读方向（标签 0x0112）。
///
/// 开头两字节是字节序，再两字节本来固定是 42，奥林巴斯和松下写的是别的数，所以不核对；接着是目录的位置。目录先是
/// 条数，每条 12 字节：标签、类型、个数、值。
pub(crate) fn tiff_orientation(data: &[u8]) -> Option<u8> {
    let big = match data.get(..2)? {
        b"MM" => true,
        b"II" => false,
        _ => return None,
    };
    let four = *data.get(4..)?.first_chunk::<4>()?;
    let directory = if big {
        u32::from_be_bytes(four)
    } else {
        u32::from_le_bytes(four)
    } as usize;
    let count = usize::from(number16(data, directory, big)?);
    (0..count)
        .map(|index| directory + 2 + index * 12)
        .find(|entry| number16(data, *entry, big) == Some(0x0112))
        .and_then(|entry| u8::try_from(number16(data, entry + 8, big)?).ok())
        .filter(|value| (1..=8).contains(value))
}

fn number16(data: &[u8], at: usize, big: bool) -> Option<u16> {
    let two = *data.get(at..)?.first_chunk::<2>()?;
    Some(if big {
        u16::from_be_bytes(two)
    } else {
        u16::from_le_bytes(two)
    })
}
