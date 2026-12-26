//! GIMP 的 XCF。文件里没有整张图，把图层照顺序拼起来；格式里写着每层 64 × 64 的格子在哪里。

use std::cell::RefCell;
use std::io::Read;
use std::path::{Path, PathBuf};

use flate2::read::ZlibDecoder;

use crate::blend::Blend;
use crate::bytes::{Bytes, SHORT};
use crate::canvas::{paint, Deadline, Tile, Tiled, View};
use crate::compose::{self, from_light, Layers, Node};
use crate::document::{Document, Font, Kind, Layer, Picture, Rect, Target};
use crate::reader::Reader;
use crate::{fonts, Drawn};

/// GIMP 自己的上限是每边 524288。
const MAX_SIDE: u32 = 524_288;
const MAX_LAYERS: usize = 5000;
const TILE: u32 = 64;
/// 一项属性最多读这么大，文字图层的内容在属性里。
const MAX_PROPERTY: u64 = 4 * 1024 * 1024;

/// 一个颜色分量怎么存的。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sample {
    Byte,
    Short,
    Long,
    Half,
    Float,
    Double,
}

impl Sample {
    fn bytes(self) -> usize {
        match self {
            Self::Byte => 1,
            Self::Short | Self::Half => 2,
            Self::Long | Self::Float => 4,
            Self::Double => 8,
        }
    }
}

struct File {
    path: PathBuf,
    /// 位置是八个字节的（第 11 版起）。
    wide: bool,
    /// 多个字节的数大端存（第 12 版起），以前跟着机器，都是小端。
    big: bool,
    width: u32,
    height: u32,
    base: u32,
    sample: Sample,
    linear: bool,
    compression: u8,
    palette: Vec<u8>,
    dpi: Option<f64>,
    layers: Vec<Item>,
    nodes: Vec<Node>,
}

/// 一个图层或蒙版。
struct Item {
    place: Rect,
    /// 几个分量一个像素，按图层的类型。
    channels: usize,
    name: String,
    opacity: f32,
    visible: bool,
    mode: Blend,
    linear: bool,
    inside: bool,
    level: usize,
    group: bool,
    text: Option<String>,
    font: Option<Font>,
    pixels: u64,
    mask: Option<Box<Self>>,
}

pub fn is(head: &[u8]) -> bool {
    head.starts_with(b"gimp xcf ")
}

