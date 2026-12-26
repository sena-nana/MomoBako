//! Clip Studio Paint 的 .clip：一段一段的数据，其中一段是 SQLite，画布的尺寸、小图和图层都在里面。
//! 图层的像素是它自己的格式，不能单独画。

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{Connection, OpenFlags, Row};

use crate::blend::Blend;
use crate::bytes::Bytes;
use crate::canvas::Deadline;
use crate::document::{Document, Kind, Layer, Picture, Target};
use crate::package::MAX_PICTURE;
use crate::reader::Reader;
use crate::{images, Drawn, Format};

const MAX_LAYERS: usize = 5000;

/// 找到 SQLite 那一段，放进内存打开，只读。
fn database(path: &Path) -> Result<Connection, String> {
    let mut reader = Reader::open(path)?;
    let head = reader.at(0, 24)?;
    if !head.starts_with(b"CSFCHUNK") {
        return Err("不是 Clip Studio Paint 文件".into());
    }
    let mut at = Bytes(&head[16..]).u64()?.max(24);
    for _ in 0..100_000 {
        let head = reader.at(at, 16)?;
        if !head.starts_with(b"CHNK") {
            return Err("文件损坏".into());
        }
        let (start, length) = reader.size(at + 8, true)?;
        if &head[4..8] == b"SQLi" {
            if length > MAX_PICTURE {
                return Err("文件里的数据库太大".into());
            }
            let bytes = reader.at(start, length)?;
            let failed = |error| format!("文件里的数据库打不开（{error}）");
            let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
            let mut opened = Connection::open_in_memory_with_flags(flags).map_err(failed)?;
            let size = bytes.len();
            opened
                .deserialize_read_exact("main", bytes.as_slice(), size, true)
                .map_err(failed)?;
            // 真的文件里只有表。视图能写成永远查不完的。
            let views = "SELECT count(*) FROM sqlite_master WHERE type NOT IN ('table', 'index')";
            let views = opened.query_row(views, [], |row| row.get::<_, i64>(0));
            if views.map_err(failed)? > 0 {
                return Err("文件里的数据库不像是 Clip Studio Paint 存的".into());
            }
            return Ok(opened);
        }
        at = start + length;
    }
    Err("文件里没有数据库".into())
}

pub fn open(path: &Path) -> Result<Document, String> {
    let database = database(path)?;
    let mut document = Format::Clip.document();
    let canvas = database.query_row(
        "SELECT CanvasWidth, CanvasHeight, CanvasResolution, CanvasUnit FROM Canvas LIMIT 1",
        [],
        |row| {
            Ok((
                number(row, 0),
                number(row, 1),
                number(row, 2),
                number(row, 3),
            ))
        },
    );
    match canvas {
        Ok((width, height, dpi, unit)) => {
            // 单位 0 是像素，别的（厘米、毫米、英寸……）要按分辨率换。
            let each = match unit as i64 {
                1 => dpi / 2.54,
                2 => dpi / 25.4,
                3 => dpi,
                5 => dpi / 72.0,
                _ => 1.0,
            };
            let side = |side: f64| (side * each).round().clamp(0.0, 1e6) as u32;
            (document.width, document.height) = (side(width), side(height));
            document.dpi = Some(dpi);
        }
        Err(error) => eprintln!("design canvas not read: {error}"),
    }
    match picture(&database).and_then(|bytes| images::size(&bytes)) {
        Ok(size) => {
            document.picture = Picture::Preview;
            document.reason =
                Some("画的是文件自带的预览图，原稿要用 Clip Studio Paint 打开".into());
            if document.width == 0 || document.height == 0 {
                (document.width, document.height) = size;
            }
        }
        Err(error) => {
            eprintln!("design preview not used: {error}");
            document.reason = Some("文件里没有预览图，要用 Clip Studio Paint 打开".into());
        }
    }
    match layers(&database) {
        Ok(layers) => document.layers = layers,
        Err(error) => eprintln!("design layers not read: {error}"),
    }
    Ok(document)
}

pub fn draw(path: &Path, target: &Target, edge: u32, deadline: Deadline) -> Result<Drawn, String> {
    if *target != Target::Whole {
        return Err("这种文件里的图层不能单独画".into());
    }
    images::draw(&picture(&database(path)?)?, None, edge, deadline)
}

/// 数字列有的存整数有的存小数；空的当 0。
fn number(row: &Row, index: usize) -> f64 {
    let value = row.get::<_, Option<f64>>(index).ok().flatten();
    let value = value.or_else(|| Some(row.get::<_, i64>(index).ok()? as f64));
    value.filter(|value| value.is_finite()).unwrap_or(0.0)
}

fn picture(database: &Connection) -> Result<Vec<u8>, String> {
    let read = database.query_row(
        "SELECT ImageData FROM CanvasPreview WHERE ImageData IS NOT NULL
         ORDER BY ImageWidth DESC LIMIT 1",
        [],
        |row| row.get(0),
    );
    read.map_err(|error| format!("文件里没有预览图（{error}）"))
}

/// 一个图层，和它下面第一个、旁边下一个。
struct Item {
    layer: Layer,
    first: i64,
    next: i64,
}

/// 从画布的根文件夹走一遍。文件里从最下面往上连，交回时倒过来。
fn layers(database: &Connection) -> rusqlite::Result<Vec<Layer>> {
    let root = database.query_row("SELECT CanvasRootFolder FROM Canvas LIMIT 1", [], |row| {
        row.get::<_, i64>(0)
    })?;
    let mut query = database.prepare(
        "SELECT MainId, LayerName, LayerFolder, LayerVisibility, LayerOpacity, LayerComposite,
                LayerFirstChildIndex, LayerNextIndex, LayerType FROM Layer",
    )?;
    let rows = query.query_map([], |row| {
        let id = row.get::<_, i64>(0)?;
        let name = row.get::<_, Option<String>>(1)?.unwrap_or_default();
        let kind = match (number(row, 2) != 0.0, number(row, 8) as i64) {
            (true, _) => Kind::Group,
            (_, 1) => Kind::Pixel,
            (_, 4098) => Kind::Adjustment,
            _ => Kind::Other,
        };
        let mut layer = Layer::new(id, name, 0, kind);
        layer.visible = number(row, 3) as i64 & 1 == 1;
        layer.opacity = (number(row, 4) / 256.0) as f32;
        layer.blend = Blend::from_clip(number(row, 5) as i64);
        Ok(Item {
            layer,
            first: number(row, 6) as i64,
            next: number(row, 7) as i64,
        })
    })?;
    let mut all = HashMap::new();
    for item in rows.take(MAX_LAYERS) {
        let item = item?;
        all.insert(item.layer.id.clone(), item);
    }
    let mut found = Vec::new();
    // 取走走过的，坏文件连成圈也停得下来。
    let first = all.remove(&root.to_string()).map_or(0, |item| item.first);
    walk(&mut all, first, 0, &mut found);
    Ok(found)
}

fn walk(all: &mut HashMap<String, Item>, first: i64, level: usize, found: &mut Vec<Layer>) {
    let mut row = Vec::new();
    let mut next = first;
    while let Some(item) = all.remove(&next.to_string()) {
        next = item.next;
        row.push(item);
    }
    for mut item in row.into_iter().rev() {
        item.layer.level = level;
        found.push(item.layer);
        if item.first != 0 && level < 100 {
            walk(all, item.first, level + 1, found);
        }
    }
}
