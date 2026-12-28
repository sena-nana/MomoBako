//! PSD：压缩方式、位数、色彩模式、图层树、单画一层、画板和自己拼图。

use serde_json::json;

use super::builder::{packed, LayerSpec, Psd};
use super::{draw, layer, near, open, Folder};

/// 横着从 `from` 到 `to` 的渐变，每行一样。
fn ramp(from: u8, to: u8) -> Vec<u8> {
    let step = |x: usize| from as f32 + (to as f32 - from as f32) * x as f32 / 7.0;
    let line = (0..8).map(|x| step(x) as u8).collect::<Vec<_>>();
    line.repeat(8)
}

/// 8 位的值换成别的位数。
fn widen(plane: &[u8], depth: u16) -> Vec<u8> {
    let light = |value: u8| {
        let value = f32::from(value) / 255.0;
        if value <= 0.040_45 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    match depth {
        16 => plane.iter().flat_map(|value| [*value, *value]).collect(),
        32 => {
            let values = plane.iter().map(|value| light(*value).to_be_bytes());
            values.flatten().collect()
        }
        _ => plane.to_vec(),
    }
}

/// 每种压缩方式配每种位数，画出来都是同一张。
#[test]
fn every_packing_and_depth_gives_the_same_picture() {
    let folder = Folder::new("packing");
    let planes = [ramp(0, 250), ramp(200, 10), vec![90; 64]];
    for depth in [8, 16, 32] {
        for compression in 0..4 {
            let psd = Psd {
                depth,
                compression,
                planes: planes.iter().map(|plane| widen(plane, depth)).collect(),
                ..Psd::default()
            };
            let path = folder.put(&format!("{depth}-{compression}.psd"), psd.build());
            let (picture, size) = draw(&path, json!({})).expect("drawn");
            assert_eq!(size, json!({ "width": 8, "height": 8 }));
            for x in 0..8 {
                let at = x as usize;
                let wanted = [planes[0][at], planes[1][at], 90, 255];
                near(&picture, (x, 5), wanted);
            }
        }
    }
}

#[test]
fn every_color_mode_is_converted() {
    let folder = Folder::new("modes");
    let flat = |values: &[u8]| {
        values
            .iter()
            .map(|value| vec![*value; 64])
            .collect::<Vec<_>>()
    };
    // 索引色的颜色表先红后绿再蓝。
    let mut palette = vec![0; 768];
    (palette[7], palette[256 + 7], palette[512 + 7]) = (10, 200, 30);
    for (mode, planes, wanted, name) in [
        (1, flat(&[77]), [77, 77, 77], "灰度"),
        (2, flat(&[7]), [10, 200, 30], "索引"),
        // 存的是没有墨的多少：青全满，别的没有。
        (4, flat(&[0, 255, 255, 255]), [0, 255, 255], "CMYK"),
        (4, flat(&[255, 255, 255, 51]), [51, 51, 51], "CMYK"),
        (7, flat(&[255, 0, 255]), [255, 0, 255], "多通道"),
        (8, flat(&[140]), [140, 140, 140], "双色调"),
        // Lab 的 (53.2, 80, 67) 是红。
        (9, flat(&[138, 209, 198]), [255, 0, 0], "Lab"),
    ] {
        let psd = Psd {
            mode,
            planes,
            palette: if mode == 2 {
                palette.clone()
            } else {
                Vec::new()
            },
            compression: 1,
            ..Psd::default()
        };
        let path = folder.put("a.psd", psd.build());
        assert_eq!(open(&path).expect("opened")["colorMode"], name);
        let (picture, _) = draw(&path, json!({})).expect("drawn");
        let found = picture.get_pixel(3, 3).0;
        let close = found.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 6);
        assert!(close, "{name}: {found:?}");
    }
    // 位图里 1 是黑。
    let bitmap = Psd {
        mode: 0,
        depth: 1,
        planes: vec![vec![0b1111_0000; 8]],
        ..Psd::default()
    };
    let path = folder.put("b.psd", bitmap.build());
    let (picture, _) = draw(&path, json!({})).expect("drawn");
    near(&picture, (1, 1), [0, 0, 0, 255]);
    near(&picture, (6, 1), [255, 255, 255, 255]);
}

/// 半透明的合并图里掺着白，要还原；存着原色的不动。
#[test]
fn merged_transparency_is_taken_off_white() {
    let folder = Folder::new("matte");
    let flat = |values: [u8; 4]| values.map(|value| vec![value; 64]).to_vec();
    for (stored, wanted) in [
        ([227, 127, 127, 128], [199, 0, 0, 128]),
        ([200, 0, 0, 128], [200, 0, 0, 128]),
    ] {
        let psd = Psd {
            planes: flat(stored),
            transparent: true,
            layers: vec![LayerSpec::default()],
            ..Psd::default()
        };
        let path = folder.put("a.psd", psd.build());
        let (picture, _) = draw(&path, json!({})).expect("drawn");
        near(&picture, (4, 4), wanted);
    }
    // 没有说是透明度的第四个通道是选区，不管它。
    let psd = Psd {
        planes: flat([10, 20, 30, 0]),
        ..Psd::default()
    };
    let path = folder.put("b.psd", psd.build());
    let (picture, _) = draw(&path, json!({})).expect("drawn");
    near(&picture, (4, 4), [10, 20, 30, 255]);
}

