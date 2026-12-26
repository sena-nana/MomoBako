//! PSD 和 PSB。整张画文件里存着的合并图；没存的把图层拼起来。单个图层照它的通道和蒙版画。

mod color;
mod descriptor;
mod engine;
mod layers;
mod plane;

use std::path::{Path, PathBuf};

use color::{Converter, Cover, Mode, Pixels};
use layers::{Contents, Mask, Record, Section};
use plane::{row_bytes, Packed, Plane};

use crate::blend::Blend;
use crate::bytes::{Bytes, SHORT};
use crate::canvas::{draw as draw_rows, paint, Canvas, Deadline, Rows, Tile, View};
use crate::compose::{self, Layers, Node};
use crate::document::{Board, Document, Kind, Layer, Picture, Rect, Target};
use crate::reader::Reader;
use crate::{fonts, links, Drawn};

pub use plane::unpack_bits;

const EMPTY: &str = "文件里没有存整张图，也没有画得出来的图层";

/// PSB 每边最多这么长，格式里定的。
const MAX_SIDE: u32 = 300_000;
/// 一项图像资源最多读这么大，色彩配置一般几兆。
const MAX_RESOURCE: u64 = 32 * 1024 * 1024;
/// 按图层拼出来的图没算样式和调整图层时说的。
const COMPOSED: &str = "文件里没有存整张图，画面是用图层拼的，图层样式和调整图层没有算进去";

struct File {
    path: PathBuf,
    large: bool,
    channels: u16,
    width: u32,
    height: u32,
    depth: u16,
    converter: Converter,
    dpi: Option<f64>,
    /// 存着合并图。
    merged: bool,
    image: u64,
    length: u64,
    contents: Contents,
    /// 从上到下，和 `nodes` 一一对应：第几条记录。
    order: Vec<usize>,
    nodes: Vec<Node>,
}

