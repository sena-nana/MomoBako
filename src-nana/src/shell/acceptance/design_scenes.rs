//! 看设计稿的对照场景：一份有图层的 PSD、只看其中一层，和铺开六块画板的 AI。
//!
//! 画面是几块平涂的颜色，尺寸比文件里写的小，按同样的比例画。

use std::sync::Arc;

use serde_json::{Value, json};

use super::super::design_page::{DesignEffect, DesignMessage, design_message};
use super::super::font_page::LoadedFont;
use super::super::image_view::{ImageViewMessage, image_message};
use super::super::{PreviewPixels, ShellMessage, ShellViewModel, rgba_png_data_url};
use super::base_scene::{NOW, REPO_ID, tagged_file};
use super::font_scenes::sample_font;
use super::group_scenes::show_group;
use super::player_scenes::preview_scene_among;
use crate::backend::services::mutsuki_host::{
    DesignBoard, DesignFile, DesignFont, DesignLayer, DesignLink, DesignPicture, FoundFont,
};
use crate::backend::services::repository::{FileBrowserEntry, FilePreviewSourceResponse};

const POSTER: &str = "夏日主视觉 v3.psd";
const PACK: &str = "包装展开图 v3.ai";

const SAND: [u8; 4] = [0xef, 0xd9, 0xb8, 0xff];
const MAROON: [u8; 4] = [0x7a, 0x2d, 0x2a, 0xff];
const BRICK: [u8; 4] = [0xc8, 0x55, 0x3d, 0xff];
const CREAM: [u8; 4] = [0xf6, 0xee, 0xdf, 0xff];
const NIGHT: [u8; 4] = [0x23, 0x28, 0x3a, 0xff];
const LEAF: [u8; 4] = [0x4a, 0x5d, 0x3e, 0xff];
const NONE: [u8; 4] = [0; 4];

/// 名字、位置和底色，按 1000 × 800 的整张写。
const BOARDS: [(&str, [f32; 4], [u8; 4]); 6] = [
    ("正面", [0.0, 60.0, 294.0, 404.0], SAND),
    ("背面", [336.0, 60.0, 294.0, 404.0], NIGHT),
    ("侧封", [672.0, 60.0, 108.0, 404.0], LEAF),
    ("手提袋", [0.0, 552.0, 350.0, 350.0], CREAM),
    ("贴纸", [392.0, 552.0, 210.0, 210.0], BRICK),
    ("吊牌", [644.0, 552.0, 156.0, 274.0], MAROON),
];

pub(super) fn models() -> Vec<(&'static str, ShellViewModel)> {
    let solo = || {
        vec![
            design_message(DesignMessage::Layer("2".into())),
            design_message(DesignMessage::Drafts),
        ]
    };
    let full = vec![
        design_message(DesignMessage::Pick { x: 0.5, y: 0.2 }),
        image_message(ImageViewMessage::EnterFull),
    ];
    vec![
        ("live-design", poster(Vec::new())),
        ("live-design-layer", poster(solo())),
        (
            "live-design-boards",
            pack(vec![design_message(DesignMessage::Pick { x: 0.1, y: 0.8 })]),
        ),
        ("live-design-boards-full", pack(full)),
    ]
}

fn dated(path: &str, day: &str) -> FileBrowserEntry {
    let mut entry = tagged_file(path, 1_200_000, &[], Default::default());
    entry.modified_at = Some(format!("2026-{day}T09:00:00Z"));
    entry
}

fn poster(messages: Vec<ShellMessage>) -> ShellViewModel {
    let metadata = [
        ("libraryKind", json!("design")),
        ("width", json!(3000)),
        ("height", json!(4110)),
        ("rating", json!(4)),
    ];
    let others = vec![
        dated("夏日主视觉 v2.psd", "06-28"),
        dated("夏日主视觉 v1.psd", "06-15"),
        dated("思源宋体.otf", "05-02"),
    ];
    let drafts = [
        ("夏日主视觉 v1.psd", 0, None),
        ("夏日主视觉 v2.psd", 0, None),
        (POSTER, 0, None),
    ];
    let mut model = preview_scene_among(POSTER, 184_000_000, &metadata, others);
    show_group(&mut model, "稿件", "夏日主视觉", Some("稿"), &[], &drafts);
    finish(&mut model, whole(POSTER), messages);
    model
}

