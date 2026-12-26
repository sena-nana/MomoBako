//! AI、EPS、XCF、KRA 和 ORA。

use serde_json::{json, Value};

use super::{draw, encoded, layer, near, open, png, Folder};

/// Ghostscript 写的三页 PDF，一页就是一个画板。
#[test]
fn an_illustrator_file_with_pdf_inside_is_drawn() {
    let folder = Folder::new("ai");
    let path = folder.put("a.ai", include_bytes!("../../samples/three.ai"));
    let document = open(&path).expect("opened");
    assert_eq!(
        (&document["format"], &document["picture"]),
        (&json!("AI"), &json!("full"))
    );
    assert_eq!(document["tool"], "Illustrator");
    let boards = document["boards"].as_array().expect("boards");
    assert_eq!(boards.len(), 3);
    // PDF 里没有画板的名字，留空，不编。
    assert!(boards.iter().all(|board| board["name"] == ""));
    let fonts = document["fonts"].as_array().expect("fonts");
    assert!(!fonts.is_empty() && fonts.iter().all(|font| font["family"].is_string()));
    for (index, board) in boards.iter().enumerate() {
        let (picture, size) =
            draw(&path, json!({ "board": index, "maxEdge": 200 })).expect("board");
        assert_eq!(size["width"], board["width"]);
        assert_eq!(picture.width().max(picture.height()), 200);
        assert_eq!(picture.get_pixel(0, 0).0, [255, 255, 255, 255]);
    }
    // 第二页是一块蓝色的长方形。
    let (second, _) = draw(&path, json!({ "board": 1, "maxEdge": 200 })).expect("board");
    let middle = (second.width() * 2 / 5, second.height() / 2);
    near(&second, middle, [0, 0, 255, 255]);
    draw(&path, json!({ "maxEdge": 300 })).expect("whole");
    assert!(draw(&path, json!({ "board": 3 })).is_err());
}

#[test]
fn an_illustrator_file_without_pdf_says_why() {
    let folder = Folder::new("old-ai");
    let program = "%!PS-Adobe-3.0\n%%Creator: Adobe Illustrator(R) 10\n%%BoundingBox: 0 0 300 200\n\
                   %%DocumentProcessColors: Cyan Magenta\n%%DocumentFonts: SourceHanSansCN-Bold\n%%EndComments\n";
    let path = folder.put("a.ai", program);
    let document = open(&path).expect("opened");
    assert_eq!(document["picture"], "none");
    assert!(document["reason"]
        .as_str()
        .expect("reason")
        .contains("预览图"));
    assert_eq!(
        (&document["width"], &document["height"]),
        (&json!(300), &json!(200))
    );
    assert_eq!(document["colorMode"], "CMYK");
    assert_eq!(document["fonts"][0]["name"], "SourceHanSansCN-Bold");
    assert!(draw(&path, json!({})).is_err());
}

const PROGRAM: &str =
    "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 40 20\n%%EndComments\nshowpage\n";

/// 前面加上 DOS 头，后面接预览图。
fn with_preview(preview: &[u8], wmf: bool) -> Vec<u8> {
    let program = PROGRAM.as_bytes();
    let (size, end) = (program.len() as u32, 32 + program.len() as u32);
    let place = [end, preview.len() as u32];
    let (first, second) = if wmf {
        (place, [0, 0])
    } else {
        ([0, 0], place)
    };
    let mut out = vec![0xc5, 0xd0, 0xd3, 0xc6];
    for value in [32, size, first[0], first[1], second[0], second[1], 0xffff] {
        out.extend(u32::to_le_bytes(value));
    }
    out.extend(program);
    out.extend(preview);
    out
}