/// psd-tools 写的文件：两个画板、中文名、文字、蒙版和链接。
#[test]
fn boards_layers_and_texts_are_listed() {
    let folder = Folder::new("boards");
    let path = folder.put("稿/a.psd", include_bytes!("../../samples/boards.psd"));
    let document = open(&path).expect("opened");
    assert_eq!(document["format"], "PSD");
    assert_eq!(
        (&document["width"], &document["height"]),
        (&json!(64), &json!(48))
    );
    assert_eq!(document["picture"], "full");
    assert_eq!(
        document["boards"],
        json!([
            { "name": "详情", "x": 34, "y": 4, "width": 28, "height": 40 },
            { "name": "首页", "x": 2, "y": 4, "width": 28, "height": 40 },
        ])
    );
    let names = document["layers"].as_array().expect("layers").iter();
    let names = names.map(|layer| (layer["name"].as_str(), layer["level"].as_u64()));
    assert_eq!(
        names.collect::<Vec<_>>(),
        [
            (Some("压暗"), Some(0)),
            (Some("详情"), Some(0)),
            (Some("遮住一半"), Some(1)),
            (Some("详情底"), Some(1)),
            (Some("首页"), Some(0)),
            (Some("标题文字"), Some(1)),
            (Some("首页底"), Some(1)),
            (Some("背景"), Some(0)),
        ]
    );
    let dark = layer(&document, "压暗");
    assert_eq!(
        (&dark["blend"], &dark["opacity"]),
        (&json!("正片叠底"), &json!(50))
    );
    assert_eq!(layer(&document, "背景").get("blend"), None);
    let title = layer(&document, "标题文字");
    assert_eq!(
        (&title["kind"], &title["text"]),
        (&json!("text"), &json!("潮汐\n(邮局)"))
    );
    assert!(title["id"].is_string());
    // 占位的字体不算，列着没用到的也不算。
    assert_eq!(
        document["fonts"],
        json!([{ "name": "SourceHanSansCN-Bold", "family": "Source Han Sans CN", "style": "Bold" }])
    );
    assert_eq!(
        document["links"],
        json!([{ "name": "按钮.png", "missing": true }])
    );
    // 放到文件里写的相对位置就找得到；放在下面别的地方按名字也找得到，上一层的不找。
    folder.put("按钮.png", "外面");
    assert_eq!(open(&path).expect("opened")["links"][0]["missing"], true);
    let elsewhere = folder.put("稿/别处/按钮.png", "b");
    let link = |path: &std::path::Path| json!([{ "name": "按钮.png", "path": path }]);
    assert_eq!(open(&path).expect("opened")["links"], link(&elsewhere));
    let beside = folder.put("稿/素材/按钮.png", "a");
    let found = open(&path).expect("opened")["links"][0]["path"].clone();
    assert_eq!(std::path::Path::new(found.as_str().expect("path")), beside);
}

#[test]
fn a_board_or_a_layer_is_drawn_alone() {
    let folder = Folder::new("alone");
    let path = folder.put("a.psd", include_bytes!("../../samples/boards.psd"));
    let document = open(&path).expect("opened");
    let (board, size) = draw(&path, json!({ "board": 1 })).expect("board");
    assert_eq!(
        (board.dimensions(), size["height"].as_u64()),
        ((28, 40), Some(40))
    );
    near(&board, (2, 2), [200, 40, 40, 255]);
    let id = |name: &str| json!({ "layer": layer(&document, name)["id"] });
    // 蒙版只留左边一半，画在原处，别的地方透明。
    let (half, size) = draw(&path, id("遮住一半")).expect("layer");
    assert_eq!(
        (half.dimensions(), size["width"].as_u64()),
        ((64, 48), Some(64))
    );
    near(&half, (40, 20), [0, 200, 0, 255]);
    near(&half, (52, 20), [0, 0, 0, 0]);
    near(&half, (5, 5), [0, 0, 0, 0]);
    // 不透明度按 100%，混合模式不算。
    let (dark, _) = draw(&path, id("压暗")).expect("layer");
    near(&dark, (10, 35), [128, 128, 128, 255]);
    let (group, _) = draw(&path, id("首页")).expect("group");
    near(&group, (10, 10), [255, 255, 255, 255]);
    near(&group, (10, 30), [200, 40, 40, 255]);
    near(&group, (40, 30), [0, 0, 0, 0]);
    // 缩小时整张一起缩。
    let (small, _) = draw(&path, json!({ "maxEdge": 32 })).expect("small");
    assert_eq!(small.dimensions(), (32, 24));
    assert!(draw(&path, json!({ "board": 2 })).is_err());
    assert!(draw(&path, json!({ "layer": "99" })).is_err());
}

