//! 图片解码：缩略图、主色和预览共用这一处，能解的格式也只在这里列。
//!
//! 位图交给 `image`；SVG 的画法由宿主启动时用
//! [`set_svg_rasterizer`] 交进来（桌面端用界面同一份 resvg 和字体）。格式一律按内容认，扩展名不对也能解。

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek};
use std::path::Path;
use std::sync::OnceLock;

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageReader};

mod animation;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use animation::samples;
pub(crate) use animation::shrink;
pub use animation::{AnimationFrame, AnimationInfo, FileFrames, FrameReader, FrameStep};

/// 宿主自己能解码的图片扩展名（小写）。别的（HEIC、AVIF、相机 RAW）交给解码插件，见 `mutsuki_host` 的
/// `image_decoder`。
pub const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "apng", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff", "ico", "svg",
];

/// 认格式要看的开头字节数。SVG 前面可以有声明、注释和 DOCTYPE，所以看得长一点。
const HEAD: usize = 4096;
/// 整个读进内存再解的格式（ICO、SVG）最多这么大。
const MAX_WHOLE_FILE: u64 = 256 * 1024 * 1024;
/// 透明图的底色：内容偏深时垫浅色，偏浅时垫深色，在深浅两种主题下都看得见。
const LIGHT_BACKDROP: u8 = 0xF4;
const DARK_BACKDROP: u8 = 0x2A;
/// 不透明部分的平均亮度超过它就算偏浅。
const BRIGHT_CONTENT: u64 = 176;

/// 把 SVG 画成图，最长边不超过给定值；比它小的放大到这个尺寸。
pub type SvgRasterizer = fn(&[u8], u32) -> Result<DynamicImage, String>;

static SVG_RASTERIZER: OnceLock<SvgRasterizer> = OnceLock::new();

/// 宿主启动时交进 SVG 的画法。进程里只认第一次。
pub fn set_svg_rasterizer(rasterizer: SvgRasterizer) {
    let _ = SVG_RASTERIZER.set(rasterizer);
}

/// 扩展名（大小写都行）是不是能解码的图片。
pub fn is_image_extension(extension: &str) -> bool {
    IMAGE_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
}

/// 内容像 SVG：去掉 UTF-8 BOM 和前导空白后以 `<` 开头，开头 4 KiB 里有 `<svg`。
pub fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(HEAD)];
    let head = head.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(head);
    let text = String::from_utf8_lossy(head);
    let text = text.trim_start();
    text.starts_with('<') && text.contains("<svg")
}

/// 解码内存里的位图并摆正。不含 SVG：它没有固定的像素尺寸，由调用方决定画多大。
pub fn decode_bytes(bytes: &[u8]) -> Result<DynamicImage, String> {
    guarded(|| {
        let bytes = icon_png(bytes).unwrap_or(bytes);
        let reader = ImageReader::new(std::io::Cursor::new(bytes));
        decode_raster(reader, image::Limits::default())
            .map(|picture| picture.image)
            .map_err(|error| error.to_string())
    })
}

/// 图标里最大的那张是 PNG 时取出它。`image` 只收 32 位的，别的位深会整个报错；没有 PNG 时交回 `None`，
/// 照常由 `image` 解。
///
/// 文件开头 6 字节里最后两个是张数，后面每张 16 字节：第 1 字节是宽（0 当 256），最后 8 字节是数据的长度和位置。
fn icon_png(bytes: &[u8]) -> Option<&[u8]> {
    if !bytes.starts_with(&[0, 0, 1, 0]) {
        return None;
    }
    let count = usize::from(u16::from_le_bytes(bytes.get(4..6)?.try_into().ok()?));
    let largest = bytes
        .get(6..6 + count * 16)?
        .chunks_exact(16)
        .max_by_key(|entry| {
            (
                entry[0].wrapping_sub(1),
                u16::from_le_bytes([entry[6], entry[7]]),
            )
        })?;
    let number = |at: usize| {
        let four = largest.get(at..at + 4)?.try_into().ok()?;
        usize::try_from(u32::from_le_bytes(four)).ok()
    };
    let (length, start) = (number(8)?, number(12)?);
    let data = bytes.get(start..start.checked_add(length)?)?;
    data.starts_with(b"\x89PNG").then_some(data)
}

/// 解码库遇到写坏的文件可能直接 panic，当成解不开：同步会逐张取主色，不能让一张坏图中断整次同步。
///
/// 只接得住 Rust 接口里的 panic。隔着 C 接口的解码库（例如 rav1d）panic 会直接结束进程，不能接在这里，要放进解码插件。
fn guarded<T>(decode: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(decode))
        .unwrap_or_else(|_| Err("图片内容异常，解码中断".to_string()))
}

/// 解码一个图片文件并摆正。SVG 画到最长边 `svg_edge`。
pub fn decode_file(path: &Path, svg_edge: u32) -> Result<DynamicImage, String> {
    let limits = image::Limits::default();
    guarded(|| open_and_decode(path, svg_edge, limits)).map(|picture| picture.image)
}

