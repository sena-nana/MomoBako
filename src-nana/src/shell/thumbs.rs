//! 文件缩略图的宽高比和解码，以及预览图片的解码。
//!
//! 图片加载后用原始宽高比，并夹到 0.55–2.4；各展示方式的卡片尺寸在 `shell/files_view/cards.rs`。
//! 位图的解码在后端 `image_codec`，和生成缩略图用同一份；HEIC、AVIF、相机 RAW 由解码插件解。SVG 交给 NanaUI 带着的 resvg
//! 光栅（`nana-svg-raster`）；预览图任一边超过宿主纹理上限时按比例缩小，不拒绝长条漫画和全景图。

use image::{DynamicImage, GenericImageView, RgbaImage};

use crate::backend::services::image_codec;

/// 宽高比夹到 0.55–2.4。
pub const ASPECT_MIN: f32 = 0.55;
pub const ASPECT_MAX: f32 = 2.4;

/// 宽高未知或无效时按正方形。否则夹到 0.55–2.4。
pub fn content_aspect(width: u32, height: u32) -> f32 {
    if width == 0 || height == 0 {
        return 1.0;
    }
    clamp_aspect(width as f32 / height as f32)
}

/// 不像话的比例按正方形，别的夹到 0.55–2.4。
pub fn clamp_aspect(ratio: f32) -> f32 {
    if !ratio.is_finite() || ratio <= 0.0 {
        1.0
    } else {
        ratio.clamp(ASPECT_MIN, ASPECT_MAX)
    }
}

/// 宿主纹理槽的前缀。
const SLOT_PREFIX: &str = "thumb:";

/// 宿主纹理槽。同一路径始终对应同一槽，方便重复挂载。
pub fn thumbnail_slot(path: &str) -> String {
    format!("{SLOT_PREFIX}{path}")
}

/// 槽对应的缩略图文件；不是缩略图槽或文件为空时为 `None`。
pub fn slot_file(slot: &str) -> Option<&str> {
    slot.strip_prefix(SLOT_PREFIX)
        .filter(|path| !path.is_empty())
}

/// 解码后的缩略图。布局用原始宽高，纹理用缩小后的像素。
#[derive(Clone, Debug)]
pub struct ThumbnailFrame {
    pub path: String,
    pub natural_width: u32,
    pub natural_height: u32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// 预览图的最长边上限，和宿主纹理的上限一样。超过时按比例缩到这以内。
pub(crate) const PREVIEW_MAX_EDGE: u32 = 8192;
/// SVG 光栅的最长边：小图标放大到预览框里不发糊，大画布缩下来，一张最多 16 MiB。
const SVG_EDGE: u32 = 2048;

/// 把预览图解码成 RGBA，透明的地方垫上和内容对得开的底色。按 EXIF 方向摆正；内容是 SVG 时交给 resvg 光栅；
/// 任一边超过 [`PREVIEW_MAX_EDGE`] 时按比例缩小。
pub fn decode_preview_pixels(bytes: &[u8]) -> Result<super::PreviewPixels, String> {
    let mut pixels = decode_transparent_pixels(bytes)?;
    image_codec::lay_on_backdrop(&mut pixels.rgba);
    Ok(pixels)
}

/// 预览图还没垫底色时的像素（直通 alpha）。
fn decode_transparent_pixels(bytes: &[u8]) -> Result<super::PreviewPixels, String> {
    if image_codec::looks_like_svg(bytes) {
        return rasterize_svg(bytes, SVG_EDGE);
    }
    let image =
        image_codec::decode_bytes(bytes).map_err(|error| format!("图片解码失败：{error}"))?;
    let original = image.dimensions();
    fit_texture(image, original)
}

/// 把解码插件交回的图变成预览像素，同样垫上底色。`original` 是缩小以前的宽高。
pub(crate) fn plugin_preview_pixels(
    image: DynamicImage,
    original: (u32, u32),
) -> Result<super::PreviewPixels, String> {
    let mut pixels = fit_texture(image, original)?;
    image_codec::lay_on_backdrop(&mut pixels.rgba);
    Ok(pixels)
}

/// 缩到宿主纹理放得下的大小。
pub(crate) fn fit_texture(
    mut image: DynamicImage,
    original: (u32, u32),
) -> Result<super::PreviewPixels, String> {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return Err(format!("图片尺寸不受支持：{width}x{height}"));
    }
    if width > PREVIEW_MAX_EDGE || height > PREVIEW_MAX_EDGE {
        eprintln!("Nana 预览图 {width}x{height} 超过宿主纹理上限，缩到 {PREVIEW_MAX_EDGE} 以内");
        image = image.thumbnail(PREVIEW_MAX_EDGE, PREVIEW_MAX_EDGE);
    }
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    Ok(super::PreviewPixels {
        natural: ((width, height) != original).then_some(original),
        width,
        height,
        rgba: rgba.into_raw(),
    })
}