/// 8 位颜色表的 TIFF，Photoshop 配的预览就是这样。编号 1 是橙色。
fn palette_tiff() -> Vec<u8> {
    let mut colors = vec![0_u16; 768];
    (colors[1], colors[257], colors[513]) = (0xffff, 0x8080, 0x2020);
    let (pixels, table) = (8_u32, 8 + 8);
    let entries: [(u16, u16, u32, u32); 9] = [
        (256, 3, 1, 4),
        (257, 3, 1, 2),
        (258, 3, 1, 8),
        (259, 3, 1, 1),
        (262, 3, 1, 3),
        (273, 4, 1, pixels),
        (278, 3, 1, 2),
        (279, 4, 1, 8),
        (320, 3, 768, table),
    ];
    let start = table + 1536;
    let mut out = b"II*\0".to_vec();
    out.extend(start.to_le_bytes());
    out.extend([1, 1, 0, 0, 1, 1, 0, 0]);
    out.extend(colors.iter().flat_map(|color| color.to_le_bytes()));
    out.extend((entries.len() as u16).to_le_bytes());
    for (tag, kind, count, value) in entries {
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(count.to_le_bytes());
        out.extend(value.to_le_bytes());
    }
    out.extend([0; 4]);
    out
}

/// 包着一张 24 位位图的 WMF。
fn wmf() -> Vec<u8> {
    let mut dib = Vec::new();
    for value in [40_u32, 2, 2, 1 | 24 << 16, 0, 0, 0, 0, 0, 0] {
        dib.extend(value.to_le_bytes());
    }
    // 从下往上，蓝绿红，每行补齐到四个字节。
    dib.extend([0, 0, 255, 0, 0, 255, 0, 0, 0, 255, 0, 0, 255, 0, 0, 0]);
    let mut out = vec![1, 0, 9, 0, 0, 3];
    out.extend([0; 12]);
    out.extend(((28 + dib.len()) as u32 / 2).to_le_bytes());
    out.extend(0x0f43_u16.to_le_bytes());
    out.extend([0; 22]);
    out.extend(dib);
    out.extend([3, 0, 0, 0, 0, 0]);
    out
}

#[test]
fn eps_previews_are_drawn() {
    let folder = Folder::new("eps");
    let color = encoded(
        &image::RgbImage::from_pixel(4, 2, image::Rgb([20, 130, 60])).into(),
        image::ImageFormat::Tiff,
    );
    let bits = PROGRAM.replace(
        "showpage",
        "%%BeginPreview: 8 2 1 2\n% F0\n% 0F\n%%EndPreview\nshowpage",
    );
    let orange = [255, 128, 32, 255];
    for (bytes, first, last) in [
        (with_preview(&palette_tiff(), false), orange, [0, 0, 0, 255]),
        (
            with_preview(&color, false),
            [20, 130, 60, 255],
            [20, 130, 60, 255],
        ),
        (
            with_preview(&wmf(), true),
            [0, 255, 0, 255],
            [255, 0, 0, 255],
        ),
        (bits.into_bytes(), [0, 0, 0, 255], [0, 0, 0, 255]),
    ] {
        let path = folder.put("a.eps", bytes);
        let document = open(&path).expect("opened");
        assert_eq!(document["picture"], "preview");
        assert_eq!(
            (&document["width"], &document["height"]),
            (&json!(40), &json!(20))
        );
        let (picture, _) = draw(&path, json!({})).expect("drawn");
        near(&picture, (0, 0), first);
        near(&picture, (picture.width() - 1, picture.height() - 1), last);
    }
    let path = folder.put("b.eps", PROGRAM);
    assert_eq!(open(&path).expect("opened")["picture"], "none");
    assert!(draw(&path, json!({})).is_err());
}

/// 三份文件存的是同一张图，图层都要一样。
fn same_drawing(document: &Value) {
    assert_eq!(
        (&document["width"], &document["height"]),
        (&json!(64), &json!(48))
    );
    assert_eq!(document["picture"], "full");
    assert_eq!(document["dpi"], 144.0);
    let names = document["layers"].as_array().expect("layers").iter();
    let names = names.map(|layer| layer["name"].as_str().expect("name"));
    assert_eq!(
        names.collect::<Vec<_>>(),
        [
            "你好",
            "文件夹",
            "隐藏",
            "遮住",
            "组里 half",
            "正片叠底层",
            "背景"
        ]
    );
    assert_eq!(layer(document, "隐藏")["visible"], false);
    assert_eq!(layer(document, "隐藏")["level"], 1);
    assert_eq!(layer(document, "遮住")["blend"], "滤色");
    let dark = layer(document, "正片叠底层");
    assert_eq!(
        (&dark["blend"], &dark["opacity"]),
        (&json!("正片叠底"), &json!(60))
    );
}

