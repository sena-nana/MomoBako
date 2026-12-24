//! 图片解码的测试：每种列出的格式都真的解得开，AVIF 的颜色、透明和旋转，透明图的底色。

use image::{DynamicImage, GenericImageView, ImageFormat, Rgba, RgbaImage};

use super::avif_layout::{primary_turns, Turn};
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
    assert!(is_image_extension("TIFF") && !is_image_extension("heic"));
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

/// 奇数宽高、带透明通道的 AVIF：色度按一半存时最后一列一行也有颜色，透明度读得回来。
#[test]
fn an_avif_keeps_its_transparency() {
    let mut image = sample(33, 17).into_rgba8();
    for (x, _, pixel) in image.enumerate_pixels_mut() {
        pixel.0[3] = if x < 16 { 255 } else { 0 };
    }
    let bytes = encode(&DynamicImage::ImageRgba8(image), ImageFormat::Avif);
    let decoded = decode_bytes(&bytes).expect("AVIF 能解");
    assert_eq!(decoded.dimensions(), (33, 17));
    assert!(decoded.get_pixel(4, 8).0[3] > 240);
    assert!(decoded.get_pixel(32, 16).0[3] < 15);
}

/// 截断和写坏的 AVIF 报错，不会崩。
#[test]
fn a_damaged_avif_reports_an_error() {
    let bytes = encode(&sample(32, 32), ImageFormat::Avif);
    for length in [16, bytes.len() / 2, bytes.len() - 20] {
        assert!(decode_bytes(&bytes[..length]).is_err(), "截到 {length}");
    }
    assert!(!super::avif::is_avif(b"\0\0"));
}

fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut bytes = (body.len() as u32 + 8).to_be_bytes().to_vec();
    bytes.extend(kind);
    bytes.extend(body);
    bytes
}

/// 旋转和镜像按主图用到的顺序交回，别的图用的不算；结构写坏时不越界。
#[test]
fn turns_follow_the_primary_item() {
    let ipco = [
        boxed(b"ispe", &[0; 12]),
        boxed(b"irot", &[3]),
        boxed(b"imir", &[1]),
        boxed(b"irot", &[2]),
    ]
    .concat();
    // 两项：1 号用第 4 个属性，7 号（主图）依次用第 1、3、2 个，最高位是「必须支持」。
    let ipma = [
        &[0, 0, 0, 0][..],
        &2_u32.to_be_bytes(),
        &[0, 1, 1, 0x84],
        &[0, 7, 3, 1, 0x83, 0x82],
    ]
    .concat();
    let iprp = [boxed(b"ipco", &ipco), boxed(b"ipma", &ipma)].concat();
    let meta = [
        vec![0; 4],
        boxed(b"pitm", &[0, 0, 0, 0, 0, 7]),
        boxed(b"iprp", &iprp),
    ]
    .concat();
    let file = [boxed(b"ftyp", b"avif\0\0\0\0"), boxed(b"meta", &meta)].concat();
    assert_eq!(
        primary_turns(&file),
        Some(vec![Turn::FlipHorizontal, Turn::Rotate(3)])
    );
    for length in 0..file.len() {
        let _ = primary_turns(&file[..length]);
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
