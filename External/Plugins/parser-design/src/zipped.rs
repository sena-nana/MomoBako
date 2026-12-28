//! Sketch、XD、Figma 和 Procreate：都是 zip，画的是里面自带的预览图，画板、图层和字体从 JSON 里读。

use std::path::Path;

use serde_json::Value;

use crate::blend::Blend;
use crate::canvas::Deadline;
use crate::document::{Board, Document, Font, Kind, Layer, Picture, Rect, Target};
use crate::package::Package;
use crate::{bplist, fonts, images, Drawn, Format};

/// 图层最多数这么多，再多宿主也不要。
const MAX_LAYERS: usize = 5000;
/// 最多看这么多个页面。
const MAX_PAGES: usize = 500;

const PREVIEW_ONLY: &str = "画的是文件自带的预览图，原稿要用做它的软件打开";
const NO_PREVIEW: &str = "文件里没有预览图，要用做它的软件打开";

fn preview(format: Format, package: &mut Package) -> Result<Option<Vec<u8>>, String> {
    package.picture(match format {
        Format::Sketch => &["previews/preview.png"],
        Format::Xd => &["preview.png", "thumbnail.png"],
        Format::Figma => &["thumbnail.png"],
        _ => &["QuickLook/Thumbnail.png"],
    })
}

pub fn open(format: Format, path: &Path) -> Result<Document, String> {
    Ok(load(format, path)?.0)
}

pub fn draw(
    format: Format,
    path: &Path,
    target: &Target,
    edge: u32,
    deadline: Deadline,
) -> Result<Drawn, String> {
    let (document, picture) = load(format, path)?;
    let picture = picture.ok_or(NO_PREVIEW)?;
    images::draw_preview(&document, &picture, target, edge, deadline)
}

fn load(format: Format, path: &Path) -> Result<(Document, Option<Vec<u8>>), String> {
    let mut document = format.document();
    if format == Format::Figma && crate::scan::read(path, 0, 8)?.starts_with(b"fig-kiwi") {
        document.reason = Some(NO_PREVIEW.into());
        return Ok((document, None));
    }
    let mut package = Package::open(path)?;
    let mut picture = preview(format, &mut package)?;
    let size = match picture.as_deref().map(images::size) {
        Some(Ok(size)) => Some(size),
        Some(Err(error)) => {
            eprintln!("design preview not used: {error}");
            picture = None;
            None
        }
        None => None,
    };
    if size.is_some() {
        document.picture = Picture::Preview;
        document.reason = Some(PREVIEW_ONLY.into());
    } else {
        document.reason = Some(NO_PREVIEW.into());
    }
    match format {
        Format::Sketch => sketch(&mut package, size, &mut document)?,
        Format::Xd => xd(&mut package, &mut document)?,
        Format::Figma => figma(&mut package, &mut document)?,
        _ => procreate(&mut package, size, &mut document)?,
    }
    if document.width == 0 || document.height == 0 {
        (document.width, document.height) = size.unwrap_or_default();
    }
    Ok((document, picture))
}

/// `{ x, y, width, height }` 换成整数的长方形。
fn frame(value: &Value) -> Option<Rect> {
    let side = |key: &str| value.get(key).and_then(Value::as_f64);
    let side = |key: &str| side(key).map(|side| side.round().clamp(-1e9, 1e9) as i64);
    let (x, y) = (side("x").unwrap_or(0), side("y").unwrap_or(0));
    let place = Rect::from_edges(y, x, y + side("height")?, x + side("width")?);
    (!place.is_empty()).then_some(place)
}

fn word<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// Sketch 的一页。
struct Page {
    name: String,
    /// 这一页上所有东西占的地方。
    bounds: Option<Rect>,
    boards: Vec<Board>,
}