fn pack(messages: Vec<ShellMessage>) -> ShellViewModel {
    let palette = json!(["#4A5D3E", "#98A87E", "#DFE4D3", "#DAA441", "#E9E1D5"]);
    let metadata: [(&str, Value); 3] = [
        ("libraryKind", json!("design")),
        ("thumbnailPalette", palette),
        ("rating", json!(4)),
    ];
    let others = vec![
        dated("包装展开图 v2.ai", "06-28"),
        dated("包装展开图 v1.ai", "06-15"),
        dated("包装展开图-正面.png", "07-01"),
        dated("包装展开图-背面.png", "07-01"),
        dated("茶叶插画.png", "05-02"),
    ];
    let drafts = [
        ("包装展开图 v1.ai", 0, None),
        ("包装展开图 v2.ai", 0, None),
        (PACK, 0, None),
    ];
    let mut model = preview_scene_among(PACK, 38_000_000, &metadata, others);
    show_group(&mut model, "稿件", "包装展开图", Some("稿"), &[], &drafts);
    finish(&mut model, whole(PACK), messages);
    model
}

/// 答复看图和设计稿页的读取，再走一遍 `messages`。
fn finish(model: &mut ShellViewModel, pixels: PreviewPixels, messages: Vec<ShellMessage>) {
    let path = model.inspect.open_path().unwrap_or_default().to_string();
    model.reduce(ShellMessage::PreviewPixelsLoaded {
        source: FilePreviewSourceResponse {
            repo_id: REPO_ID.into(),
            path,
            token: "image".into(),
            local_path: None,
            media_type: "image/png".into(),
            size_bytes: 1,
            modified_at: Some(NOW.into()),
        },
        pixels: Ok(pixels),
    });
    // 离屏没有宿主纹理，直接画像素。
    model.inspect.preview_token = None;
    answer_designs(model);
    for message in messages {
        model.reduce(message);
        answer_designs(model);
    }
    if model.inspect.preview_token.is_some() {
        model.inspect.preview_token = None;
    }
}

/// 替后台任务打开设计稿、画图层、登记字体，一直到没有新的请求。
pub(in crate::shell) fn answer_designs(model: &mut ShellViewModel) {
    loop {
        let effects = model.designs.take_effects();
        if effects.is_empty() {
            return;
        }
        for effect in effects {
            model.reduce(design_message(answer(effect)));
        }
    }
}

fn answer(effect: DesignEffect) -> DesignMessage {
    match effect {
        DesignEffect::Open { ask, path, .. } => {
            let design = if path.ends_with(".psd") {
                layered()
            } else {
                spread()
            };
            let result = Ok(Arc::new(design));
            DesignMessage::Opened { ask, path, result }
        }
        DesignEffect::Layer {
            ask,
            layer,
            thumb: Some(_),
            ..
        } => {
            let mut pixels = part(&layer);
            lay_white(&mut pixels.rgba);
            let result = rgba_png_data_url(pixels.width, pixels.height, &pixels.rgba);
            let result = result.ok_or_else(|| "编不成".to_string());
            DesignMessage::ThumbDrawn { ask, layer, result }
        }
        DesignEffect::Layer { ask, layer, .. } => {
            let result = Ok(part(&layer));
            DesignMessage::LayerDrawn { ask, layer, result }
        }
        DesignEffect::Font { ask, path, .. } => {
            let result = LoadedFont::register(sample_font());
            DesignMessage::FontRead { ask, path, result }
        }
    }
}

fn lay_white(rgba: &mut [u8]) {
    for pixel in rgba.chunks_exact_mut(4).filter(|pixel| pixel[3] == 0) {
        pixel.fill(0xff);
    }
}

