//! Krita 的 KRA 和通用的 OpenRaster（ORA）：整张是里面存好的 PNG，图层照 XML 列出来。
//!
//! ORA 的图层就是 PNG，KRA 的是一格一格 64 × 64 压着的像素，8 位和 16 位的 RGB、灰度能单独画。

use std::collections::HashMap;
use std::path::Path;

use roxmltree::{Document as Xml, Node};

use crate::blend::Blend;
use crate::canvas::{paint, Canvas, Deadline, Tile, Tiled, View};
use crate::compose;
use crate::document::{Document, Kind, Layer, Picture, Rect, Target};
use crate::package::{Package, MAX_PICTURE, MAX_TEXT};
use crate::{fonts, images, Drawn};

/// 每边最多这么长。
const MAX_SIDE: u32 = 100_000;
/// 图层最多这么多。
const MAX_LAYERS: usize = 5000;

/// 一个图层的像素在包里的哪里。
#[derive(Clone, Default)]
struct Stored {
    file: String,
    x: i64,
    y: i64,
    space: String,
    /// 透明度蒙版，几层叠在一起。
    masks: Vec<Self>,
}

struct Painting {
    document: Document,
    /// 和 `document.layers` 一一对应。
    stored: Vec<Stored>,
    package: Package,
    picture: Option<Vec<u8>>,
}

/// 文件头有 DOCTYPE 的 XML。自己定义实体的不读：几百 KB 能展开成几百 GB。
fn parse(text: &str) -> Result<Xml<'_>, String> {
    if text.contains("<!ENTITY") {
        return Err("里面定义了实体".into());
    }
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    Xml::parse_with_options(text, options).map_err(|error| error.to_string())
}

fn load(path: &Path, kra: bool) -> Result<Painting, String> {
    let mut package = Package::open(path)?;
    let list = if kra { "maindoc.xml" } else { "stack.xml" };
    let xml = package.find(list, MAX_TEXT)?;
    let xml = xml.ok_or_else(|| format!("文件里没有 {list}，打不开"))?;
    let text = String::from_utf8_lossy(&xml).into_owned();
    let xml = parse(&text);
    let xml = xml.map_err(|error| format!("{list} 损坏（{error}）"))?;
    let tag = if kra { "IMAGE" } else { "image" };
    let image = xml.descendants().find(|node| node.tag_name().name() == tag);
    let image = image.ok_or_else(|| format!("{list} 里没有画面"))?;
    let side = |long: &str, short: &str| {
        let side = image.attribute(if kra { long } else { short });
        side.and_then(|side| side.parse::<u32>().ok()).unwrap_or(0)
    };
    let (width, height) = (side("width", "w"), side("height", "h"));
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return Err(format!("画面尺寸不对（{width} × {height}）"));
    }
    let number = |key: &str| image.attribute(key)?.replace(',', ".").parse::<f64>().ok();
    let mut painting = Painting {
        document: Document {
            format: if kra { "KRA" } else { "ORA" },
            tool: kra.then_some("Krita"),
            width,
            height,
            // KRA 写的就是每英寸多少点；ORA 也是。
            dpi: number(if kra { "x-res" } else { "xres" }),
            color_mode: match image.attribute("colorspacename") {
                Some(space) => color_mode(space),
                None => (!kra).then_some("RGB"),
            },
            ..Document::default()
        },
        stored: Vec::new(),
        picture: package.picture(&["mergedimage.png"])?,
        package,
    };
    if kra {
        let folder = image.attribute("name").unwrap_or_default().to_string();
        painting.kra_layers(image, &folder, 0);
        painting.read_shapes();
    } else {
        for stack in image.children().filter(|node| node.has_tag_name("stack")) {
            painting.ora_layers(stack, 0, (0, 0));
        }
    }
    painting.choose_picture()?;
    Ok(painting)
}

fn color_mode(space: &str) -> Option<&'static str> {
    Some(match space {
        space if space.starts_with("RGB") => "RGB",
        space if space.starts_with("GRAY") => "灰度",
        space if space.starts_with("CMYK") => "CMYK",
        space if space.starts_with("LAB") => "Lab",
        space if space.starts_with("XYZ") => "XYZ",
        space if space.starts_with("YCbCr") => "YCbCr",
        _ => return None,
    })
}

