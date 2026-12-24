//! HEIC 解码：交给 `heic-decoder`（纯 Rust），它会按容器里的旋转、镜像和裁切摆正。
//!
//! 10 位的图降到 8 位，不做 HDR 色调映射，也不按 ICC 换算颜色，和宿主解 JPEG 时一样。

use image::{DynamicImage, RgbImage, RgbaImage};

/// 最多这么多像素。解码器每个样本占 4 字节，再大内存会吃紧；手机的 4800 万像素照片在这以内。
/// 按裁切以前的尺寸算。拼块比画布大得多的文件这里看不出来，由工作进程的内存上限兜底（[`crate::worker`]）。
const MAX_PIXELS: usize = 128 * 1024 * 1024;

pub(crate) fn decode(bytes: &[u8]) -> Result<DynamicImage, String> {
    let info = heic_decoder::probe(bytes).map_err(|error| error.to_string())?;
    if info.coded_width.saturating_mul(info.coded_height) > MAX_PIXELS {
        return Err(format!(
            "HEIC 尺寸过大：{}x{}",
            info.coded_width, info.coded_height
        ));
    }
    let decoded = heic_decoder::decode(bytes).map_err(|error| error.to_string())?;
    let size = |width: usize, height: usize| {
        Some((u32::try_from(width).ok()?, u32::try_from(height).ok()?))
    };
    let image = if decoded.alpha.is_some() {
        let mut rgba = decoded.to_rgba8().map_err(|error| error.to_string())?;
        if rgba.premultiplied {
            unpremultiply(&mut rgba.data);
        }
        size(rgba.width, rgba.height)
            .and_then(|(width, height)| RgbaImage::from_raw(width, height, rgba.data))
            .map(DynamicImage::ImageRgba8)
    } else {
        let rgb = decoded.to_rgb8().map_err(|error| error.to_string())?;
        size(rgb.width, rgb.height)
            .and_then(|(width, height)| RgbImage::from_raw(width, height, rgb.data))
            .map(DynamicImage::ImageRgb8)
    };
    image.ok_or_else(|| "HEIC 画面尺寸对不上".to_string())
}

/// 预乘的颜色除回透明度。
fn unpremultiply(rgba: &mut [u8]) {
    for pixel in rgba.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        if alpha == 0 || alpha == 255 {
            continue;
        }
        for channel in &mut pixel[..3] {
            *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
        }
    }
}
