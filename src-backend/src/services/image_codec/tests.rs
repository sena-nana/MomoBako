//! 图片解码的测试：每种列出的格式都真的解得开，坏图只报错，透明图的底色。

use image::{DynamicImage, GenericImageView, ImageFormat, Rgba, RgbaImage};

use super::*;

/// 左红右蓝。
fn sample(width: u32, height: u32) -> DynamicImage {
    DynamicImage::ImageRgba8(RgbaImage::from_fn(width, height, |x, _| {
        if x < width / 2 {
            Rgba([220, 30, 30, 255])
        } else {
            Rgba([30, 30, 220, 255])
        }
    }))
}

fn encode(image: &DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut bytes = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut bytes), format)
        .expect("编码样图");
    bytes
}

fn near(pixel: Rgba<u8>, color: [u8; 3]) -> bool {
    pixel.0[..3]
        .iter()
        .zip(color)
        .all(|(left, right)| left.abs_diff(right) < 26)
}

/// 列在 [`IMAGE_EXTENSIONS`] 里的位图格式一个不少，全都解得开，左红右蓝不变。
#[test]
fn every_listed_raster_format_decodes() {
    for extension in IMAGE_EXTENSIONS.iter().filter(|name| **name != "svg") {
        let format = ImageFormat::from_extension(extension).expect("认得的扩展名");
        let image = match format {
            ImageFormat::Jpeg => DynamicImage::ImageRgb8(sample(64, 48).into_rgb8()),
            _ => sample(64, 48),
        };
        let decoded = decode_bytes(&encode(&image, format))
            .unwrap_or_else(|error| panic!("{extension} 解不开：{error}"));
        assert_eq!(decoded.dimensions(), (64, 48), "{extension}");
        assert!(near(decoded.get_pixel(8, 24), [220, 30, 30]), "{extension}");
        assert!(
            near(decoded.get_pixel(56, 24), [30, 30, 220]),
            "{extension}"
        );
    }
    assert!(
        is_image_extension("TIFF") && !is_image_extension("heic") && !is_image_extension("avif")
    );
}

/// 图标里存的是不带透明通道的 PNG 也解得开，几张里取最大的。
#[test]
fn an_icon_with_a_plain_png_decodes() {
    let png = |size| {
        encode(
            &DynamicImage::ImageRgb8(sample(size, size).into_rgb8()),
            ImageFormat::Png,
        )
    };
    let (small, large) = (png(16), png(64));
    let mut bytes = vec![0, 0, 1, 0, 2, 0];
    let mut start = 6 + 2 * 16;
    for (size, data) in [(16, &small), (64, &large)] {
        bytes.extend([size, size, 0, 0, 1, 0, 24, 0]);
        bytes.extend((data.len() as u32).to_le_bytes());
        bytes.extend((start as u32).to_le_bytes());
        start += data.len();
    }
    bytes.extend(small);
    bytes.extend(large);
    let decoded = decode_bytes(&bytes).expect("图标能解");
    assert_eq!(decoded.dimensions(), (64, 64));
}

/// 截断和写坏的图报错，不会崩。
#[test]
fn damaged_pictures_report_an_error() {
    for extension in IMAGE_EXTENSIONS.iter().filter(|name| **name != "svg") {
        let format = ImageFormat::from_extension(extension).expect("认得的扩展名");
        let image = DynamicImage::ImageRgb8(sample(32, 32).into_rgb8());
        let image = match format {
            ImageFormat::Ico => sample(32, 32),
            _ => image,
        };
        let bytes = encode(&image, format);
        assert!(decode_bytes(&bytes[..20]).is_err(), "{extension}");
        for at in 0..bytes.len().min(400) {
            let mut damaged = bytes.clone();
            damaged[at] ^= 0xFF;
            let _ = decode_bytes(&damaged);
        }
    }
}

/// 透明像素里藏着黑色的黑图标：垫浅色以后图标看得见，不是一整块黑；白图标垫深色。
#[test]
fn transparent_images_get_a_backdrop_that_contrasts() {
    let icon = |color: u8| {
        DynamicImage::ImageRgba8(RgbaImage::from_fn(10, 10, |x, _| {
            Rgba([color, color, color, if x < 5 { 255 } else { 0 }])
        }))
    };
    for color in [0_u8, 255] {
        let flat = flatten(icon(color));
        assert!(flat.to_rgba8().pixels().all(|pixel| pixel.0[3] == 255));
        let (ink, ground) = (flat.get_pixel(1, 1).0[0], flat.get_pixel(8, 8).0[0]);
        assert_eq!(ink, color);
        assert!(ink.abs_diff(ground) > 150, "{color}: {ink} 对 {ground}");
    }
}