impl Painting {
    /// 有整张的用整张，没有的用小图。
    fn choose_picture(&mut self) -> Result<(), String> {
        let read = |bytes: &Option<Vec<u8>>| {
            let size = images::size(bytes.as_deref()?);
            size.map_err(|error| eprintln!("design picture not used: {error}"))
                .ok()
        };
        let whole = (self.document.width, self.document.height);
        if read(&self.picture) == Some(whole) {
            self.document.picture = Picture::Full;
            return Ok(());
        }
        self.picture = self
            .package
            .picture(&["preview.png", "Thumbnails/thumbnail.png"])?;
        if read(&self.picture).is_some() {
            self.document.picture = Picture::Preview;
            self.document.reason = Some("文件里没有存整张图，画的是自带的小图".into());
        } else {
            self.picture = None;
            self.document.reason = Some("文件里没有存整张图，也没有小图".into());
        }
        Ok(())
    }

    fn push(&mut self, layer: Layer, stored: Stored) {
        self.document.layers.push(layer);
        self.stored.push(stored);
    }

    fn ora_layers(&mut self, stack: Node, level: usize, (x, y): (i64, i64)) {
        for node in stack.children().filter(Node::is_element) {
            if self.stored.len() >= MAX_LAYERS || level > compose::MAX_LEVEL {
                return;
            }
            let field = |key: &str| node.attribute(key).unwrap_or_default();
            let group = node.has_tag_name("stack");
            if !group && !node.has_tag_name("layer") {
                continue;
            }
            let kind = if group { Kind::Group } else { Kind::Pixel };
            let mut layer = Layer::new(self.stored.len(), field("name"), level, kind);
            layer.opacity = field("opacity").parse().unwrap_or(1.0);
            layer.visible = field("visibility") != "hidden";
            layer.blend = Blend::from_word(field("composite-op"));
            let file = field("src").to_string();
            layer.drawable = file.to_lowercase().ends_with(".png");
            let place = |key: &str| field(key).parse::<i64>().unwrap_or(0);
            let at = (x + place("x"), y + place("y"));
            let stored = Stored {
                file,
                x: at.0,
                y: at.1,
                ..Stored::default()
            };
            self.push(layer, stored);
            if group {
                self.ora_layers(node, level + 1, at);
            }
        }
    }

    fn kra_layers(&mut self, parent: Node, folder: &str, level: usize) {
        let lists = parent.children().filter(|node| node.has_tag_name("layers"));
        let nodes = lists.flat_map(|list| list.children().filter(Node::is_element));
        for node in nodes {
            if self.stored.len() >= MAX_LAYERS || level > compose::MAX_LEVEL {
                return;
            }
            let field = |key: &str| node.attribute(key).unwrap_or_default();
            let kind = match field("nodetype") {
                "grouplayer" => Kind::Group,
                "paintlayer" => Kind::Pixel,
                "shapelayer" => Kind::Shape,
                "adjustmentlayer" | "generatorlayer" => Kind::Adjustment,
                _ => Kind::Other,
            };
            let mut layer = Layer::new(self.stored.len(), field("name"), level, kind);
            layer.opacity = field("opacity").parse::<f32>().unwrap_or(255.0) / 255.0;
            layer.visible = field("visible") != "0";
            layer.blend = Blend::from_word(field("compositeop"));
            if kind == Kind::Group && field("passthrough") == "1" {
                layer.blend = Blend::PassThrough;
            }
            layer.drawable = kind == Kind::Pixel && pixel_kind(field("colorspacename")).is_some();
            let stored = |node: Node| {
                let field = |key: &str| node.attribute(key).unwrap_or_default();
                Stored {
                    file: format!("{folder}/layers/{}", field("filename")),
                    x: field("x").parse().unwrap_or(0),
                    y: field("y").parse().unwrap_or(0),
                    space: field("colorspacename").to_string(),
                    masks: Vec::new(),
                }
            };
            let mut own = stored(node);
            let masks = node.children().filter(|node| node.has_tag_name("masks"));
            let masks = masks.flat_map(|list| list.children().filter(Node::is_element));
            own.masks = masks
                .filter(|mask| mask.attribute("nodetype") == Some("transparencymask"))
                .filter(|mask| mask.attribute("visible") != Some("0"))
                .map(stored)
                .collect();
            self.push(layer, own);
            if kind == Kind::Group {
                self.kra_layers(node, folder, level + 1);
            }
        }
    }

