//! 认格式、解各种格式和挑预览图。解码本身在测试进程里跑，只用写得好的文件；坏文件在 `tests/worker.rs`
//! 里经工作进程解。

use image::{DynamicImage, GenericImageView, ImageFormat, Rgb, RgbImage, Rgba};

use super::avif_layout::{primary_turns, Turn};
use super::formats::{decode, detect, Format};
use super::raw::{previews, ranked, tiff_orientation, Preview};
use super::worker::{decode_one, DecodeRequest};

const HEIC: &[u8] = include_bytes!("tests/fixtures/plain.heic");
const CLEAR_HEIC: &[u8] = include_bytes!("tests/fixtures/clear.heic");
const CLEAR_AVIF: &[u8] = include_bytes!("tests/fixtures/clear.avif");

const RED: [u8; 3] = [220, 30, 30];
const BLUE: [u8; 3] = [30, 30, 220];

fn near(pixel: Rgba<u8>, color: [u8; 3]) -> bool {
    pixel.0[..3]
        .iter()
        .zip(color)
        .all(|(left, right)| left.abs_diff(right) < 26)
}

/// 左红右蓝的 JPEG。
fn jpeg(width: u32, height: u32) -> Vec<u8> {
    let image = DynamicImage::ImageRgb8(RgbImage::from_fn(width, height, |x, _| {
        Rgb(if x < width / 2 { RED } else { BLUE })
    }));
    let mut bytes = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut bytes), ImageFormat::Jpeg)
        .expect("编码样图");
    bytes
}

/// 小端 TIFF 头，目录里只有方向一条。
fn tiff(orientation: u8) -> Vec<u8> {
    let mut bytes = b"II*\0\x08\0\0\0\x01\0".to_vec();
    bytes.extend([0x12, 0x01, 3, 0, 1, 0, 0, 0, orientation, 0, 0, 0]);
    bytes.extend([0; 4]);
    bytes
}

/// 像一个 RAW：TIFF 头、一段夹着假 JPEG 开头的传感器数据，再是几张预览图。
fn raw_file(orientation: u8, sizes: &[(u32, u32)]) -> Vec<u8> {
    let mut bytes = tiff(orientation);
    bytes.extend([0x11, 0xFF, 0xD8, 0xFF, 0x00, 0x42, 0xFF, 0xD8, 0xFF]);
    // 无损 JPEG（SOF3）的传感器数据，不是预览图。
    bytes.extend([
        0xFF, 0xD8, 0xFF, 0xC3, 0, 11, 14, 0x10, 0, 0x10, 0, 1, 1, 0x11, 0,
    ]);
    for (width, height) in sizes {
        bytes.extend(jpeg(*width, *height));
        bytes.extend([0x55; 33]);
    }
    bytes
}

#[test]
fn formats_are_told_apart_by_content() {
    assert_eq!(detect(HEIC), Format::Heic);
    assert_eq!(detect(CLEAR_AVIF), Format::Avif);
    assert_eq!(detect(&jpeg(8, 8)), Format::Plain);
    assert_eq!(detect(&raw_file(1, &[(8, 8)])), Format::Raw);
    assert_eq!(detect(b"\0\0\0\x18ftypcrx \0\0\0\x01crx isom"), Format::Raw);
    assert_eq!(detect(b""), Format::Raw);
}

/// 把位深属性（`pixi`）换成「逆时针转 270 度」（`irot` 3），手机竖拍的照片就是这么写的。
fn turned_heic() -> Vec<u8> {
    let mut bytes = HEIC.to_vec();
    let at = bytes
        .windows(4)
        .position(|name| name == b"pixi")
        .expect("样图有 pixi");
    bytes[at..at + 5].copy_from_slice(b"irot\x03");
    // 样图先列位深、后列裁切；旋转要放在裁切以后。
    let uses = bytes
        .windows(5)
        .position(|list| list == [0x81, 2, 3, 5, 0x84])
        .expect("主图的属性列表");
    bytes[uses + 3..uses + 5].copy_from_slice(&[0x84, 0x85]);
    bytes
}

#[test]
fn a_heic_photo_decodes_and_stands_upright() {
    let image = decode(HEIC, 4096).expect("HEIC 能解");
    assert_eq!(image.dimensions(), (64, 48));
    assert!(near(image.get_pixel(8, 24), RED));
    assert!(near(image.get_pixel(56, 24), BLUE));
    // 顺时针转 90 度：左边的红到了上面。
    let turned = decode(&turned_heic(), 4096).expect("HEIC 能解");
    assert_eq!(turned.dimensions(), (48, 64));
    assert!(near(turned.get_pixel(24, 8), RED));
    assert!(near(turned.get_pixel(24, 56), BLUE));
}

