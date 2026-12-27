//! 转格式和改大小。宿主自己写 PNG、JPEG、WebP 和 BMP，别的格式交给插件。
//!
//! 次序：解码并摆正 → 透明的垫白底（只有 JPEG 要）→ 缩小 → 色彩配置 → 编码。已经是要的格式和大小时一个字节也不动，
//! 不白掉一次画质。

use super::*;
use crate::services::image_codec::{self, Picture};
use crate::services::mutsuki_host::{
    decode_image_with_plugin, plugin_decodes, plugin_exporter, write_with_plugin,
};
use image::codecs::{bmp::BmpEncoder, jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder};
use image::{AnimationDecoder, DynamicImage, ImageEncoder, ImageFormat, ImageReader};
use std::io::{BufReader, BufWriter};
use std::sync::Arc;

const DEFAULT_QUALITY: u8 = 85;
/// 解一张图最多用这么多内存：两万三千像素见方的不透明图放得下。
const MAX_DECODED: u64 = 2 * 1024 * 1024 * 1024;
/// 矢量图没有像素尺寸，没说多大时画到这个长边。
const VECTOR_EDGE: u32 = 2048;
/// 让插件解原图时给的长边，等于不缩小。
const FULL_EDGE: u32 = 16_384;
/// 剪贴板里的画面长边最多这么大，再大的软件也多半收不下。
const CLIPBOARD_EDGE: u32 = 8192;

/// 转成什么。
pub(super) struct Converter {
    format: Option<Format>,
    max_edge: Option<u32>,
    quality: u8,
}

#[derive(Clone)]
enum Format {
    Host(HostFormat),
    Plugin(Arc<ExporterContribution>, ExportFormat),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HostFormat {
    Png,
    Jpeg,
    WebP,
    Bmp,
}

impl HostFormat {
    fn parse(id: &str) -> Option<Self> {
        Some(match id {
            "png" => Self::Png,
            "jpeg" => Self::Jpeg,
            "webp" => Self::WebP,
            "bmp" => Self::Bmp,
            _ => return None,
        })
    }

    fn of(format: ImageFormat) -> Option<Self> {
        Some(match format {
            ImageFormat::Png => Self::Png,
            ImageFormat::Jpeg => Self::Jpeg,
            ImageFormat::WebP => Self::WebP,
            ImageFormat::Bmp => Self::Bmp,
            _ => return None,
        })
    }

    fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::WebP => "WebP",
            Self::Bmp => "BMP",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::WebP => "webp",
            Self::Bmp => "bmp",
        }
    }

    /// 这种格式写得下的最大边长。
    fn longest(self) -> u32 {
        match self {
            Self::Jpeg => 65_535,
            Self::WebP => 16_383,
            Self::Png | Self::Bmp => u32::MAX,
        }
    }
}

/// 一个文件转完的结果。
pub(super) enum Converted {
    /// 照原样交出去，有话要说时带一句。
    AsIs(Option<String>),
    /// 写在给的临时文件里了，这是它的扩展名。
    Written(String, Option<String>),
}

impl Converter {
    /// 照要求来；什么都不用改时为空。
    pub(super) fn new(convert: Option<&TakeConvert>) -> Result<Option<Self>, String> {
        let Some(convert) = convert else {
            return Ok(None);
        };
        let format = match (convert.format.as_deref(), convert.plugin_id.as_deref()) {
            (None, _) => None,
            (Some(id), None) => Some(Format::Host(
                HostFormat::parse(id).ok_or_else(|| format!("不会写 {id} 格式"))?,
            )),
            (Some(id), Some(plugin_id)) => {
                let exporter = plugin_exporter(plugin_id)?;
                let format = exporter.formats.iter().find(|format| format.id == id);
                let format = format
                    .cloned()
                    .ok_or_else(|| format!("插件 {plugin_id} 不会写 {id} 格式"))?;
                Some(Format::Plugin(exporter, format))
            }
        };
        if convert.max_edge == Some(0) {
            return Err("长边不能是 0".to_string());
        }
        if format.is_none() && convert.max_edge.is_none() {
            return Ok(None);
        }
        Ok(Some(Self {
            format,
            max_edge: convert.max_edge,
            quality: convert.quality.unwrap_or(DEFAULT_QUALITY).clamp(1, 100),
        }))
    }