    /// 矢量图层是一份 SVG，里面有文字的算文字图层。
    fn read_shapes(&mut self) {
        for (layer, stored) in self.document.layers.iter_mut().zip(&self.stored) {
            if layer.kind != Kind::Shape {
                continue;
            }
            let name = format!("{}.shapelayer/content.svg", stored.file);
            let svg = match self.package.find(&name, 4 * 1024 * 1024) {
                Ok(Some(svg)) => svg,
                Ok(None) => continue,
                Err(error) => {
                    eprintln!("design shape layer skipped: {error}");
                    continue;
                }
            };
            let text = String::from_utf8_lossy(&svg);
            let svg = match parse(&text) {
                Ok(svg) => svg,
                Err(error) => {
                    eprintln!("design shape layer skipped: {error}");
                    continue;
                }
            };
            let mut words = Vec::new();
            for node in svg.descendants() {
                if node.tag_name().name() == "text" {
                    let parts = node.descendants().filter(Node::is_text);
                    let parts = parts.filter_map(|part| part.text());
                    words.push(parts.collect::<String>().trim().to_string());
                }
                let style = node.attribute("style").unwrap_or_default().split(';');
                let styled = style.filter_map(|part| part.trim().strip_prefix("font-family:"));
                let names = node.attribute("font-family").into_iter().chain(styled);
                for name in names.flat_map(|names| names.split(',')) {
                    let name = name.trim().trim_matches(['\'', '"']);
                    self.document
                        .fonts
                        .extend(fonts::with_family(name, name, ""));
                }
            }
            if !words.is_empty() {
                layer.kind = Kind::Text;
                layer.text = Some(words.join("\n"));
            }
        }
    }

    fn draw_layer(&mut self, id: &str, edge: u32, deadline: Deadline) -> Result<Drawn, String> {
        let index = id.parse::<usize>().ok();
        let index = index.filter(|index| *index < self.stored.len());
        let index = index.ok_or("没有这个图层")?;
        if !self.document.layers[index].drawable {
            return Err("这个图层不能单独画".into());
        }
        let stored = self.stored[index].clone();
        let whole = self.document.whole();
        let view = View::fit(whole, edge);
        let mut canvas = Canvas::new(view.width, view.height);
        let tile = if self.document.format == "ORA" {
            let bytes = self.package.find(&stored.file, MAX_PICTURE)?;
            let bytes = bytes.ok_or("文件里少了这个图层的图")?;
            let (width, height) = images::size(&bytes)?;
            let place = Rect::new(stored.x, stored.y, width, height);
            let mut rows = images::rows(&bytes, width)?;
            paint(rows.as_mut(), place, &view, deadline)?
        } else {
            let kind = pixel_kind(&stored.space).ok_or("这个图层不能单独画")?;
            self.paint_tiles(&stored, kind, &view, deadline)?
        };
        if let Some(tile) = tile {
            canvas.place(tile);
        }
        for mask in &stored.masks {
            let mask = Stored {
                file: format!("{}.pixelselection", mask.file),
                ..mask.clone()
            };
            let tile = self.paint_tiles(&mask, Pixel::Cover, &view, deadline)?;
            // 蒙版画出来是灰的，铺满整个画面。
            if let Some(tile) = tile {
                let cover = tile.rgba.chunks_exact(4).map(|pixel| pixel[0]);
                compose::fade(&mut canvas.rgba, &cover.collect::<Vec<_>>());
            }
        }
        Ok(Drawn {
            canvas,
            width: whole.width,
            height: whole.height,
        })
    }

