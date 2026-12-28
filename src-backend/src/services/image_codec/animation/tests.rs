//! 逐帧解码和合成：收场方式、透明、循环、坏文件和内存上限。

use std::path::PathBuf;

use super::samples::*;
use super::*;

/// 写成临时文件，用完就删。
struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str, bytes: &[u8]) -> Self {
        let path = std::env::temp_dir().join(format!("momobako-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        Self(path)
    }

    fn open(&self) -> FileFrames {
        FileFrames::open(&self.0, 8192).unwrap().expect("是动图")
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// 垫在底下的颜色：内容偏深，垫浅色。
const EMPTY: [u8; 4] = [0xF4, 0xF4, 0xF4, 255];

/// 每帧第一行的颜色。
fn first_rows(frames: &mut FileFrames) -> Vec<Vec<[u8; 4]>> {
    (0..frames.info().frames)
        .map(|index| {
            let frame = frames.read(index).unwrap();
            assert_eq!(frame.index, index);
            let row = 0..frame.image.width();
            row.map(|x| frame.image.get_pixel(x, 0).0).collect()
        })
        .collect()
}

/// 底是红的，绿块放完清掉，蓝块放完恢复成清掉以后的样子。
fn story(small_after: After) -> Vec<Patch> {
    vec![
        Patch::filled((0, 0), (4, 2), RED, After::Keep),
        Patch::filled((0, 0), (2, 2), GREEN, After::Clear),
        Patch::filled((2, 0), (2, 2), BLUE, small_after),
        Patch::filled((0, 0), (2, 2), CLEAR, After::Keep),
    ]
}

#[test]
fn every_way_of_ending_a_frame_is_composed() {
    let restored = [
        vec![RED; 4],
        vec![GREEN, GREEN, RED, RED],
        vec![EMPTY, EMPTY, BLUE, BLUE],
        vec![EMPTY, EMPTY, RED, RED],
    ];
    for (name, bytes) in [
        ("restore.gif", gif((4, 2), Some(0), &story(After::Restore))),
        (
            "restore.png",
            apng((4, 2), 0, false, &story(After::Restore)),
        ),
        ("hidden.png", apng((4, 2), 0, true, &story(After::Restore))),
    ] {
        let file = TempFile::new(name, &bytes);
        assert_eq!(first_rows(&mut file.open()), restored, "{name}");
    }
    // WebP 没有「恢复」，清掉以后右边也空了。文件里写的背景色不用。
    let file = TempFile::new("clear.webp", &webp((4, 2), 0, &story(After::Clear)));
    let mut cleared = restored.clone();
    cleared[3] = vec![EMPTY; 4];
    assert_eq!(first_rows(&mut file.open()), cleared);
}

#[test]
fn half_transparent_frames_blend_or_replace() {
    let frames = |over| {
        let half = Patch {
            over,
            ..Patch::filled((0, 0), (2, 2), [0, 0, 255, 128], After::Keep)
        };
        [Patch::filled((0, 0), (4, 2), RED, After::Keep), half]
    };
    for over in [true, false] {
        for (name, bytes) in [
            ("half.png", apng((4, 2), 0, false, &frames(over))),
            ("half.webp", webp((4, 2), 0, &frames(over))),
        ] {
            let file = TempFile::new(name, &bytes);
            let row = first_rows(&mut file.open()).remove(1);
            // 叠上去是红蓝各半；换掉时露出垫的底色。
            let mixed = if over {
                [127, 0, 128, 255]
            } else {
                [122, 122, 250, 255]
            };
            let near = |left: [u8; 4], right: [u8; 4]| {
                left.iter()
                    .zip(right)
                    .all(|(left, right)| left.abs_diff(right) <= 1)
            };
            assert!(near(row[0], mixed), "{name} {over} {:?}", row[0]);
            assert_eq!(row[3], RED);
        }
    }
}

#[test]
fn reading_back_starts_over_and_gives_the_same_picture() {
    let file = TempFile::new("back.gif", &gif((4, 2), Some(0), &story(After::Restore)));
    let mut frames = file.open();
    let last = frames.read(3).unwrap();
    let second = frames.read(1).unwrap();
    assert_eq!(second.image.get_pixel(0, 0).0, GREEN);
    assert_eq!(frames.read(3).unwrap(), last);
    assert!(frames.read(4).is_err());
}

#[test]
fn delays_loops_and_size_come_with_the_file() {
    let mut patches = story(After::Keep);
    patches[1].delay_ms = 0;
    let file = TempFile::new("info.gif", &gif((4, 2), Some(2), &patches));
    let frames = file.open();
    let info = frames.info();
    assert_eq!((info.frames, info.width, info.height), (4, 4, 2));
    assert_eq!(info.delays, [80, 100, 80, 80]);
    assert_eq!(info.plays, Some(3));

    let still = TempFile::new("still.gif", &gif((4, 2), None, &patches[..1]));
    assert!(FileFrames::open(&still.0, 100).unwrap().is_none());
    let text = TempFile::new("text.gif", b"GIF is what it says it is");
    assert!(FileFrames::open(&text.0, 100).unwrap().is_none());
}

#[test]
fn a_damaged_file_gives_the_frames_before_the_damage() {
    let whole = gif((4, 2), Some(0), &story(After::Keep));
    // 从第三帧的位置往后全断掉：画面开头还在，像素不全。
    let third = whole
        .windows(9)
        .enumerate()
        .filter(|(_, bytes)| *bytes == [0x2C, 2, 0, 0, 0, 2, 0, 2, 0])
        .map(|(at, _)| at)
        .next()
        .expect("第三帧");
    let mut bytes = whole;
    // 色表后面的数据说自己有很长，其实没有。
    bytes.truncate(third + 10);
    bytes.extend([0; 16]);
    let file = TempFile::new("cut.gif", &bytes);
    let mut frames = file.open();
    assert!(frames.read(1).is_ok());
    let count = frames.info().frames;
    assert!(count == 2 || frames.read(count - 1).is_err());
    // 出过错以后前面的还读得出来。
    assert_eq!(frames.read(0).unwrap().image.get_pixel(0, 0).0, RED);
}

#[test]
fn a_huge_canvas_is_not_played() {
    let small = |size| {
        let patch = Patch::filled((0, 0), (2, 2), RED, After::Keep);
        gif(size, None, &[patch.clone(), patch])
    };
    let huge = TempFile::new("huge.gif", &small((60_000, 60_000)));
    assert!(FileFrames::open(&huge.0, 100).unwrap().is_none());

    // 大图按要的尺寸缩小，画面仍是整张。
    let wide = TempFile::new("wide.gif", &small((400, 100)));
    let mut frames = FileFrames::open(&wide.0, 100).unwrap().unwrap();
    let image = frames.read(1).unwrap().image;
    assert_eq!(image.dimensions(), (100, 25));
    assert_eq!(frames.info().width, 400);
}

/// 隔行的局部帧比画布窄时，每一行都在自己的位置上。扩展名写成 `.apng` 一样认。
#[test]
fn a_narrow_interlaced_frame_is_not_scrambled() {
    let colors = [RED, GREEN, BLUE];
    let patch = Patch {
        pixels: (0..15).map(|at| colors[at % 3]).collect(),
        ..Patch::filled((4, 2), (3, 5), RED, After::Keep)
    };
    let base = Patch::filled((0, 0), (9, 8), [9, 9, 9, 255], After::Keep);
    let file = TempFile::new("adam7.apng", &interlaced_apng((9, 8), &[base, patch]));
    let image = file.open().read(1).unwrap().image;
    for (x, y, pixel) in image.enumerate_pixels() {
        let inside = (4..7).contains(&x) && (2..7).contains(&y);
        let wanted = if inside {
            colors[(x - 4) as usize]
        } else {
            [9, 9, 9, 255]
        };
        assert_eq!(pixel.0, wanted, "{x} {y}");
    }
}

/// 图像数据自己写的大小和帧表不一样、或者超出画布的 WebP 帧不解，免得按它分配内存。
#[test]
fn a_webp_frame_that_lies_about_its_size_is_refused() {
    let whole = webp((4, 2), 0, &story(After::Clear));
    let at = whole
        .windows(4)
        .enumerate()
        .filter(|(_, bytes)| *bytes == b"VP8L")
        .nth(1)
        .expect("第二帧")
        .0;
    // 标记后面 4 字节里是宽高，改成 16384 见方。
    let mut bytes = whole.clone();
    bytes[at + 9..at + 12].fill(0xFF);
    bytes[at + 12] |= 0x0F;
    let file = TempFile::new("lie.webp", &bytes);
    let mut frames = file.open();
    assert!(frames.read(0).is_ok());
    let error = frames.read(1).unwrap_err();
    assert!(error.contains("16384 × 16384"), "{error}");

    // 第二帧往右挪到画布外面。
    let mut bytes = whole;
    let head = at - 16;
    bytes[head] = 2;
    let file = TempFile::new("outside.webp", &bytes);
    assert!(file.open().read(1).unwrap_err().contains("超出了画布"));
}

/// 一步只解一帧，路过的只说走到了哪。
#[test]
fn one_step_reads_one_frame() {
    let file = TempFile::new("step.gif", &gif((4, 2), Some(0), &story(After::Restore)));
    let mut frames = file.open();
    for at in 1..=2 {
        assert!(matches!(frames.step(2), Ok(FrameStep::Passed(next)) if next == at));
    }
    assert!(matches!(frames.step(2), Ok(FrameStep::Ready(frame)) if frame.index == 2));
}