/// 摆正的图和它带的色彩配置。
pub struct Picture {
    pub image: DynamicImage,
    pub icc_profile: Option<Vec<u8>>,
}

/// 照原来的大小解码，给导出用：上限放到 `max_alloc` 字节，色彩配置一起交回。
pub fn decode_original(path: &Path, svg_edge: u32, max_alloc: u64) -> Result<Picture, String> {
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(max_alloc);
    guarded(|| open_and_decode(path, svg_edge, limits))
}

fn open_and_decode(path: &Path, svg_edge: u32, limits: image::Limits) -> Result<Picture, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let size = file.metadata().map_err(|error| error.to_string())?.len();
    let mut reader = BufReader::with_capacity(HEAD, file);
    let head = reader.fill_buf().map_err(|error| error.to_string())?;
    let svg = looks_like_svg(head);
    if !svg && !head.starts_with(&[0, 0, 1, 0]) {
        return decode_raster(ImageReader::new(reader), limits).map_err(|error| error.to_string());
    }
    if size > MAX_WHOLE_FILE {
        return Err(format!("文件太大：{size} 字节"));
    }
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    let image = if svg {
        let rasterize = SVG_RASTERIZER
            .get()
            .ok_or_else(|| "宿主没有提供 SVG 的画法".to_string())?;
        rasterize(&bytes, svg_edge)?
    } else {
        decode_bytes(&bytes)?
    };
    Ok(Picture {
        image,
        icc_profile: None,
    })
}

/// 用 `image` 解码并按 EXIF 方向摆正。照片的方向写在 EXIF 里，直接解码会横躺或倒置；EXIF 读不出时
/// 照原样，不让整张图失败。
fn decode_raster<R: BufRead + Seek>(
    mut reader: ImageReader<R>,
    mut limits: image::Limits,
) -> image::ImageResult<Picture> {
    reader.limits(limits.clone());
    let mut decoder = reader.with_guessed_format()?.into_decoder()?;
    let orientation = decoder.orientation().unwrap_or_else(|error| {
        crate::app_log!(
            "warn",
            "image",
            "orientationUnreadable",
            "图片的 EXIF 方向读不出，按原样显示。",
            serde_json::json!({ "error": error.to_string() })
        );
        Orientation::NoTransforms
    });
    // 坏的色彩配置不碍事，当成没有。
    let icc_profile = decoder.icc_profile().unwrap_or_default();
    // 和 `image::open` 一样先按上限预留解码缓冲，过大的图报上限错误，不硬分配。
    limits.reserve(decoder.total_bytes())?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(Picture { image, icc_profile })
}

/// 把透明图垫上底色，交回不透明的图；本来就没有透明通道的原样交回。
pub fn flatten(image: DynamicImage) -> DynamicImage {
    if !image.color().has_alpha() {
        return image;
    }
    let mut rgba = image.into_rgba8();
    lay_on_backdrop(&mut rgba);
    DynamicImage::ImageRgba8(rgba)
}

/// 给直通 alpha 的 RGBA 像素垫上底色，垫完全部不透明。
///
/// 缩略图存成 JPEG，直接丢掉透明通道会露出透明像素里藏着的颜色（多半是黑的），黑线条的图标整个变黑块；
/// 全屏看图固定是深底，同样看不见黑线条。
pub fn lay_on_backdrop(rgba: &mut [u8]) {
    Backdrop::of(rgba).unwrap_or_default().lay(rgba);
}

/// 垫在透明图底下的灰度。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Backdrop(u8);

impl Default for Backdrop {
    fn default() -> Self {
        Self(LIGHT_BACKDROP)
    }
}

impl Backdrop {
    /// 白底。导出成不带透明的格式时用。
    pub(crate) const WHITE: Self = Self(255);

    /// 按内容选：先算不透明部分的平均亮度，偏浅的垫深色，其余垫浅色。全透明时没有内容可看，为空。
    pub(crate) fn of(rgba: &[u8]) -> Option<Self> {
        let (mut light, mut weight) = (0_u64, 0_u64);
        for pixel in rgba.chunks_exact(4) {
            let [red, green, blue, alpha] = [pixel[0], pixel[1], pixel[2], pixel[3]].map(u64::from);
            light += (299 * red + 587 * green + 114 * blue) / 1000 * alpha;
            weight += alpha;
        }
        let bright = light.checked_div(weight)? > BRIGHT_CONTENT;
        Some(Self(if bright {
            DARK_BACKDROP
        } else {
            LIGHT_BACKDROP
        }))
    }

    pub(crate) fn lay(self, rgba: &mut [u8]) {
        for pixel in rgba.chunks_exact_mut(4).filter(|pixel| pixel[3] < 255) {
            let alpha = u32::from(pixel[3]);
            for channel in &mut pixel[..3] {
                let over = u32::from(*channel) * alpha + u32::from(self.0) * (255 - alpha);
                *channel = ((over + 127) / 255) as u8;
            }
            pixel[3] = 255;
        }
    }
}