    fn paint_tiles(
        &mut self,
        stored: &Stored,
        kind: Pixel,
        view: &View,
        deadline: Deadline,
    ) -> Result<Option<Tile>, String> {
        let bytes = self.package.find(&stored.file, MAX_PICTURE)?;
        let bytes = bytes.ok_or("文件里少了这个图层的像素")?;
        let default = self
            .package
            .find(&format!("{}.defaultpixel", stored.file), 64)?
            .unwrap_or_default();
        let tiles = Tiles::read(&bytes, kind, &default)?;
        let whole = self.document.whole();
        // 从画面左上角所在的那一格排起，格子的边总在 64 的倍数上。
        let edge = i64::from(TILE);
        let first = |from: i64| (-from).div_euclid(edge);
        let (column, row) = (first(stored.x), first(stored.y));
        let (x, y) = (stored.x + column * edge, stored.y + row * edge);
        let place = Rect::new(x, y, whole.width + (-x) as u32, whole.height + (-y) as u32);
        let mut rows = Tiled::new(place.width, TILE, |across, down, rgba: &mut [u8]| {
            tiles.fill(column + i64::from(across), row + i64::from(down), rgba)
        });
        paint(&mut rows, place, view, deadline)
    }
}

/// Krita 的一格是 64 × 64。
const TILE: u32 = 64;

/// 像素怎么存的。
#[derive(Clone, Copy, PartialEq)]
enum Pixel {
    Rgb8,
    Rgb16,
    Gray8,
    Gray16,
    /// 蒙版，一个字节。
    Cover,
}

fn pixel_kind(space: &str) -> Option<Pixel> {
    Some(match space {
        "RGBA" => Pixel::Rgb8,
        "RGBA16" => Pixel::Rgb16,
        "GRAYA" => Pixel::Gray8,
        "GRAYA16" => Pixel::Gray16,
        _ => return None,
    })
}

impl Pixel {
    fn bytes(self) -> usize {
        match self {
            Self::Rgb8 => 4,
            Self::Rgb16 => 8,
            Self::Gray8 => 2,
            Self::Gray16 => 4,
            Self::Cover => 1,
        }
    }

    /// RGB 存的次序是蓝绿红，16 位的低字节在前。
    fn rgba(self, pixel: &[u8]) -> [u8; 4] {
        match self {
            Self::Rgb8 => [pixel[2], pixel[1], pixel[0], pixel[3]],
            Self::Rgb16 => [pixel[5], pixel[3], pixel[1], pixel[7]],
            Self::Gray8 => [pixel[0], pixel[0], pixel[0], pixel[1]],
            Self::Gray16 => [pixel[1], pixel[1], pixel[1], pixel[3]],
            Self::Cover => [pixel[0], pixel[0], pixel[0], 255],
        }
    }
}

struct Tiles<'a> {
    kind: Pixel,
    outside: [u8; 4],
    /// 第几列第几行的一格，内容还压着。
    found: HashMap<(i64, i64), &'a [u8]>,
}

impl<'a> Tiles<'a> {
    /// 开头几行字说明格子多大，后面每格一行位置加上内容。
    fn read(bytes: &'a [u8], kind: Pixel, default: &[u8]) -> Result<Self, String> {
        let mut rest = bytes;
        let mut count = 0_usize;
        while let Some(line) = line(&mut rest) {
            let (key, value) = line.split_once(' ').unwrap_or_default();
            let value = value.trim().parse::<usize>().unwrap_or(0);
            match key {
                "TILEWIDTH" | "TILEHEIGHT" if value != TILE as usize => {
                    return Err("图层的格子不是认得的大小".into())
                }
                "PIXELSIZE" if value != kind.bytes() => {
                    return Err("图层的像素格式和说明不符".into())
                }
                "DATA" => {
                    count = value;
                    break;
                }
                _ => {}
            }
        }
        let mut found = HashMap::new();
        for _ in 0..count {
            let Some(line) = line(&mut rest) else {
                break;
            };
            let mut parts = line.split(',');
            let mut number = || parts.next()?.trim().parse::<i64>().ok();
            let (x, y) = (number(), number());
            parts.next();
            let size = parts.next().and_then(|size| size.trim().parse().ok());
            let (Some(x), Some(y), Some(size)) = (x, y, size) else {
                return Err("图层的像素损坏".into());
            };
            let (tile, after) = rest.split_at_checked(size).ok_or(crate::bytes::SHORT)?;
            rest = after;
            let edge = i64::from(TILE);
            found.insert((x.div_euclid(edge), y.div_euclid(edge)), tile);
        }
        let outside = match default.len() == kind.bytes() {
            true => kind.rgba(default),
            false => [0, 0, 0, if kind == Pixel::Cover { 255 } else { 0 }],
        };
        Ok(Self {
            kind,
            outside,
            found,
        })
    }