    /// 转一个文件，要写的话写到 `output`。`spare` 是交给插件以前的中间图。
    pub(super) fn apply(
        &self,
        file: &Path,
        extension: &str,
        output: &Path,
        spare: &Path,
    ) -> Result<Converted, String> {
        let picture = is_picture(extension);
        if let Some(Format::Plugin(exporter, format)) = &self.format {
            return self.write_by_plugin(exporter, format, file, extension, output, spare);
        }
        if !picture {
            return Ok(Converted::AsIs(Some(match &self.format {
                Some(format) => format!("不是图片，转不成 {}，照原样复制", format.label()),
                None => "不是图片，照原样复制".to_string(),
            })));
        }
        let own = own_format(file);
        let wanted = match (&self.format, own) {
            (Some(Format::Host(format)), _) => *format,
            (_, Some(own)) => own,
            _ => {
                return Ok(Converted::AsIs(Some(
                    "这种格式不能只改大小，照原样复制".to_string(),
                )))
            }
        };
        if own == Some(wanted) && self.fits(file) {
            return Ok(Converted::AsIs(None));
        }
        let (image, note) = self.draw(file, extension, wanted == HostFormat::Jpeg)?;
        write_host(image, wanted, self.quality, output)?;
        Ok(Converted::Written(wanted.extension().to_string(), note))
    }

    /// 交给插件写。宿主看得开、插件也收 PNG 的，先由宿主摆正、缩好。
    fn write_by_plugin(
        &self,
        exporter: &ExporterContribution,
        format: &ExportFormat,
        file: &Path,
        extension: &str,
        output: &Path,
        spare: &Path,
    ) -> Result<Converted, String> {
        let reads = |extension: &str| exporter.extensions.iter().any(|one| one == extension);
        if extension == format.extension && self.fits(file) {
            return Ok(Converted::AsIs(None));
        }
        let drawn = is_picture(extension) && reads("png");
        if !drawn && !reads(extension) {
            return Ok(Converted::AsIs(Some(format!(
                "转不成 {}，照原样复制",
                format.label
            ))));
        }
        let mut note = None;
        if drawn {
            let (image, said) = self.draw(file, extension, false)?;
            write_host(image, HostFormat::Png, self.quality, spare)?;
            note = said;
        }
        write_with_plugin(
            &format.plugin_id,
            exporter,
            &format.id,
            if drawn { spare } else { file },
            format.quality.then_some(self.quality),
            output,
        )?;
        Ok(Converted::Written(format.extension.clone(), note))
    }

    /// 长边已经不超过要的。读不出尺寸的交给解码去说原因。
    fn fits(&self, file: &Path) -> bool {
        self.max_edge.is_none_or(|edge| {
            image_size(file).is_some_and(|(width, height)| width.max(height) <= edge)
        })
    }

    /// 解出摆正、缩好的图，动图时带上一句说明。
    fn draw(
        &self,
        file: &Path,
        extension: &str,
        opaque: bool,
    ) -> Result<(Picture, Option<String>), String> {
        let mut picture = decode(file, extension, self.max_edge.unwrap_or(FULL_EDGE))?;
        if opaque {
            picture.image = over_white(picture.image);
        }
        if let Some(edge) = self.max_edge {
            picture.image = shrink(picture.image, edge);
        }
        let note = is_animated(file).then(|| "动图只取了第一帧".to_string());
        Ok((picture, note))
    }
}

impl Format {
    fn label(&self) -> &str {
        match self {
            Self::Host(format) => format.label(),
            Self::Plugin(_, format) => &format.label,
        }
    }
}

/// 宿主或者解码插件看得开。
pub(super) fn is_picture(extension: &str) -> bool {
    image_codec::is_image_extension(extension) || plugin_decodes(extension)
}

/// 给剪贴板的 PNG：标准色彩，不带别的。
pub(super) fn write_clipboard_picture(
    file: &Path,
    extension: &str,
    output: &Path,
) -> Result<(), String> {
    let mut picture = decode(file, extension, CLIPBOARD_EDGE)?;
    picture.image = shrink(picture.image, CLIPBOARD_EDGE);
    let image = to_srgb(picture);
    let picture = Picture {
        image,
        icc_profile: None,
    };
    write_host(picture, HostFormat::Png, DEFAULT_QUALITY, output)
}

