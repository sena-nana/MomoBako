//! 动态 WebP 的一帧：把它的图像数据装成一张单独的 WebP 再解。
//!
//! `image` 自带的动画合成不清理放完的帧，局部帧也会错位，所以只用它解单张。画面多大写在两处：帧表里和图像数据
//! 自己的开头。解码库按后一处分配内存，所以先核对，再带着上限解。

use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom};

use image::{ImageFormat, ImageReader, Limits, RgbaImage};
use momobako_motion::Frame;

use super::MAX_DECODER_BYTES;

/// 解 `frame` 这一帧。`canvas` 是画布的宽高。
pub(super) fn webp_frame(
    reader: &mut BufReader<File>,
    frame: &Frame,
    canvas: (u32, u32),
) -> Result<RgbaImage, String> {
    let inside =
        |at: u32, side: u32, whole: u32| at.checked_add(side).is_some_and(|end| end <= whole);
    if !inside(frame.x, frame.width, canvas.0) || !inside(frame.y, frame.height, canvas.1) {
        return Err("这一帧超出了画布".into());
    }
    let length = usize::try_from(frame.data.end - frame.data.start)
        .ok()
        .filter(|length| *length <= MAX_DECODER_BYTES)
        .ok_or("这一帧的数据太大")?;
    let mut data = vec![0; length];
    reader
        .seek(SeekFrom::Start(frame.data.start))
        .and_then(|_| reader.read_exact(&mut data))
        .map_err(|error| error.to_string())?;
    let (width, height) = coded_size(&data).ok_or("这一帧的图像数据认不出来")?;
    if (width, height) != (frame.width, frame.height) {
        return Err(format!(
            "这一帧写的是 {} × {}，图像数据是 {width} × {height}",
            frame.width, frame.height
        ));
    }
    let mut body = b"WEBP".to_vec();
    // 透明度单独存的，前面要有写明带透明的头。
    if data.starts_with(b"ALPH") {
        body.extend(b"VP8X\x0A\0\0\0\x10\0\0\0");
        for side in [frame.width, frame.height] {
            body.extend(&(side - 1).to_le_bytes()[..3]);
        }
    }
    body.extend(data);
    let mut file = b"RIFF".to_vec();
    let size = u32::try_from(body.len()).map_err(|error| error.to_string())?;
    file.extend(size.to_le_bytes());
    file.extend(body);
    let mut limits = Limits::no_limits();
    limits.max_image_width = Some(width);
    limits.max_image_height = Some(height);
    limits.max_alloc = Some(MAX_DECODER_BYTES as u64);
    let mut reader = ImageReader::with_format(Cursor::new(file), ImageFormat::WebP);
    reader.limits(limits);
    reader
        .decode()
        .map(|image| image.into_rgba8())
        .map_err(|error| error.to_string())
}

/// 图像数据自己写的宽高。前面可以有别的块（透明度），照块的长度跳过去找。
///
/// 有损的 `VP8 `：3 字节帧头、3 字节起始码，再是两个 14 位的边长。无损的 `VP8L`：1 字节标记，再是两个各减了
/// 1 的 14 位边长，挨着存。
fn coded_size(data: &[u8]) -> Option<(u32, u32)> {
    let mut rest = data;
    loop {
        let length = u32::from_le_bytes(rest.get(4..8)?.try_into().ok()?) as usize;
        let body = &rest[8..];
        match &rest[..4] {
            b"VP8 " => {
                let head = body
                    .get(..10)
                    .filter(|head| head[3..6] == [0x9D, 1, 0x2A])?;
                let side =
                    |at: usize| u32::from(u16::from_le_bytes([head[at], head[at + 1]]) & 0x3FFF);
                return Some((side(6), side(8)));
            }
            b"VP8L" => {
                let head = body.get(..5).filter(|head| head[0] == 0x2F)?;
                let bits = u32::from_le_bytes([head[1], head[2], head[3], head[4]]);
                return Some(((bits & 0x3FFF) + 1, (bits >> 14 & 0x3FFF) + 1));
            }
            _ => rest = body.get(length.checked_add(length % 2)?..)?,
        }
    }
}