fn sketch(
    package: &mut Package,
    size: Option<(u32, u32)>,
    document: &mut Document,
) -> Result<(), String> {
    let listed = package.json("document.json")?;
    let listed = listed.as_ref().and_then(|value| value.get("pages"));
    let listed = listed.and_then(Value::as_array).into_iter().flatten();
    let mut names = listed
        .map(|page| format!("{}.json", word(page, "_ref")))
        .collect::<Vec<_>>();
    if names.is_empty() {
        names = package.names();
        names.retain(|name| name.starts_with("pages/") && name.ends_with(".json"));
        names.sort();
    }
    names.truncate(MAX_PAGES);
    let many = names.len() > 1;
    let mut pages = Vec::new();
    for name in names {
        let page = match package.json(&name) {
            Ok(Some(page)) => page,
            Ok(None) => continue,
            Err(error) => {
                eprintln!("design page skipped: {error}");
                continue;
            }
        };
        let level = usize::from(many);
        if many {
            let id = document.layers.len();
            let layer = Layer::new(id, word(&page, "name"), 0, Kind::Group);
            document.layers.push(layer);
        }
        let tops = page.get("layers").and_then(Value::as_array);
        let tops = tops.map(Vec::as_slice).unwrap_or_default();
        let boards = tops.iter().filter(|top| word(top, "_class") == "artboard");
        pages.push(Page {
            name: word(&page, "name").to_string(),
            bounds: Rect::around(tops.iter().filter_map(|top| frame(top.get("frame")?))),
            boards: boards
                .filter_map(|board| {
                    Some(Board {
                        name: word(board, "name").to_string(),
                        place: frame(board.get("frame")?)?,
                    })
                })
                .collect(),
        });
        // 最上面的图层写在最后。
        for layer in tops.iter().rev() {
            sketch_layer(layer, level, document);
        }
    }
    document.board_count = pages.iter().map(|page| page.boards.len()).sum();
    // 预览图只有一页，文件里没写是哪一页，按长宽比认。
    let fits = |page: &&Page| {
        let sides = page.bounds.map(|bounds| (bounds.width, bounds.height));
        size.is_none_or(|size| sides.is_some_and(|sides| images::same_shape(sides, size)))
    };
    let shown = pages.iter().find(fits);
    let shown = shown.or_else(|| pages.iter().find(|page| !page.boards.is_empty()));
    if let Some((page, bounds)) = shown.and_then(|page| Some((page, page.bounds?))) {
        (document.width, document.height) = (bounds.width, bounds.height);
        document.boards = page.boards.clone();
        document.move_boards(bounds.x, bounds.y);
        if many && size.is_some() {
            document.reason = Some(format!("{PREVIEW_ONLY}；预览图只有「{}」这一页", page.name));
        }
    }
    Ok(())
}

fn sketch_layer(layer: &Value, level: usize, document: &mut Document) {
    if document.layers.len() >= MAX_LAYERS {
        return;
    }
    let kind = match word(layer, "_class") {
        "group" | "artboard" | "symbolMaster" => Kind::Group,
        "text" => Kind::Text,
        "bitmap" => Kind::Pixel,
        "symbolInstance" => Kind::Other,
        "slice" | "MSImmutableHotspotLayer" => return,
        _ => Kind::Shape,
    };
    let mut item = Layer::new(document.layers.len(), word(layer, "name"), level, kind);
    item.visible = layer.get("isVisible").and_then(Value::as_bool) != Some(false);
    let context = layer.pointer("/style/contextSettings");
    let context = |key: &str| context.and_then(|context| context.get(key));
    if let Some(opacity) = context("opacity").and_then(Value::as_f64) {
        item.opacity = opacity as f32;
    }
    item.blend = match context("blendMode").and_then(Value::as_u64).unwrap_or(0) {
        1 => Blend::Darken,
        2 => Blend::Multiply,
        3 => Blend::ColorBurn,
        4 => Blend::Lighten,
        5 => Blend::Screen,
        6 => Blend::ColorDodge,
        7 => Blend::Overlay,
        8 => Blend::SoftLight,
        9 => Blend::HardLight,
        10 => Blend::Difference,
        11 => Blend::Exclusion,
        12 => Blend::Hue,
        13 => Blend::Saturation,
        14 => Blend::Color,
        15 => Blend::Luminosity,
        _ => Blend::Normal,
    };
    if kind == Kind::Text {
        let text = layer.get("attributedString");
        item.text = text.map(|text| word(text, "string").to_string());
        sketch_fonts(layer, &mut document.fonts);
    }
    document.layers.push(item);
    if kind == Kind::Group {
        let below = layer.get("layers").and_then(Value::as_array);
        for layer in below.into_iter().flatten().rev() {
            sketch_layer(layer, level + 1, document);
        }
    }
}