/// 没有存整张图的 16 位文件，自己拼出来的和存着整张图的那份一样。
#[test]
fn layers_are_composed_when_no_picture_is_stored() {
    let folder = Folder::new("compose");
    let whole = folder.put("a.psd", include_bytes!("../../samples/boards.psd"));
    let bare = folder.put("b.psd", include_bytes!("../../samples/z16.psd"));
    assert_eq!(open(&bare).expect("opened")["picture"], "full");
    let (composed, _) = draw(&bare, json!({})).expect("composed");
    // 上面那份的整张图是白的，拿它的图层算出要的颜色。
    near(&composed, (0, 0), [240, 240, 240, 255]);
    near(&composed, (10, 10), [255, 255, 255, 255]);
    near(&composed, (40, 20), [0, 200, 0, 255]);
    near(&composed, (52, 20), [40, 80, 200, 255]);
    near(&composed, (0, 35), [180, 180, 180, 255]);
    let page = json!({ "board": 0 });
    let (board, _) = draw(&bare, page.clone()).expect("board");
    assert_eq!(
        board.dimensions(),
        draw(&whole, page).expect("board").0.dimensions()
    );
    near(&board, (18, 16), [40, 80, 200, 255]);
}

/// 剪贴、穿透、隔离的文件夹和隐藏的图层。
#[test]
fn clipping_and_groups_follow_photoshop() {
    let folder = Folder::new("groups");
    let grey = [128, 128, 128, 255];
    let multiply = |name: &str, edges: [i32; 4]| LayerSpec {
        blend: Some(*b"mul "),
        ..LayerSpec::filled(name, edges, grey)
    };
    let build = |group: [u8; 4]| Psd {
        // 1057 说合并图不是真的。
        resources: vec![(1057, vec![0, 0, 0, 1, 0]), (1005, vec![0, 150, 0, 0])],
        layers: vec![
            LayerSpec::filled("底", [0, 0, 8, 8], [200, 100, 50, 255]),
            LayerSpec::section("</Layer group>", 3, *b"norm"),
            multiply("组里", [0, 0, 4, 4]),
            LayerSpec::section("组", 1, group),
            LayerSpec::filled("圆", [5, 0, 8, 3], [0, 0, 255, 255]),
            LayerSpec {
                clipped: true,
                ..LayerSpec::filled("剪贴", [5, 0, 8, 8], [0, 255, 0, 255])
            },
            LayerSpec {
                hidden: true,
                ..LayerSpec::filled("藏着", [0, 0, 8, 8], [0, 0, 0, 255])
            },
        ],
        ..Psd::default()
    };
    // 穿透时正片叠底作用到底层，正常时组里只有它自己。
    for (group, wanted) in [
        (*b"pass", [100, 50, 25, 255]),
        (*b"norm", [128, 128, 128, 255]),
    ] {
        let path = folder.put("a.psd", build(group).build());
        let document = open(&path).expect("opened");
        assert_eq!(document["dpi"], 150.0);
        assert_eq!(layer(&document, "藏着")["visible"], false);
        assert_eq!(layer(&document, "组")["drawable"], true);
        let (picture, _) = draw(&path, json!({})).expect("drawn");
        near(&picture, (1, 1), wanted);
        near(&picture, (1, 6), [0, 255, 0, 255]);
        near(&picture, (6, 6), [200, 100, 50, 255]);
    }
}

/// 合并图写坏了时用图层拼，没有图层就报错。
#[test]
fn a_cut_file_falls_back_to_its_layers() {
    let folder = Folder::new("cut");
    let mut psd = Psd {
        layers: vec![LayerSpec::filled("底", [0, 0, 8, 8], [9, 99, 199, 255])],
        ..Psd::default()
    };
    let bytes = psd.build();
    let path = folder.put("a.psd", &bytes[..bytes.len() - 20]);
    let (picture, _) = draw(&path, json!({})).expect("composed");
    near(&picture, (3, 3), [9, 99, 199, 255]);
    psd.layers.clear();
    let bytes = psd.build();
    let path = folder.put("b.psd", &bytes[..bytes.len() - 20]);
    assert_eq!(open(&path).expect("opened")["format"], "PSD");
    assert!(draw(&path, json!({})).is_err());
}

/// 蒙版只盖一块，外面按写着的默认值；蒙版自己也可以半透明。
#[test]
fn a_mask_hides_what_is_outside_it() {
    let folder = Folder::new("mask");
    // 蒙版只盖中间，外面是黑的；数据是一个 4 × 4 的方块。
    let mut mask = Vec::new();
    for edge in [2_i32, 2, 6, 6] {
        mask.extend(edge.to_be_bytes());
    }
    mask.extend([0, 0, 0, 0]);
    let mut spec = LayerSpec::filled("层", [0, 0, 8, 8], [200, 10, 10, 255]);
    spec.mask = mask;
    spec.channels.push((-2, packed(&[vec![128; 16]], 4, 0, 8)));
    let psd = Psd {
        layers: vec![spec],
        ..Psd::default()
    };
    let path = folder.put("a.psd", psd.build());
    let (picture, _) = draw(&path, json!({ "layer": "0" })).expect("drawn");
    near(&picture, (3, 3), [200, 10, 10, 128]);
    near(&picture, (0, 0), [0, 0, 0, 0]);
}