fn decode(file: &Path, extension: &str, edge: u32) -> Result<Picture, String> {
    if image_codec::is_image_extension(extension) {
        let vector = if edge == FULL_EDGE { VECTOR_EDGE } else { edge };
        return image_codec::decode_original(file, vector, MAX_DECODED)
            .map_err(|error| format!("图片打不开：{error}"));
    }
    let decoded = decode_image_with_plugin(file, extension, edge)?;
    Ok(Picture {
        image: decoded.image,
        icc_profile: None,
    })
}

/// 按内容认，扩展名写错的也认得对。
fn own_format(file: &Path) -> Option<HostFormat> {
    let reader = ImageReader::open(file).ok()?.with_guessed_format().ok()?;
    HostFormat::of(reader.format()?)
}

fn image_size(file: &Path) -> Option<(u32, u32)> {
    let reader = ImageReader::open(file).ok()?.with_guessed_format().ok()?;
    reader.into_dimensions().ok()
}

fn is_animated(file: &Path) -> bool {
    let open = || File::open(file).map(BufReader::new).ok();
    let look = || -> Option<bool> {
        let reader = ImageReader::open(file).ok()?.with_guessed_format().ok()?;
        Some(match reader.format()? {
            ImageFormat::Gif => {
                let decoder = image::codecs::gif::GifDecoder::new(open()?).ok()?;
                decoder.into_frames().take(2).filter(Result::is_ok).count() > 1
            }
            ImageFormat::WebP => image::codecs::webp::WebPDecoder::new(open()?)
                .ok()?
                .has_animation(),
            ImageFormat::Png => image::codecs::png::PngDecoder::new(open()?)
                .ok()?
                .is_apng()
                .ok()?,
            _ => false,
        })
    };
    // 坏文件里解码库可能 panic；看不出来就当静图。
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(look))
        .ok()
        .flatten()
        .unwrap_or(false)
}

/// 透明的地方垫成白的。
fn over_white(image: DynamicImage) -> DynamicImage {
    if !image.color().has_alpha() {
        return image;
    }
    let mut rgba = image.into_rgba8();
    image_codec::Backdrop::WHITE.lay(&mut rgba);
    DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(rgba).into_rgb8())
}

/// 缩到长边不超过 `edge`，不放大。
///
/// 透明图先把颜色乘上不透明度再缩：不然全透明像素里藏着的颜色会渗进边缘，出现一圈黑边。
fn shrink(image: DynamicImage, edge: u32) -> DynamicImage {
    if image.width().max(image.height()) <= edge {
        return image;
    }
    let filter = image::imageops::FilterType::Lanczos3;
    if !image.color().has_alpha() {
        return image.resize(edge, edge, filter);
    }
    let deep = image.color().bytes_per_pixel() / image.color().channel_count() > 1;
    let mut rgba = image.into_rgba16();
    for pixel in rgba.pixels_mut() {
        let alpha = u64::from(pixel[3]);
        for channel in &mut pixel.0[..3] {
            *channel = (u64::from(*channel) * alpha / 65_535) as u16;
        }
    }
    let small = DynamicImage::ImageRgba16(rgba).resize(edge, edge, filter);
    let mut rgba = small.into_rgba16();
    for pixel in rgba.pixels_mut() {
        let alpha = u64::from(pixel[3]).max(1);
        for channel in &mut pixel.0[..3] {
            *channel = (u64::from(*channel) * 65_535 / alpha).min(65_535) as u16;
        }
    }
    let image = DynamicImage::ImageRgba16(rgba);
    match deep {
        true => image,
        false => DynamicImage::ImageRgba8(image.into_rgba8()),
    }
}

/// 色彩配置说的是哪种颜色，写在它的第 16 到 19 字节。CMYK 的 JPEG 解出来已经是 RGB，那份配置就不对了。
fn profile_fits(profile: &[u8], image: &DynamicImage) -> bool {
    let grey = image.color().channel_count() < 3;
    profile.get(16..20) == Some(if grey { b"GRAY" } else { b"RGB " })
}

