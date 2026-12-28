//! Sketch、XD、Figma 和 Procreate：照公开的结构自己搭的小包。

use serde_json::json;

use super::{draw, layer, near, open, png, zip, Folder};

/// 左边一半红，右边一半蓝。
fn halves(width: u32, height: u32) -> Vec<u8> {
    png(width, height, |x, _| {
        if x < width / 2 {
            [255, 0, 0, 255]
        } else {
            [0, 0, 255, 255]
        }
    })
}

#[test]
fn sketch_lists_boards_layers_and_fonts() {
    let folder = Folder::new("sketch");
    let board = |name: &str, x: i32, layers: serde_json::Value| {
        json!({ "_class": "artboard", "name": name, "layers": layers,
                "frame": { "x": x, "y": -20, "width": 100, "height": 100 } })
    };
    let text = json!({ "_class": "text", "name": "标题", "isVisible": false,
        "attributedString": { "string": "潮汐", "attributes": [{ "attributes": {
            "MSAttributedStringFontAttribute": { "attributes": { "name": "PingFangSC-Semibold", "size": 12 } } } }] },
        "style": { "contextSettings": { "blendMode": 2, "opacity": 0.4 } } });
    let page = json!({ "_class": "page", "name": "第一页",
        "layers": [board("首页", 50, json!([text])), board("详情", 150, json!([]))] });
    let other = json!({ "_class": "page", "name": "组件", "layers": [] });
    let listed = json!({ "pages": [{ "_ref": "pages/A" }, { "_ref": "pages/B" }] });
    let bytes = zip(&[
        ("document.json", listed.to_string().as_bytes()),
        ("pages/A.json", page.to_string().as_bytes()),
        ("pages/B.json", other.to_string().as_bytes()),
        ("previews/preview.png", &halves(40, 20)),
    ]);
    let path = folder.put("a.sketch", bytes);
    let document = open(&path).expect("opened");
    assert_eq!(
        (&document["width"], &document["height"]),
        (&json!(200), &json!(100))
    );
    assert_eq!(
        document["boards"],
        json!([
            { "name": "首页", "x": 0, "y": 0, "width": 100, "height": 100 },
            { "name": "详情", "x": 100, "y": 0, "width": 100, "height": 100 },
        ])
    );
    assert_eq!(document["picture"], "preview");
    assert!(document["reason"]
        .as_str()
        .expect("reason")
        .contains("第一页"));
    let title = layer(&document, "标题");
    assert_eq!(title["level"], 2);
    assert_eq!(
        (&title["visible"], &title["drawable"]),
        (&json!(false), &json!(false))
    );
    assert_eq!(
        (&title["blend"], &title["opacity"]),
        (&json!("正片叠底"), &json!(40))
    );
    assert_eq!(title["text"], "潮汐");
    assert_eq!(document["fonts"][0]["name"], "PingFangSC-Semibold");
    // 画板从预览图上裁。
    let (second, _) = draw(&path, json!({ "board": 1 })).expect("board");
    assert!(second.pixels().all(|pixel| pixel.0 == [0, 0, 255, 255]));
}

#[test]
fn xd_figma_and_procreate_show_their_previews() {
    let folder = Folder::new("xd");
    let manifest = json!({ "children": [{ "path": "artwork", "children": [
        { "path": "artboard-1", "name": "登录", "uxdesign#bounds": { "x": 10, "y": 0, "width": 100, "height": 100 } },
        { "path": "artboard-2", "name": "注册", "uxdesign#bounds": { "x": 110, "y": 0, "width": 100, "height": 100 } },
        { "path": "pasteboard", "name": "pasteboard" },
    ] }] });
    let content = json!({ "children": [{ "style": { "font": {
        "postscriptName": "SourceHanSansCN-Bold", "family": "Source Han Sans CN", "style": "Bold" } } }] });
    let picture = halves(20, 10);
    let xd = folder.put(
        "a.xd",
        zip(&[
            ("manifest", manifest.to_string().as_bytes()),
            (
                "artwork/artboard-1/graphics/graphicContent.agc",
                content.to_string().as_bytes(),
            ),
            ("preview.png", &picture),
        ]),
    );
    let document = open(&xd).expect("opened");
    assert_eq!(
        (&document["width"], &document["picture"]),
        (&json!(200), &json!("preview"))
    );
    assert_eq!(document["boards"][1]["name"], "注册");
    assert_eq!(document["fonts"][0]["family"], "Source Han Sans CN");
    let (first, _) = draw(&xd, json!({ "board": 0 })).expect("board");
    near(&first, (0, 0), [255, 0, 0, 255]);

    let meta = json!({ "client_meta": { "render_coordinates": { "x": 0, "y": 0, "width": 400, "height": 200 } } });
    let files: [(&str, &[u8]); 2] = [
        ("meta.json", &meta.to_string().into_bytes()),
        ("thumbnail.png", &picture),
    ];
    let fig = folder.put("a.fig", zip(&files));
    let document = open(&fig).expect("opened");
    assert_eq!(
        (&document["width"], &document["tool"]),
        (&json!(400), &json!("Figma"))
    );
    draw(&fig, json!({})).expect("drawn");
    // 不带外壳的 fig 里什么都看不到。
    let bare = folder.put("b.fig", b"fig-kiwi\x0f\0\0\0");
    assert_eq!(open(&bare).expect("opened")["picture"], "none");
    assert!(draw(&bare, json!({})).is_err());

    let archive = include_bytes!("../../samples/canvas.plist");
    let procreate = folder.put(
        "a.procreate",
        zip(&[
            ("Document.archive", archive),
            ("QuickLook/Thumbnail.png", &picture),
        ]),
    );
    // 画布存的是竖的，小图是横的，照小图转过来。
    let document = open(&procreate).expect("opened");
    assert_eq!(
        (&document["width"], &document["height"]),
        (&json!(2732), &json!(2048))
    );
    draw(&procreate, json!({})).expect("drawn");
}

#[test]
fn a_package_without_a_preview_says_so() {
    let folder = Folder::new("bare");
    let path = folder.put("a.sketch", zip(&[("document.json", b"{}")]));
    let document = open(&path).expect("opened");
    assert_eq!(document["picture"], "none");
    assert!(document["reason"].is_string());
    assert!(draw(&path, json!({})).is_err());
}