impl File {
    fn read(path: &Path) -> Result<Self, String> {
        let mut reader = Reader::open(path)?;
        let head = reader.at(0, 26)?;
        if !is(&head) {
            return Err("不是 XCF 文件".into());
        }
        let version = String::from_utf8_lossy(&head[9..13]);
        let version = version.trim_start_matches('v').trim_end_matches('\0');
        let version = version.parse::<u32>().unwrap_or(0);
        let mut bytes = Bytes(&head[14..]);
        let (width, height, base) = (bytes.u32()?, bytes.u32()?, bytes.u32()?);
        if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) || base > 2 {
            return Err(format!("画面尺寸不对（{width} × {height}）"));
        }
        let mut at = 26;
        let mut precision = 150;
        if version >= 4 {
            precision = Bytes(&reader.at(at, 4)?).u32()?;
            at += 4;
        }
        // 第 4 版的编号和后来的不一样。
        if version == 4 {
            precision = [150, 250, 300, 500, 600][precision.min(4) as usize];
        }
        let sample = match precision / 100 {
            1 => Sample::Byte,
            2 => Sample::Short,
            3 => Sample::Long,
            5 => Sample::Half,
            6 => Sample::Float,
            7 => Sample::Double,
            _ => return Err("不认得的颜色精度".into()),
        };
        let mut file = Self {
            path: path.to_path_buf(),
            wide: version >= 11,
            big: version >= 12,
            width,
            height,
            base,
            sample,
            linear: precision % 100 == 0,
            compression: 0,
            palette: Vec::new(),
            dpi: None,
            layers: Vec::new(),
            nodes: Vec::new(),
        };
        properties(&mut reader, &mut at, |kind, value| {
            let mut bytes = Bytes(value);
            match kind {
                1 => {
                    let count = bytes.u32()?.min(256) as usize;
                    file.palette = bytes.take(count * 3)?.to_vec();
                }
                17 => file.compression = bytes.u8()?,
                19 => file.dpi = Some(f32::from_be_bytes(bytes.array()?).into()),
                _ => {}
            }
            Ok(())
        })?;
        for _ in 0..MAX_LAYERS {
            let offset = file.offset(&mut reader, &mut at)?;
            if offset == 0 {
                break;
            }
            let layer = file.item(&mut reader, offset, true)?;
            file.layers.push(layer);
        }
        let nodes = file.layers.iter().map(|layer| Node {
            level: layer.level,
            group: layer.group,
            blend: layer.mode,
            opacity: layer.opacity,
            visible: layer.visible,
            clipped: false,
            linear: layer.linear,
            inside: layer.inside,
        });
        file.nodes = nodes.collect();
        Ok(file)
    }

    fn offset(&self, reader: &mut Reader, at: &mut u64) -> Result<u64, String> {
        let wide = if self.wide { 8 } else { 4 };
        let bytes = reader.at(*at, wide)?;
        *at += wide;
        let offset = if self.wide {
            Bytes(&bytes).u64()?
        } else {
            Bytes(&bytes).u32()?.into()
        };
        Ok(offset)
    }

    /// 一个图层，或者它的蒙版（少一个类型，多不了几项）。
    fn item(&self, reader: &mut Reader, start: u64, layer: bool) -> Result<Item, String> {
        let head = reader.at(start, 12)?;
        let mut head = Bytes(&head);
        let (width, height) = (head.u32()?, head.u32()?);
        if width > MAX_SIDE || height > MAX_SIDE {
            return Err("图层的尺寸不对".into());
        }
        let mut at = start + 8;
        let mut channels = 1;
        if layer {
            channels = [3, 4, 1, 2, 1, 2][head.u32()?.min(5) as usize];
            at += 4;
        }
        let (name, length) = reader.size(at, false)?;
        at = name + length;
        let name = reader.at(name, length.min(4096))?;
        let mut item = Item {
            place: Rect::new(0, 0, width, height),
            channels,
            name: String::from_utf8_lossy(&name)
                .trim_end_matches('\0')
                .to_string(),
            opacity: 1.0,
            visible: true,
            mode: Blend::Normal,
            linear: false,
            inside: false,
            level: 0,
            group: false,
            text: None,
            font: None,
            pixels: 0,
            mask: None,
        };
        let mut masked = true;
        let (mut blended, mut composed) = (0_i32, 0_i32);
        // 老文件里没有写的，除了正常和溶解都只画在下面有东西的地方。
        let mut covers = None;
        properties(reader, &mut at, |kind, value| {
            let mut bytes = Bytes(value);
            match kind {
                6 => item.opacity = bytes.u32()?.min(255) as f32 / 255.0,
                7 => item.mode = Blend::from_xcf(bytes.u32()?),
                8 => item.visible = bytes.u32()? != 0,
                11 => masked = bytes.u32()? != 0,
                15 => {
                    item.place.x = bytes.i32()?.into();
                    item.place.y = bytes.i32()?.into();
                }
                21 => read_text(value, &mut item)?,
                29 => item.group = true,
                30 => item.level = (value.len() / 4).saturating_sub(1),
                33 => item.opacity = f32::from_be_bytes(bytes.array()?).clamp(0.0, 1.0),
                35 => covers = Some(bytes.i32()?.abs()),
                36 => composed = bytes.i32()?,
                37 => blended = bytes.i32()?,
                _ => {}
            }
            Ok(())
        })?;
        // 负数是「自动」，绝对值是实际用的；1 是线性光。
        let space = match item.mode {
            Blend::Normal => composed,
            _ => blended,
        };
        item.linear = space.abs() == 1;
        let plain = matches!(
            item.mode,
            Blend::Normal | Blend::Dissolve | Blend::PassThrough
        );
        item.inside = covers.map_or(!plain, |covers| covers == 2);
        if item.opacity.is_nan() {
            item.opacity = 1.0;
        }
        item.pixels = self.offset(reader, &mut at)?;
        if layer {
            let mask = self.offset(reader, &mut at)?;
            if mask != 0 && masked {
                let mut mask = self.item(reader, mask, false)?;
                (mask.place.x, mask.place.y) = (item.place.x, item.place.y);
                item.mask = Some(Box::new(mask));
            }
        }
        Ok(item)
    }

    /// 图层每一格的内容在哪里，从左到右、从上到下。
    fn tiles(&self, reader: &mut Reader, item: &Item) -> Result<Vec<u64>, String> {
        let head = reader.at(item.pixels, 12)?;
        let bytes = Bytes(&head[8..]).u32()? as usize;
        if bytes != item.channels * self.sample.bytes() {
            return Err("图层的像素格式和说明不符".into());
        }
        let mut at = item.pixels + 12;
        // 第一层是原尺寸，后面几层是空的。
        let level = self.offset(reader, &mut at)?;
        let count = u64::from(item.place.width.div_ceil(TILE))
            * u64::from(item.place.height.div_ceil(TILE));
        let wide = if self.wide { 8 } else { 4 };
        let table = reader.at(level + 8, (count + 1) * wide)?;
        let table = table.chunks_exact(wide as usize);
        Ok(table
            .map(|bytes| {
                bytes
                    .iter()
                    .fold(0_u64, |sum, byte| sum << 8 | u64::from(*byte))
            })
            .collect())
    }

    /// 解开一格，换成 RGBA。最右和最下的格子可能不满 64。
    fn unpack(
        &self,
        reader: &mut Reader,
        item: &Item,
        (start, end): (u64, u64),
        (width, height): (usize, usize),
        rgba: &mut [u8],
    ) -> Result<(), String> {
        let sample = self.sample.bytes();
        let wide = item.channels * sample;
        let count = width * height;
        // 最后一格后面没有位置，按最坏的情况读。
        let most = (count * wide * 3 / 2 + 64) as u64;
        let end = if end > start { end } else { reader.length };
        let packed = reader.at(
            start,
            end.min(reader.length).saturating_sub(start).min(most),
        )?;
        let mut pixels = vec![0_u8; count * wide];
        match self.compression {
            0 => {
                let plain = packed.get(..pixels.len()).ok_or(SHORT)?;
                pixels.copy_from_slice(plain);
            }
            1 => unpack_runs(&packed, &mut pixels, wide, count)?,
            2 => ZlibDecoder::new(packed.as_slice())
                .read_exact(&mut pixels)
                .map_err(|_| SHORT)?,
            _ => return Err("不认得的压缩方式".into()),
        }
        for (at, pixel) in pixels.chunks_exact(wide).enumerate() {
            let value = |channel: usize| self.value(&pixel[channel * sample..][..sample]);
            let to = (at / width * TILE as usize + at % width) * 4;
            let to = &mut rgba[to..to + 4];
            let alpha = |channel: usize| {
                if item.channels > channel {
                    self.plain(&pixel[channel * sample..][..sample])
                } else {
                    255
                }
            };
            match (item.channels, self.base) {
                (3 | 4, _) => {
                    to.copy_from_slice(&[value(0), value(1), value(2), alpha(3)]);
                }
                (_, 2) if item.pixels != 0 && !self.palette.is_empty() => {
                    let index = usize::from(pixel[0]) * 3;
                    let color = self.palette.get(index..index + 3).unwrap_or(&[0; 3]);
                    to.copy_from_slice(&[color[0], color[1], color[2], alpha(1)]);
                }
                _ => to.copy_from_slice(&[value(0), value(0), value(0), alpha(1)]),
            }
        }
        Ok(())
    }

    /// 一个颜色分量换成 8 位的 sRGB。
    fn value(&self, bytes: &[u8]) -> u8 {
        if !self.linear {
            return self.plain(bytes);
        }
        (from_light(self.number(bytes)) * 255.0 + 0.5) as u8
    }

    /// 不管线性不线性，透明度和蒙版用。
    fn plain(&self, bytes: &[u8]) -> u8 {
        if self.sample == Sample::Byte {
            return bytes[0];
        }
        (self.number(bytes) * 255.0 + 0.5) as u8
    }

    fn number(&self, bytes: &[u8]) -> f32 {
        let mut eight = [0_u8; 8];
        let length = bytes.len();
        eight[8 - length..].copy_from_slice(bytes);
        if !self.big {
            eight[8 - length..].reverse();
        }
        let whole = u64::from_be_bytes(eight);
        let value = match self.sample {
            Sample::Byte => whole as f32 / 255.0,
            Sample::Short => whole as f32 / 65_535.0,
            Sample::Long => (whole as f64 / f64::from(u32::MAX)) as f32,
            Sample::Half => half(whole as u16),
            Sample::Float => f32::from_bits(whole as u32),
            Sample::Double => f64::from_bits(whole) as f32,
        };
        if value.is_nan() {
            0.0
        } else {
            value.clamp(0.0, 1.0)
        }
    }

    fn paint(&self, item: &Item, view: &View, deadline: Deadline) -> Result<Option<Tile>, String> {
        if item.place.is_empty() {
            return Ok(None);
        }
        let mut reader = Reader::open(&self.path)?;
        let tiles = self.tiles(&mut reader, item)?;
        let reader = RefCell::new(reader);
        let across = item.place.width.div_ceil(TILE);
        let mut rows = Tiled::new(item.place.width, TILE, |column, row, rgba: &mut [u8]| {
            let side = |at: u32, length: u32| (length - at * TILE).min(TILE) as usize;
            let index = (row * across + column) as usize;
            let size = (side(column, item.place.width), side(row, item.place.height));
            let part = (tiles[index], tiles[index + 1]);
            self.unpack(&mut reader.borrow_mut(), item, part, size, rgba)
        });
        paint(&mut rows, item.place, view, deadline)
    }

    /// 蒙版铺满画布，图层以外的地方是 0。
    fn cover(
        &self,
        item: &Item,
        view: &View,
        deadline: Deadline,
    ) -> Result<Option<Vec<u8>>, String> {
        let Some(mask) = &item.mask else {
            return Ok(None);
        };
        let mut cover = vec![0; view.pixels()];
        if let Some(tile) = self.paint(mask, view, deadline)? {
            let wide = tile.width as usize;
            for (line, source) in tile.rgba.chunks_exact(wide * 4).enumerate() {
                let from = (tile.y as usize + line) * view.width as usize + tile.x as usize;
                let to = &mut cover[from..from + wide];
                for (to, pixel) in to.iter_mut().zip(source.chunks_exact(4)) {
                    *to = pixel[0];
                }
            }
        }
        Ok(Some(cover))
    }
}