/// 换算成标准色彩。没有配置、配置坏了的当它已经是。
fn to_srgb(picture: Picture) -> DynamicImage {
    use moxcms::{ColorProfile, Layout, TransformOptions};
    let Picture { image, icc_profile } = picture;
    let grey = image.color().channel_count() < 3;
    let Some(profile) = icc_profile.filter(|profile| !grey && profile_fits(profile, &image)) else {
        return image;
    };
    let mut rgba = image.into_rgba8();
    let changed = (|| -> Result<(), moxcms::CmsError> {
        let from = ColorProfile::new_from_slice(&profile)?;
        let transform = from.create_transform_8bit(
            Layout::Rgba,
            &ColorProfile::new_srgb(),
            Layout::Rgba,
            TransformOptions::default(),
        )?;
        let row = rgba.width() as usize * 4;
        let mut out = vec![0; row];
        for line in rgba.chunks_exact_mut(row) {
            transform.transform(line, &mut out)?;
            line.copy_from_slice(&out);
        }
        Ok(())
    })();
    if let Err(error) = changed {
        crate::app_log!(
            "warn",
            "take",
            "profileUnreadable",
            "图片的色彩配置读不懂，颜色照原样。",
            serde_json::json!({ "error": error.to_string() })
        );
    }
    let opaque = rgba.pixels().all(|pixel| pixel[3] == 255);
    let image = DynamicImage::ImageRgba8(rgba);
    match opaque {
        true => DynamicImage::ImageRgb8(image.into_rgb8()),
        false => image,
    }
}

/// 换成这种格式收的像素，带上还对得上的色彩配置，写进文件。
fn write_host(
    picture: Picture,
    format: HostFormat,
    quality: u8,
    output: &Path,
) -> Result<(), String> {
    use image::ColorType::{La16, La8, Rgb16, Rgb8, Rgba16, Rgba8, L16, L8};
    let edge = picture.image.width().max(picture.image.height());
    if edge > format.longest() {
        return Err(format!(
            "{} 最大 {} 像素，这张长边有 {edge}，请改小",
            format.label(),
            format.longest()
        ));
    }
    let Picture { image, icc_profile } = match format {
        // BMP 带不了色彩配置，先换算好。
        HostFormat::Bmp => Picture {
            image: to_srgb(picture),
            icc_profile: None,
        },
        _ => picture,
    };
    let alpha = image.color().has_alpha();
    let image = match (format, image.color()) {
        (HostFormat::Png, L8 | La8 | L16 | La16 | Rgb8 | Rgba8 | Rgb16 | Rgba16) => image,
        (HostFormat::Jpeg, L8 | L16) => DynamicImage::ImageLuma8(image.into_luma8()),
        (HostFormat::Jpeg, _) => DynamicImage::ImageRgb8(over_white(image).into_rgb8()),
        _ if alpha => DynamicImage::ImageRgba8(image.into_rgba8()),
        _ => DynamicImage::ImageRgb8(image.into_rgb8()),
    };
    let icc_profile = icc_profile.filter(|profile| profile_fits(profile, &image));
    let file = File::create(output).map_err(|error| format!("结果写不出来：{error}"))?;
    let mut writer = BufWriter::new(file);
    let written = match format {
        HostFormat::Png => encode(PngEncoder::new(&mut writer), icc_profile, &image),
        HostFormat::Jpeg => {
            let encoder = JpegEncoder::new_with_quality(&mut writer, quality);
            encode(encoder, icc_profile, &image)
        }
        HostFormat::WebP => encode(WebPEncoder::new_lossless(&mut writer), icc_profile, &image),
        HostFormat::Bmp => encode(BmpEncoder::new(&mut writer), None, &image),
    };
    written
        .map_err(|error| error.to_string())
        .and_then(|()| writer.flush().map_err(|error| error.to_string()))
        .map_err(|error| format!("结果写不出来：{error}"))
}

fn encode(
    mut encoder: impl ImageEncoder,
    icc_profile: Option<Vec<u8>>,
    image: &DynamicImage,
) -> image::ImageResult<()> {
    if let Some(profile) = icc_profile {
        if let Err(error) = encoder.set_icc_profile(profile) {
            crate::app_log!(
                "warn",
                "take",
                "profileDropped",
                "色彩配置写不进这种格式。",
                serde_json::json!({ "error": error.to_string() })
            );
        }
    }
    image.write_with_encoder(encoder)
}