/// 文字图层的几处样式里都写着字体。
fn sketch_fonts(value: &Value, found: &mut Vec<Font>) {
    match value {
        Value::Object(map) => {
            if let Some(font) = map.get("MSAttributedStringFontAttribute") {
                let name = font.pointer("/attributes/name").and_then(Value::as_str);
                add_font(found, name.and_then(fonts::from_name));
            }
            map.values().for_each(|value| sketch_fonts(value, found));
        }
        Value::Array(list) => list.iter().for_each(|value| sketch_fonts(value, found)),
        _ => {}
    }
}

fn add_font(found: &mut Vec<Font>, font: Option<Font>) {
    if let Some(font) = font {
        if found.len() < 1000 && !found.contains(&font) {
            found.push(font);
        }
    }
}

fn xd(package: &mut Package, document: &mut Document) -> Result<(), String> {
    if let Some(manifest) = package.json("manifest")? {
        let parts = manifest.get("children").and_then(Value::as_array);
        let artwork = parts.into_iter().flatten();
        let artwork = artwork.filter(|part| word(part, "path") == "artwork");
        let boards = artwork
            .filter_map(|part| part.get("children")?.as_array())
            .flatten();
        let boards = boards.filter(|board| word(board, "path").starts_with("artboard"));
        let boards = boards.map(|board| Board {
            name: word(board, "name").to_string(),
            place: board
                .get("uxdesign#bounds")
                .and_then(frame)
                .unwrap_or_default(),
        });
        document.boards = boards.collect();
    }
    document.board_count = document.boards.len();
    // 有一个没写位置就都不列，不然会叠在一起。
    if document.boards.iter().any(|board| board.place.is_empty()) {
        eprintln!("design artboards without a place are not listed");
        document.boards.clear();
    }
    let bounds = Rect::around(document.boards.iter().map(|board| board.place));
    if let Some(bounds) = bounds {
        (document.width, document.height) = (bounds.width, bounds.height);
        document.move_boards(bounds.x, bounds.y);
    }
    let mut names = package.names();
    names.retain(|name| name.ends_with("graphicContent.agc"));
    names.sort();
    for name in names.into_iter().take(MAX_PAGES) {
        match package.json(&name) {
            Ok(Some(content)) => xd_fonts(&content, &mut document.fonts),
            Ok(None) => {}
            Err(error) => eprintln!("design artboard skipped: {error}"),
        }
    }
    Ok(())
}

fn xd_fonts(value: &Value, found: &mut Vec<Font>) {
    match value {
        Value::Object(map) => {
            let name = word(value, "postscriptName");
            if !name.is_empty() {
                let font = fonts::with_family(name, word(value, "family"), word(value, "style"));
                add_font(found, font);
            }
            map.values().for_each(|value| xd_fonts(value, found));
        }
        Value::Array(list) => list.iter().for_each(|value| xd_fonts(value, found)),
        _ => {}
    }
}

fn figma(package: &mut Package, document: &mut Document) -> Result<(), String> {
    let meta = package.json("meta.json")?;
    let place = meta
        .as_ref()
        .and_then(|meta| meta.pointer("/client_meta/render_coordinates"));
    if let Some(place) = place.and_then(frame) {
        (document.width, document.height) = (place.width, place.height);
    }
    Ok(())
}

fn procreate(
    package: &mut Package,
    size: Option<(u32, u32)>,
    document: &mut Document,
) -> Result<(), String> {
    let Some(archive) = package.find("Document.archive", crate::package::MAX_TEXT)? else {
        return Ok(());
    };
    let (width, height) = match bplist::canvas_size(&archive) {
        Ok(sides) => sides,
        Err(error) => {
            eprintln!("design canvas size not read: {error}");
            return Ok(());
        }
    };
    // 画布可以转着存，小图是正着的，方向照小图。
    let turned = size.is_some_and(|(across, down)| (across > down) != (width > height));
    (document.width, document.height) = if turned {
        (height, width)
    } else {
        (width, height)
    };
    Ok(())
}