    fn fill(&self, column: i64, row: i64, rgba: &mut [u8]) -> Result<(), String> {
        let Some(tile) = self.found.get(&(column, row)) else {
            for pixel in rgba.chunks_exact_mut(4) {
                pixel.copy_from_slice(&self.outside);
            }
            return Ok(());
        };
        let count = (TILE * TILE) as usize;
        let wide = self.kind.bytes();
        let (packed, content) = tile.split_first().ok_or(crate::bytes::SHORT)?;
        let mut pixel = [0_u8; 8];
        if *packed == 0 {
            let whole = content.chunks_exact(wide).take(count);
            for (to, from) in rgba.chunks_exact_mut(4).zip(whole) {
                to.copy_from_slice(&self.kind.rgba(from));
            }
            return Ok(());
        }
        // 压之前把同一个字节位的排在一起。
        let planes = unpack_lzf(content, count * wide)?;
        for (at, to) in rgba.chunks_exact_mut(4).enumerate() {
            for (part, byte) in pixel[..wide].iter_mut().enumerate() {
                *byte = planes[part * count + at];
            }
            to.copy_from_slice(&self.kind.rgba(&pixel[..wide]));
        }
        Ok(())
    }
}

/// 取一行文字，后面的留在 `rest`。
fn line<'a>(rest: &mut &'a [u8]) -> Option<&'a str> {
    let end = rest.iter().take(256).position(|byte| *byte == b'\n')?;
    let line = std::str::from_utf8(&rest[..end]).ok()?;
    *rest = &rest[end + 1..];
    Some(line)
}

/// LZF：小于 32 的后面是原样的几个字节，别的是往回多少、重复多长。
fn unpack_lzf(packed: &[u8], size: usize) -> Result<Vec<u8>, String> {
    let broken = || "图层的像素损坏".to_string();
    let mut bytes = packed.iter().copied();
    let mut next = || bytes.next().map(usize::from);
    let mut out = Vec::with_capacity(size);
    while out.len() < size {
        let head = next().ok_or_else(broken)?;
        if head < 32 {
            for _ in 0..=head {
                out.push(next().ok_or_else(broken)? as u8);
            }
            continue;
        }
        let mut length = head >> 5;
        if length == 7 {
            length += next().ok_or_else(broken)?;
        }
        let back = ((head & 31) << 8) + next().ok_or_else(broken)? + 1;
        let from = out.len().checked_sub(back).ok_or_else(broken)?;
        for at in from..from + length + 2 {
            out.push(out[at]);
        }
    }
    out.truncate(size);
    Ok(out)
}

pub fn open(path: &Path, kra: bool) -> Result<Document, String> {
    Ok(load(path, kra)?.document)
}

pub fn draw(
    path: &Path,
    kra: bool,
    target: &Target,
    edge: u32,
    deadline: Deadline,
) -> Result<Drawn, String> {
    let mut painting = load(path, kra)?;
    if let Target::Layer(id) = target {
        return painting.draw_layer(id, edge, deadline);
    }
    let picture = painting.picture.as_deref();
    let picture = picture.ok_or("文件里没有存整张图，也没有小图")?;
    images::draw_preview(&painting.document, picture, target, edge, deadline)
}