impl File {
    fn read(path: &Path) -> Result<Self, String> {
        let mut reader = Reader::open(path)?;
        let head = reader.at(0, 26)?;
        let mut head = Bytes(&head);
        if head.take(4)? != b"8BPS" {
            return Err("不是 PSD 文件".into());
        }
        let large = match head.u16()? {
            1 => false,
            2 => true,
            _ => return Err("不认得的 PSD 版本".into()),
        };
        head.take(6)?;
        let channels = head.u16()?;
        let (height, width) = (head.u32()?, head.u32()?);
        let depth = head.u16()?;
        let mode = Mode::from_code(head.u16()?).ok_or("不认得的色彩模式")?;
        if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
            return Err(format!("画面尺寸不对（{width} × {height}）"));
        }
        if !matches!(depth, 1 | 8 | 16 | 32) || channels == 0 || channels > 56 {
            return Err("PSD 的位数或通道数不对".into());
        }
        let (table, length) = reader.size(26, false)?;
        let palette = reader.at(table, length.min(768))?;
        let (start, length) = reader.size(table + length, false)?;
        let resources = Resources::read(&mut reader, start, start + length);
        let (start, size) = reader.size(start + length, large)?;
        let contents = layers::read(&mut reader, start, size, large)?;
        let profile = resources.profile.as_deref();
        let mut file = Self {
            path: path.to_path_buf(),
            large,
            channels,
            width,
            height,
            depth,
            converter: Converter::new(mode, depth, &palette, profile),
            dpi: resources.dpi,
            merged: true,
            image: start + size,
            length: reader.length,
            contents,
            order: Vec::new(),
            nodes: Vec::new(),
        };
        let stored = file.has_merged(&mut reader);
        file.merged = stored && (resources.merged || !file.composable());
        file.arrange();
        Ok(file)
    }

    /// 文件末尾真有合并图，没有被截断。
    fn has_merged(&self, reader: &mut Reader) -> bool {
        let Ok(bytes) = reader.at(self.image, 2) else {
            return false;
        };
        let row = row_bytes(self.width, self.depth) as u64;
        let rows = u64::from(self.height) * u64::from(self.channels);
        let least = match u16::from_be_bytes([bytes[0], bytes[1]]) {
            0 => rows * row,
            1 => rows * if self.large { 4 } else { 2 },
            2 | 3 => 2,
            _ => return false,
        };
        self.image + 2 + least <= self.length
    }

    /// 从上到下排好，算出每个图层在第几层。文件里是从下往上，文件夹的底在最前面。
    fn arrange(&mut self) {
        let mut level = 0_usize;
        for (index, record) in self.contents.records.iter().enumerate().rev() {
            if record.section == Section::End {
                level = level.saturating_sub(1);
                continue;
            }
            let group = record.section == Section::Group;
            let fill = f32::from(record.fill.unwrap_or(255)) / 255.0;
            self.order.push(index);
            self.nodes.push(Node {
                level,
                group,
                blend: record.blend.unwrap_or(Blend::Normal),
                opacity: f32::from(record.opacity) / 255.0 * fill,
                visible: !record.hidden,
                clipped: record.clipped,
                // 32 位的文件，Photoshop 按线性光混合。
                linear: self.depth == 32,
                inside: false,
            });
            level += usize::from(group);
        }
    }

    fn whole(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }

    fn drawable(&self, record: &Record) -> bool {
        if record.section != Section::Layer {
            return false;
        }
        let colors = self.colors(record);
        (!record.place.is_empty() && !colors.is_empty())
            || (record.solid.is_some() && !record.vector)
    }

    /// 有没有拼得出整张的图层。
    fn composable(&self) -> bool {
        let mut records = self.contents.records.iter();
        records.any(|record| self.drawable(record))
    }

    /// 图层的颜色通道，缺了一个就是空的。
    fn colors(&self, record: &Record) -> Vec<Packed> {
        let count = self.converter.mode.channels(self.channels);
        let colors = (0..count).map(|id| self.channel(record, id as i16, record.place));
        colors.collect::<Option<Vec<_>>>().unwrap_or_default()
    }

    fn channel(&self, record: &Record, id: i16, place: Rect) -> Option<Packed> {
        let channel = record.channels.iter().find(|channel| channel.id == id)?;
        (channel.length > 2 && place.width <= MAX_SIDE && place.height <= MAX_SIDE).then_some(
            Packed {
                // 压缩方式要读文件才知道，见 `opened`。
                compression: u16::MAX,
                start: channel.start + 2,
                end: channel.start + channel.length,
                width: place.width,
                height: place.height,
                depth: self.depth,
                index: 0,
                count: 1,
                large: self.large,
            },
        )
    }

    /// 补上通道开头写着的压缩方式。
    fn opened(&self, packed: &mut Packed) -> Result<(), String> {
        packed.compression = compression(&self.path, packed.start - 2)?;
        Ok(())
    }

    fn merged_rows(&self) -> Result<Pixels<'_>, String> {
        let compression = compression(&self.path, self.image)?;
        let packed = |index: u16| Packed {
            compression,
            start: self.image + 2,
            end: self.length,
            width: self.width,
            height: self.height,
            depth: self.depth,
            index: index.into(),
            count: self.channels.into(),
            large: self.large,
        };
        let count = self.converter.mode.channels(self.channels);
        if self.channels < count {
            return Err("PSD 的通道数不对".into());
        }
        let colors = (0..count).map(packed).collect::<Vec<_>>();
        let alpha = self.contents.merged_alpha && self.channels > count;
        let alpha = alpha.then(|| packed(count));
        let on_white = alpha.is_some() && self.on_white(&colors, alpha)?;
        Pixels::new(&self.path, &self.converter, &colors, alpha, on_white)
    }

    /// 半透明的地方是不是掺了白。Photoshop 会掺，掺过的颜色不会比「白乘上透明的部分」更暗；
    /// 有的软件直接存原来的颜色。抽几行看有没有更暗的。
    fn on_white(&self, colors: &[Packed], alpha: Option<Packed>) -> Result<bool, String> {
        // 换过颜色的不好比，都按 Photoshop 的来。
        if self.converter.mode != Mode::Rgb {
            return Ok(true);
        }
        let mut rows = Pixels::new(&self.path, &self.converter, colors, alpha, false)?;
        let mut line = vec![0; self.width as usize * 4];
        let (mut seen, mut darker) = (0_u64, 0_u64);
        for row in (0..self.height).step_by((self.height / 64).max(1) as usize) {
            rows.read(row, &mut line)?;
            for pixel in line.chunks_exact(4) {
                if (1..255).contains(&pixel[3]) {
                    let darkest = pixel[0].min(pixel[1]).min(pixel[2]);
                    seen += 1;
                    darker += u64::from(u16::from(darkest) + u16::from(pixel[3]) + 4 < 255);
                }
            }
        }
        Ok(darker * 50 <= seen)
    }

    /// 蒙版缩到画布的大小，外面填上默认值。
    fn mask(
        &self,
        record: &Record,
        view: &View,
        deadline: Deadline,
    ) -> Result<Option<Vec<u8>>, String> {
        let Some(mask) = record.mask else {
            return Ok(None);
        };
        let default = if mask.inverted {
            255 - mask.outside
        } else {
            mask.outside
        };
        let mut cover = vec![default; view.pixels()];
        if let Some(mut packed) = self.channel(record, -2, mask.place) {
            if !mask.place.is_empty() {
                self.opened(&mut packed)?;
                self.lay_mask(packed, mask, view, deadline, default, &mut cover)?;
            }
        }
        if mask.density < 255 {
            for value in &mut cover {
                let taken = u32::from(255 - *value) * u32::from(mask.density) / 255;
                *value = 255 - taken as u8;
            }
        }
        Ok(Some(cover))
    }

    fn lay_mask(
        &self,
        packed: Packed,
        mask: Mask,
        view: &View,
        deadline: Deadline,
        default: u8,
        cover: &mut [u8],
    ) -> Result<(), String> {
        let mut rows = Cover {
            plane: Plane::open(&self.path, packed)?,
            line: vec![0; packed.width as usize],
            inverted: mask.inverted,
        };
        let Some(tile) = paint(&mut rows, mask.place, view, deadline)? else {
            return Ok(());
        };
        let wide = tile.width as usize;
        for (line, source) in tile.rgba.chunks_exact(wide * 4).enumerate() {
            let from = (tile.y as usize + line) * view.width as usize + tile.x as usize;
            let to = &mut cover[from..from + wide];
            for (to, pixel) in to.iter_mut().zip(source.chunks_exact(4)) {
                // 边上的格子只盖住一部分，剩下的是默认值。
                let part = u32::from(pixel[3]);
                let value = u32::from(pixel[0]) * part + u32::from(default) * (255 - part);
                *to = ((value + 127) / 255) as u8;
            }
        }
        Ok(())
    }
}