/// 十六位的浮点数。
fn half(bits: u16) -> f32 {
    let sign = if bits >> 15 == 1 { -1.0 } else { 1.0 };
    let (power, rest) = (i32::from(bits >> 10 & 31), f32::from(bits & 1023));
    sign * match power {
        0 => rest * 2_f32.powi(-24),
        31 => 1.0,
        _ => (1.0 + rest / 1024.0) * 2_f32.powi(power - 15),
    }
}

/// 一项一项的属性，编号 0 是最后一项。
fn properties(
    reader: &mut Reader,
    at: &mut u64,
    mut read: impl FnMut(u32, &[u8]) -> Result<(), String>,
) -> Result<(), String> {
    loop {
        let kind = Bytes(&reader.at(*at, 4)?).u32()?;
        let (start, length) = reader.size(*at + 4, false)?;
        *at = start + length;
        if kind == 0 {
            return Ok(());
        }
        // 老版本的 GIMP 把颜色表的长度写错了，照个数算。
        if kind == 1 {
            let count = Bytes(&reader.at(start, 4)?).u32()?;
            *at = start + 4 + u64::from(count.min(256)) * 3;
            read(kind, &reader.at(start, *at - start)?)?;
        } else if length <= MAX_PROPERTY {
            read(kind, &reader.at(start, length)?)?;
        }
    }
}