#[test]
fn transparency_survives() {
    for (bytes, size) in [(CLEAR_HEIC, (34, 18)), (CLEAR_AVIF, (33, 17))] {
        let image = decode(bytes, 4096).expect("能解");
        assert_eq!(image.dimensions(), size);
        assert!(near(image.get_pixel(4, 8), RED));
        assert!(image.get_pixel(4, 8).0[3] > 240);
        assert!(image.get_pixel(size.0 - 1, size.1 - 1).0[3] < 15);
    }
}

/// 有的编码器把主品牌写成 mif1，avif 只列在兼容品牌里。
#[test]
fn an_avif_with_another_major_brand_decodes() {
    let mut bytes = CLEAR_AVIF.to_vec();
    bytes[8..12].copy_from_slice(b"mif1");
    assert_eq!(detect(&bytes), Format::Avif);
    assert_eq!(decode(&bytes, 4096).expect("能解").dimensions(), (33, 17));
}

#[test]
fn a_misnamed_jpeg_still_opens() {
    assert_eq!(decode(&jpeg(20, 10), 4096).unwrap().dimensions(), (20, 10));
}

#[test]
fn raw_files_show_the_embedded_preview_upright() {
    let bytes = raw_file(6, &[(16, 12), (320, 200), (160, 100)]);
    let sizes = previews(&bytes)
        .iter()
        .map(|preview| (preview.width, preview.height))
        .collect::<Vec<_>>();
    assert_eq!(sizes, [(16, 12), (320, 200), (160, 100)]);
    // 要 150 时 160 那张就够，不去解更大的；都不够大时给最大的。
    let small = decode(&bytes, 150).unwrap();
    assert_eq!(small.dimensions(), (100, 160));
    assert!(near(small.get_pixel(50, 10), RED));
    assert_eq!(decode(&bytes, 4096).unwrap().dimensions(), (200, 320));
    assert!(decode(&raw_file(1, &[]), 150).is_err());
}

/// 最合适的一张写坏了就换下一张。
#[test]
fn a_broken_preview_falls_back_to_another() {
    let mut bytes = raw_file(1, &[(64, 40), (160, 100)]);
    let best = previews(&bytes)[1].start;
    // 只留到扫描开头，后面的数据没有了。
    let scan = best
        + 2
        + bytes[best..]
            .windows(2)
            .position(|two| two == [0xFF, 0xDA])
            .unwrap();
    bytes.truncate(scan + 12);
    let image = decode(&bytes, 100).expect("还有一张能用");
    assert!(image.width() == 64 || image.width() == 160);
    assert!(decode(&bytes[..scan], 100).unwrap().width() == 64);
}

#[test]
fn previews_are_ranked_by_need() {
    let preview = |edge| Preview {
        start: 0,
        width: edge,
        height: 1,
    };
    let order = |edge| {
        // 四块 512 的是有损 DNG 的主图拼块，不能单独当预览。
        ranked(
            [160, 512, 6000, 512, 512, 1620, 512].map(preview).to_vec(),
            edge,
        )
        .iter()
        .map(|preview| preview.width)
        .collect::<Vec<_>>()
    };
    assert_eq!(order(320), [1620, 6000, 160]);
    assert_eq!(order(8192), [6000, 1620, 160]);
}

#[test]
fn orientation_reads_never_run_past_the_end() {
    let good = tiff(8);
    assert_eq!(tiff_orientation(&good), Some(8));
    assert_eq!(tiff_orientation(&tiff(9)), None);
    for length in 0..good.len() {
        let _ = tiff_orientation(&good[..length]);
    }
    let mut wild = good;
    wild[4..8].copy_from_slice(&[0xFF; 4]);
    assert_eq!(tiff_orientation(&wild), None);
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

/// 结果缩到要的大小，交回的宽高还是原图的。
#[test]
fn the_result_is_shrunk_but_reports_the_original_size() {
    let folder = std::env::temp_dir().join(format!("momobako-decoder-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let request = DecodeRequest {
        absolute_path: folder.join("照片.heic"),
        max_edge: 32,
        output_path: folder.join("out"),
    };
    std::fs::write(&request.absolute_path, HEIC).unwrap();
    let decoded = decode_one(&request).unwrap();
    assert_eq!((decoded.width, decoded.height), (64, 48));
    let shown = image::load_from_memory(&std::fs::read(&request.output_path).unwrap()).unwrap();
    assert_eq!(shown.dimensions(), (32, 24));
    std::fs::remove_dir_all(&folder).unwrap();
}