fn compression(path: &Path, at: u64) -> Result<u16, String> {
    let bytes = Reader::open(path)?.at(at, 2)?;
    Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
}

/// 铺满一种颜色。
struct Solid([u8; 3]);

impl Rows for Solid {
    fn read(&mut self, _: u32, rgba: &mut [u8]) -> Result<(), String> {
        let [red, green, blue] = self.0;
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.copy_from_slice(&[red, green, blue, 255]);
        }
        Ok(())
    }
}

impl Layers for File {
    fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    fn tile(&self, index: usize, view: &View, deadline: Deadline) -> Result<Option<Tile>, String> {
        let record = &self.contents.records[self.order[index]];
        if !self.drawable(record) {
            return Ok(None);
        }
        let mut colors = self.colors(record);
        let tile = if colors.is_empty() || record.place.is_empty() {
            let color = record.solid.unwrap_or_default();
            paint(&mut Solid(color), self.whole(), view, deadline)?
        } else {
            for packed in &mut colors {
                self.opened(packed)?;
            }
            let mut alpha = self.channel(record, -1, record.place);
            if let Some(alpha) = &mut alpha {
                self.opened(alpha)?;
            }
            let mut rows = Pixels::new(&self.path, &self.converter, &colors, alpha, false)?;
            paint(&mut rows, record.place, view, deadline)?
        };
        let Some(mut tile) = tile else {
            return Ok(None);
        };
        if let Some(mask) = self.mask(record, view, deadline)? {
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
        self.mask(&self.contents.records[self.order[index]], view, deadline)
    }
}

pub fn open(path: &Path) -> Result<Document, String> {
    let file = File::read(path)?;
    let mut document = Document {
        format: if file.large { "PSB" } else { "PSD" },
        tool: Some("Photoshop"),
        width: file.width,
        height: file.height,
        color_mode: Some(file.converter.mode.name()),
        dpi: file.dpi,
        picture: Picture::Full,
        links: links::find(path, file.contents.links.clone()),
        ..Document::default()
    };
    let records = &file.contents.records;
    for (node, index) in file.nodes.iter().zip(&file.order) {
        let record = &records[*index];
        let mut layer = Layer::new(index, &record.name, node.level, kind(record));
        layer.blend = node.blend;
        layer.opacity = f32::from(record.opacity) / 255.0;
        layer.visible = node.visible;
        layer.drawable = file.drawable(record);
        layer.text = record.text.clone();
        let named = record.fonts.iter();
        document
            .fonts
            .extend(named.filter_map(|name| fonts::from_name(name)));
        if let Some(place) = record.board {
            document.boards.push(Board {
                name: record.name.clone(),
                place,
            });
        }
        document.layers.push(layer);
    }
    // 里面有画得出来的图层，文件夹才画得出来。
    let mut drawn = vec![false; compose::MAX_LEVEL + 2];
    for layer in document.layers.iter_mut().rev() {
        let level = layer.level.min(compose::MAX_LEVEL);
        if layer.kind == Kind::Group {
            layer.drawable = std::mem::take(&mut drawn[level + 1]);
        }
        drawn[level] |= layer.drawable;
    }
    document.board_count = document.boards.len();
    if !file.merged {
        let left_out = records.iter().any(|record| {
            !record.hidden && (record.effects || (record.adjustment && record.solid.is_none()))
        });
        if !file.composable() {
            document.picture = Picture::None;
            document.reason = Some(EMPTY.into());
        } else if left_out {
            document.reason = Some(COMPOSED.into());
        }
    }
    Ok(document)
}

fn kind(record: &Record) -> Kind {
    if record.section == Section::Group {
        Kind::Group
    } else if record.text.is_some() {
        Kind::Text
    } else if record.vector {
        Kind::Shape
    } else if record.adjustment {
        Kind::Adjustment
    } else if record.smart {
        Kind::Other
    } else {
        Kind::Pixel
    }
}

pub fn draw(path: &Path, target: &Target, edge: u32, deadline: Deadline) -> Result<Drawn, String> {
    let file = File::read(path)?;
    let whole = file.whole();
    let place = match target {
        Target::Board(index) => {
            let boards = file.order.iter();
            let mut boards = boards.filter_map(|index| file.contents.records[*index].board);
            let board = boards.nth(*index).ok_or("没有这个画板")?;
            if board.is_empty() {
                return Err("这个画板是空的".into());
            }
            board
        }
        _ => whole,
    };
    let canvas = if let Target::Layer(id) = target {
        let index = id.parse::<usize>().ok();
        let index = index.and_then(|id| file.order.iter().position(|index| *index == id));
        compose::alone(&file, index.ok_or("没有这个图层")?, whole, edge, deadline)?
    } else if file.merged {
        file.draw_merged(place, edge, deadline)?
    } else if !file.composable() {
        return Err(EMPTY.into());
    } else {
        compose::whole(&file, place, edge, deadline)?
    };
    Ok(Drawn {
        canvas,
        width: place.width,
        height: place.height,
    })
}

impl File {
    /// 画合并图。读到一半发现坏了，图层又拼得出来时改用图层。
    fn draw_merged(&self, place: Rect, edge: u32, deadline: Deadline) -> Result<Canvas, String> {
        let view = View::fit(place, edge);
        let drawn = self
            .merged_rows()
            .and_then(|mut rows| draw_rows(&mut rows, self.whole(), &view, deadline));
        match drawn {
            Err(error) if !self.nodes.is_empty() && !deadline.over() => {
                eprintln!("design merged picture not read, composing layers: {error}");
                compose::whole(self, place, edge, deadline).map_err(|_| error)
            }
            drawn => drawn,
        }
    }
}

/// 图像资源里用得着的几项。
struct Resources {
    dpi: Option<f64>,
    profile: Option<Vec<u8>>,
    /// 合并图是真的，不是没勾「最大兼容」时留的白图。
    merged: bool,
}

impl Resources {
    /// 一项一项看过去，坏了就停在那里，画面还是能画。
    fn read(reader: &mut Reader, start: u64, end: u64) -> Self {
        let mut found = Self {
            dpi: None,
            profile: None,
            merged: true,
        };
        if let Err(error) = found.walk(reader, start, end) {
            eprintln!("design image resources stopped early: {error}");
        }
        found
    }

    fn walk(&mut self, reader: &mut Reader, mut at: u64, end: u64) -> Result<(), String> {
        while at + 12 <= end {
            let head = reader.at(at, 7)?;
            if head[0] != b'8' && &head[..4] != b"MeSa" {
                return Err(SHORT.into());
            }
            let id = u16::from_be_bytes([head[4], head[5]]);
            let name = (u64::from(head[6]) + 1).next_multiple_of(2);
            let (start, length) = reader.size(at + 6 + name, false)?;
            if start + length > end {
                return Err(SHORT.into());
            }
            if matches!(id, 1005 | 1039 | 1057) && length <= MAX_RESOURCE {
                let bytes = reader.at(start, length)?;
                let mut value = Bytes(&bytes);
                match id {
                    // 每英寸多少像素，十六位整数带十六位小数。
                    1005 => self.dpi = Some(f64::from(value.u32()?) / 65_536.0),
                    1057 => {
                        value.u32()?;
                        self.merged = value.u8()? != 0;
                    }
                    _ => self.profile = Some(bytes),
                }
            }
            at = start + length.next_multiple_of(2);
        }
        Ok(())
    }
}