/// 后端生成缩略图用的 SVG 画法，启动时交给 [`image_codec::set_svg_rasterizer`]。
pub(crate) fn rasterize_svg_for_thumbnail(bytes: &[u8], edge: u32) -> Result<DynamicImage, String> {
    let pixels = rasterize_svg(bytes, edge)?;
    RgbaImage::from_raw(pixels.width, pixels.height, pixels.rgba)
        .map(DynamicImage::ImageRgba8)
        .ok_or_else(|| "SVG 画面尺寸对不上".to_string())
}

/// 用 resvg 把 SVG 画成直通 alpha 的 RGBA，文字用界面自带的 Noto Sans SC。
///
/// 算法：先按文档尺寸画（最长边超过 `edge` 时缩到它以内）；文档比它小时按原比例拉到最长边正好是
/// `edge` 重画一次。拉伸的画法交回预乘的像素，还原成直通 alpha，和别的图片一样由上传那一步再预乘。
fn rasterize_svg(bytes: &[u8], edge: u32) -> Result<super::PreviewPixels, String> {
    let fonts = nana_svg_raster::SvgFonts {
        faces: vec![std::sync::Arc::new(nana_ui_core::fonts::UI_FONT_REGULAR)],
        sans_serif: Some(nana_ui_core::fonts::UI_FONT_FAMILY.into()),
        ..Default::default()
    };
    let font = Some(&fonts);
    let Some(document) = nana_svg_raster::rasterize_document_capped_with_fonts(bytes, edge, font)
    else {
        eprintln!("Nana SVG 解析或绘制失败");
        return Err("SVG 解析或绘制失败".into());
    };
    let longest = document.width.max(document.height).max(1);
    let enlarged = (longest < edge)
        .then(|| std::str::from_utf8(bytes).ok())
        .flatten()
        .and_then(|markup| {
            let scale = edge as f32 / longest as f32;
            let width = ((document.width as f32 * scale).round() as u32).clamp(1, edge);
            let height = ((document.height as f32 * scale).round() as u32).clamp(1, edge);
            nana_svg_raster::rasterize_stretch(markup, width, height, font, edge)
        });
    let pixels = match enlarged {
        Some(raster) => {
            let mut rgba = raster.rgba.to_vec();
            unpremultiply(&mut rgba);
            super::PreviewPixels {
                natural: Some((document.width, document.height)),
                width: raster.width,
                height: raster.height,
                rgba,
            }
        }
        None => super::PreviewPixels {
            natural: None,
            width: document.width,
            height: document.height,
            rgba: document.rgba.to_vec(),
        },
    };
    Ok(pixels)
}

/// 预乘的 RGBA 还原成直通 alpha。全透明的像素留成 0。
fn unpremultiply(rgba: &mut [u8]) {
    for pixel in rgba.chunks_exact_mut(4) {
        let alpha = u16::from(pixel[3]);
        if alpha == 0 || alpha == 255 {
            continue;
        }
        for channel in &mut pixel[..3] {
            *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
        }
    }
}

/// 读取缩略图文件。原始尺寸（摆正以后）用于宽高比，上传前缩到 480 边以内。
pub fn decode_thumbnail_file(path: &str) -> Result<ThumbnailFrame, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("读取缩略图失败：{error}"))?;
    if bytes.len() > 20 * 1024 * 1024 {
        return Err(format!("缩略图过大：{} 字节", bytes.len()));
    }
    let image =
        image_codec::decode_bytes(&bytes).map_err(|error| format!("缩略图解码失败：{error}"))?;
    let (natural_width, natural_height) = image.dimensions();
    if natural_width == 0 || natural_height == 0 {
        return Err("缩略图尺寸为空".into());
    }
    let scaled = image.thumbnail(480, 480);
    let rgba = scaled.to_rgba8();
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return Err("缩略图缩放后尺寸为空".into());
    }
    Ok(ThumbnailFrame {
        path: path.to_string(),
        natural_width,
        natural_height,
        width,
        height,
        rgba: rgba.into_raw(),
    })
}

#[cfg(test)]
mod tests;