/// 附带数据里的文字图层：`(text "……")`、`(markup "……")` 和 `(font "……")`。
fn read_text(value: &[u8], item: &mut Item) -> Result<(), String> {
    let mut bytes = Bytes(value);
    while !bytes.0.is_empty() {
        let name = bytes.block()?;
        bytes.u32()?;
        let data = bytes.block()?;
        if name != b"gimp-text-layer\0" {
            continue;
        }
        let data = String::from_utf8_lossy(data);
        let text = quoted(&data, "text").or_else(|| {
            // 带标记的去掉尖括号里的。
            let mut inside = false;
            let mut text = quoted(&data, "markup")?;
            text.retain(|letter| {
                let was = inside;
                inside = (inside || letter == '<') && letter != '>';
                !was && !inside
            });
            Some(
                text.replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&amp;", "&"),
            )
        });
        item.text = Some(text.unwrap_or_default());
        item.font = quoted(&data, "font").and_then(|name| font(&name));
    }
    Ok(())
}

fn quoted(data: &str, key: &str) -> Option<String> {
    let start = data.find(&format!("({key} \""))? + key.len() + 3;
    let mut text = String::new();
    let mut letters = data[start..].chars();
    while let Some(letter) = letters.next() {
        match letter {
            '"' => break,
            '\\' => match letters.next()? {
                'n' => text.push('\n'),
                't' => text.push('\t'),
                other => text.push(other),
            },
            _ => text.push(letter),
        }
    }
    Some(text)
}