/// 设计稿插件会交出来的 PSD。
fn layered() -> DesignFile {
    let layer = |id: &str, name: &str, kind: &str, blend: Option<&str>, opacity| DesignLayer {
        id: id.into(),
        name: name.into(),
        kind: kind.into(),
        blend: blend.map(str::to_string),
        opacity,
        visible: true,
        drawable: true,
        ..DesignLayer::default()
    };
    let font = |family: &str, style: &str, path: Option<&str>| DesignFont {
        name: format!("{family}-{style}"),
        family: family.into(),
        style: Some(style.into()),
        found: path.map(|path| FoundFont {
            asset_id: path.into(),
            path: path.into(),
        }),
    };
    DesignFile {
        format: "PSD".into(),
        width: 3000,
        height: 4110,
        color_mode: Some("CMYK".into()),
        dpi: Some(300.0),
        picture: DesignPicture::Full,
        layers: vec![
            layer("1", "标题「夏日企划」", "text", None, 100.0),
            layer("2", "落日", "shape", None, 100.0),
            layer("3", "山影", "pixel", Some("正片叠底"), 100.0),
            layer("4", "纸纹", "pixel", None, 35.0),
            layer("5", "底色", "pixel", None, 100.0),
        ],
        fonts: vec![
            font("思源宋体", "特粗", Some("思源宋体.otf")),
            font("Marlin Text", "Bold", None),
        ],
        ..DesignFile::default()
    }
}

/// 设计稿插件会交出来的 AI。
fn spread() -> DesignFile {
    let board = |(name, [x, y, width, height], _): &(&str, [f32; 4], [u8; 4])| DesignBoard {
        name: (*name).into(),
        x: *x,
        y: *y,
        width: *width,
        height: *height,
    };
    let link = |name: &str, missing: bool| DesignLink {
        name: name.into(),
        path: (!missing).then(|| name.into()),
        missing,
        asset_id: (!missing).then(|| name.into()),
    };
    DesignFile {
        format: "AI".into(),
        width: 1000,
        height: 902,
        color_mode: Some("RGB".into()),
        picture: DesignPicture::Full,
        boards: BOARDS.iter().map(board).collect(),
        links: vec![link("茶叶插画.png", false), link("纸纹.tif", true)],
        ..DesignFile::default()
    }
}

/// 逐点上色。
fn paint(width: u32, height: u32, color: impl Fn(f32, f32) -> [u8; 4]) -> PreviewPixels {
    let points = (0..height).flat_map(|y| (0..width).map(move |x| (x as f32, y as f32)));
    PreviewPixels {
        natural: None,
        width,
        height,
        rgba: points.flat_map(|(x, y)| color(x, y)).collect(),
    }
}

fn whole(path: &str) -> PreviewPixels {
    if path == PACK {
        return paint(1000, 902, |x, y| {
            let inside = |[left, top, width, height]: [f32; 4]| {
                (left..left + width).contains(&x) && (top..top + height).contains(&y)
            };
            let board = BOARDS.iter().find(|(_, place, _)| inside(*place));
            board.map_or(NONE, |(.., color)| *color)
        });
    }
    let mut pixels = paint(730, 1000, |x, y| {
        let front = ["2", "1"].map(|layer| layer_color(layer, x, y));
        front.into_iter().find(|c| c[3] > 0).unwrap_or(SAND)
    });
    pixels.natural = Some((3000, 4110));
    pixels
}

fn part(layer: &str) -> PreviewPixels {
    let mut pixels = paint(730, 1000, |x, y| layer_color(layer, x, y));
    pixels.natural = Some((3000, 4110));
    pixels
}

fn layer_color(layer: &str, x: f32, y: f32) -> [u8; 4] {
    let sun = (x - 365.0).hypot(y - 420.0) < 260.0;
    match layer {
        "1" if (60.0..330.0).contains(&x) && (50.0..120.0).contains(&y) => MAROON,
        "2" if sun && y >= 420.0 => BRICK,
        "2" if sun => MAROON,
        "3" => MAROON,
        "4" | "5" => SAND,
        _ => NONE,
    }
}
