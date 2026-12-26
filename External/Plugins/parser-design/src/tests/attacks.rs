//! 坏文件和有意造出来的文件：只能报错，不能中断，也不能占太多内存。

use serde_json::json;

use super::builder::{deflate, LayerSpec, Psd};
use super::{call, draw, open, png, zip, Folder};
use crate::canvas::{paint, Deadline, View};
use crate::document::Rect;
use crate::images;

const SAMPLES: [(&str, &[u8]); 6] = [
    ("psd", include_bytes!("../../samples/boards.psd")),
    ("psd", include_bytes!("../../samples/z16.psd")),
    ("xcf", include_bytes!("../../samples/layers.xcf")),
    ("kra", include_bytes!("../../samples/layers.kra")),
    ("ora", include_bytes!("../../samples/layers.ora")),
    ("ai", include_bytes!("../../samples/three.ai")),
];

/// 解析里的 panic 虽然拦得住，也算错。
#[track_caller]
fn survives(name: &str, answer: Result<serde_json::Value, String>) -> bool {
    match answer {
        Ok(_) => true,
        Err(error) => {
            assert!(!error.contains("解析中断"), "{name} panicked");
            false
        }
    }
}

/// 打开，再把整张、第一个画板和每个图层都画一遍。
#[track_caller]
fn exercise(path: &std::path::Path, name: &str) {
    let opened = open(path);
    if !survives(name, opened.clone()) {
        return;
    }
    let document = opened.expect("opened");
    let mut wanted = vec![json!({}), json!({ "board": 0 })];
    for layer in document["layers"]
        .as_array()
        .expect("layers")
        .iter()
        .take(9)
    {
        wanted.push(json!({ "layer": layer["id"] }));
    }
    for mut what in wanted {
        what["maxEdge"] = json!(64);
        survives(name, draw(path, what).map(|(_, size)| size));
    }
}

#[test]
fn cut_and_scrambled_files_never_panic() {
    let folder = Folder::new("scrambled");
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    for (extension, bytes) in SAMPLES {
        for round in 0..48 {
            let mut bytes = bytes.to_vec();
            if round % 3 == 0 {
                bytes.truncate(random() % bytes.len());
            } else {
                // 前半段多半是头和目录，改这里才走得深。
                let within = if round % 2 == 0 { 2000 } else { bytes.len() };
                for _ in 0..1 + round % 5 {
                    let at = random() % within.min(bytes.len());
                    bytes[at] = random() as u8;
                }
            }
            let path = folder.put(&format!("a.{extension}"), bytes);
            exercise(&path, &format!("{extension} {round}"));
        }
    }
}

#[test]
fn wrong_contents_are_refused() {
    let folder = Folder::new("wrong");
    let extensions = [
        "psd",
        "psb",
        "ai",
        "eps",
        "sketch",
        "xd",
        "fig",
        "afdesign",
        "clip",
        "procreate",
        "kra",
        "ora",
        "xcf",
        "indd",
        "aep",
        "prproj",
    ];
    for extension in extensions {
        for bytes in [
            &b""[..],
            b"x",
            b"hello, this is not a design file at all, only words",
        ] {
            let path = folder.put(&format!("a.{extension}"), bytes);
            let error = open(&path).expect_err(extension);
            assert!(!error.contains("解析中断"), "{extension} panicked");
            assert!(draw(&path, json!({})).is_err());
        }
    }
    assert!(open(&folder.put("a.txt", "x")).is_err());
    assert!(open(&folder.0.join("没有.psd")).is_err());
    assert!(call("design.nothing", json!({})).is_err());
}

/// 写着很大、里面没有多少东西的文件，不能照着写的尺寸去要内存。
#[test]
fn claimed_sizes_are_not_trusted() {
    let folder = Folder::new("claims");
    let huge = Psd {
        width: 300_000,
        height: 300_000,
        compression: 1,
        planes: vec![Vec::new(); 3],
        ..Psd::default()
    };
    let path = folder.put("a.psd", huge.build());
    assert!(draw(&path, json!({})).is_err());
    let mut beyond = Psd::default().build();
    beyond[14..18].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(open(&folder.put("b.psd", beyond)).is_err());
    // 图层说自己有几十亿像素宽。
    let wide = Psd {
        resources: vec![(1057, vec![0, 0, 0, 1, 0])],
        layers: vec![LayerSpec {
            edges: [-1_000_000_000, -1_000_000_000, 1_000_000_000, 1_000_000_000],
            channels: vec![(0, vec![0, 0]), (1, vec![0, 0]), (2, vec![0, 0])],
            ..LayerSpec::default()
        }],
        ..Psd::default()
    };
    exercise(&folder.put("c.psd", wide.build()), "wide layer");
    // 压缩包里一个解开有几百兆的 JSON，不全读进来。
    let bomb = vec![b' '; 300 * 1024 * 1024];
    let bytes = zip(&[
        ("document.json", &bomb),
        ("previews/preview.png", &png(2, 2, |_, _| [0; 4])),
    ]);
    drop(bomb);
    assert!(open(&folder.put("d.sketch", bytes)).is_err());
}

/// 九千见方的图压着存，边解边缩，只占缩小后的内存。
#[test]
fn a_very_large_picture_is_shrunk_while_reading() {
    let folder = Folder::new("large");
    let side = 9_000_u32;
    let line = vec![128_u8; side as usize];
    let plane = deflate(&line.repeat(side as usize * 3));
    let mut bytes = Psd {
        width: side,
        height: side,
        planes: vec![Vec::new(); 3],
        ..Psd::default()
    }
    .build();
    let end = bytes.len() - 2;
    bytes.truncate(end);
    bytes.extend([0, 2]);
    bytes.extend(plane);
    let path = folder.put("a.psd", bytes);
    let (picture, size) = draw(&path, json!({ "maxEdge": 100 })).expect("drawn");
    assert_eq!(
        (picture.dimensions(), &size["width"]),
        ((100, 100), &json!(side))
    );
    assert_eq!(picture.get_pixel(99, 99).0, [128, 128, 128, 255]);
}

#[test]
fn drawing_stops_when_time_is_up() {
    let picture = png(200, 200, |_, _| [1, 2, 3, 255]);
    let place = Rect::new(0, 0, 200, 200);
    let mut rows = images::rows(&picture, 200).expect("rows");
    let view = View::fit(place, 100);
    assert!(paint(rows.as_mut(), place, &view, Deadline::passed()).is_err());
}