/// GIMP 把字族和字重写在一起，后面认得的几个词是字重。
fn font(name: &str) -> Option<Font> {
    const STYLES: &[&str] = &[
        "Thin",
        "Light",
        "Ultra-Light",
        "Extra-Light",
        "Semi-Light",
        "Regular",
        "Book",
        "Medium",
        "Semi-Bold",
        "Bold",
        "Ultra-Bold",
        "Extra-Bold",
        "Heavy",
        "Black",
        "Italic",
        "Oblique",
        "Condensed",
        "Semi-Condensed",
        "Expanded",
    ];
    let name = name.trim().trim_end_matches(',');
    let words = name.split(' ').collect::<Vec<_>>();
    let styles = words.iter().rev();
    let styles = styles.take_while(|word| STYLES.contains(word)).count();
    let (family, style) = words.split_at(words.len() - styles.min(words.len() - 1));
    fonts::with_family(name, &family.join(" "), &style.join(" "))
}

/// GIMP 的 RLE：每个字节位各压一遍。小于 127 重复几次，大于 128 是原样几个，127 和 128 后面跟两个字节的个数。
fn unpack_runs(packed: &[u8], pixels: &mut [u8], wide: usize, count: usize) -> Result<(), String> {
    let mut bytes = Bytes(packed);
    for part in 0..wide {
        let mut at = 0;
        while at < count {
            let head = usize::from(bytes.u8()?);
            let (length, repeated) = match head {
                0..=126 => (head + 1, true),
                127 => (usize::from(bytes.u16()?), true),
                128 => (usize::from(bytes.u16()?), false),
                _ => (256 - head, false),
            };
            if length == 0 || length > count - at {
                return Err("图层的像素损坏".into());
            }
            let plain = if repeated {
                &[bytes.u8()?]
            } else {
                bytes.take(length)?
            };
            for step in 0..length {
                let value = plain[if repeated { 0 } else { step }];
                pixels[(at + step) * wide + part] = value;
            }
            at += length;
        }
    }
    Ok(())
}

impl Layers for File {
    fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    fn tile(&self, index: usize, view: &View, deadline: Deadline) -> Result<Option<Tile>, String> {
        let item = &self.layers[index];
        let Some(mut tile) = self.paint(item, view, deadline)? else {
            return Ok(None);
        };
        if let Some(mask) = self.cover(item, view, deadline)? {
            let wide = tile.width as usize;
            for (line, pixels) in tile.rgba.chunks_exact_mut(wide * 4).enumerate() {
                let from = (tile.y as usize + line) * view.width as usize + tile.x as usize;
                compose::fade(pixels, &mask[from..from + wide]);
            }
        }
        Ok(Some(tile))
    }

    fn group_mask(
        &self,
        index: usize,
        view: &View,
        deadline: Deadline,
    ) -> Result<Option<Vec<u8>>, String> {
        self.cover(&self.layers[index], view, deadline)
    }
}

pub fn open(path: &Path) -> Result<Document, String> {
    let file = File::read(path)?;
    let mut document = Document {
        format: "XCF",
        tool: Some("GIMP"),
        width: file.width,
        height: file.height,
        color_mode: Some(["RGB", "灰度", "索引"][file.base as usize]),
        dpi: file.dpi,
        picture: Picture::Full,
        ..Document::default()
    };
    for (index, item) in file.layers.iter().enumerate() {
        let kind = match (item.group, &item.text) {
            (true, _) => Kind::Group,
            (_, Some(_)) => Kind::Text,
            _ => Kind::Pixel,
        };
        let mut layer = Layer::new(index, &item.name, item.level, kind);
        layer.blend = item.mode;
        layer.opacity = item.opacity;
        layer.visible = item.visible;
        layer.drawable = !item.place.is_empty();
        layer.text = item.text.clone();
        document.fonts.extend(item.font.clone());
        document.layers.push(layer);
    }
    if file.layers.is_empty() {
        document.picture = Picture::None;
        document.reason = Some("文件里没有图层".into());
    }
    Ok(document)
}

pub fn draw(path: &Path, target: &Target, edge: u32, deadline: Deadline) -> Result<Drawn, String> {
    let file = File::read(path)?;
    let place = Rect::new(0, 0, file.width, file.height);
    let canvas = match target {
        Target::Whole if file.layers.is_empty() => return Err("文件里没有图层".into()),
        Target::Whole => compose::whole(&file, place, edge, deadline)?,
        Target::Board(_) => return Err("没有这个画板".into()),
        Target::Layer(id) => {
            let index = id.parse().map_err(|_| "没有这个图层")?;
            compose::alone(&file, index, place, edge, deadline)?
        }
    };
    Ok(Drawn {
        canvas,
        width: place.width,
        height: place.height,
    })
}