#[test]
fn gimp_and_krita_files_agree() {
    let folder = Folder::new("gimp");
    let xcf = folder.put("a.xcf", include_bytes!("../../samples/layers.xcf"));
    let kra = folder.put("a.kra", include_bytes!("../../samples/layers.kra"));
    let ora = folder.put("a.ora", include_bytes!("../../samples/layers.ora"));
    let documents = [&xcf, &kra, &ora].map(|path| open(path).expect("opened"));
    documents.iter().for_each(same_drawing);
    let text = layer(&documents[0], "你好");
    assert_eq!(
        (&text["kind"], &text["text"]),
        (&json!("text"), &json!("你好"))
    );
    assert_eq!(documents[0]["fonts"][0]["family"], "DejaVu Sans");
    // 每个能单画的图层，三份画出来一样。
    for name in ["隐藏", "遮住", "组里 half", "正片叠底层", "背景"] {
        let drawn = [(&xcf, 0), (&kra, 1), (&ora, 2)].map(|(path, index)| {
            let id = &layer(&documents[index], name)["id"];
            draw(path, json!({ "layer": id })).expect("layer").0
        });
        assert_eq!(drawn[0].dimensions(), (64, 48));
        for other in &drawn[1..] {
            for (a, b) in drawn[0].pixels().zip(other.pixels()) {
                // 越透明颜色越不准，乘上不透明度再比。
                let shown = |pixel: &image::Rgba<u8>, at: usize| {
                    u32::from(pixel[at]) * u32::from(pixel[3]) / 255
                };
                let same = (0..3).all(|at| shown(a, at).abs_diff(shown(b, at)) <= 3);
                assert!(same && a[3].abs_diff(b[3]) <= 3, "{name}: {a:?} {b:?}");
            }
        }
    }
    // 整张照各自软件导出的样子：文件夹里的滤色层下面是空的，GIMP 不画它，Krita 照画。
    for (path, corner, mixed) in [
        (&xcf, [200, 180, 90, 255], [200, 133, 59, 255]),
        (&kra, [90, 90, 160, 255], [200, 123, 49, 255]),
        (&ora, [90, 90, 160, 255], [200, 123, 49, 255]),
    ] {
        let (whole, _) = draw(path, json!({})).expect("whole");
        near(&whole, (60, 45), [200, 180, 90, 255]);
        near(&whole, (40, 5), [20, 60, 200, 255]);
        near(&whole, (20, 25), mixed);
        near(&whole, (5, 40), corner);
    }
}

/// 没有存整张图的 ORA，拿图层里的图说明不了整张。
#[test]
fn an_openraster_file_without_a_picture_still_opens() {
    let folder = Folder::new("ora");
    let stack = r#"<?xml version="1.0"?><image w="4" h="4"><stack>
        <layer name="上面" src="data/a.png" x="1" y="1" composite-op="svg:multiply"/>
    </stack></image>"#;
    let top = png(2, 2, |_, _| [9, 8, 7, 255]);
    let bytes = super::zip(&[
        ("mimetype", b"image/openraster"),
        ("stack.xml", stack.as_bytes()),
        ("data/a.png", &top),
    ]);
    let path = folder.put("a.ora", bytes);
    let document = open(&path).expect("opened");
    assert_eq!(layer(&document, "上面")["blend"], "正片叠底");
    let (picture, _) =
        draw(&path, json!({ "layer": layer(&document, "上面")["id"] })).expect("layer");
    near(&picture, (1, 1), [9, 8, 7, 255]);
    near(&picture, (0, 0), [0, 0, 0, 0]);
}
