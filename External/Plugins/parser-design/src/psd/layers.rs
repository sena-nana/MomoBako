//! PSD 的图层清单：每个图层的位置、通道、蒙版、名字、文字、画板，和图层以外的全局数据。

use super::descriptor::{self, Item};
use super::engine;
use crate::blend::Blend;
use crate::bytes::{Bytes, SHORT};
use crate::document::Rect;
use crate::links::Wanted;
use crate::reader::Reader;

/// 一项附加数据最多读这么大，画板、文字和名字都远小于它。
const MAX_BLOCK: u64 = 16 * 1024 * 1024;
/// 一个图层最多几个通道。
const MAX_CHANNELS: u16 = 56;
/// 用描述符写的链接，一条最多读这么多。
const MAX_LINK: u64 = 1024 * 1024;

/// 一个通道的数据在哪里。
#[derive(Clone, Copy, Debug)]
pub struct Channel {
    pub id: i16,
    pub start: u64,
    pub length: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct Mask {
    pub place: Rect,
    /// 蒙版以外的地方是多少。
    pub outside: u8,
    pub inverted: bool,
    /// 蒙版的浓度，255 是照原样。
    pub density: u8,
}

/// 一条记录是普通图层、文件夹的头，还是文件夹的底。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Section {
    #[default]
    Layer,
    Group,
    End,
}

#[derive(Debug, Default)]
pub struct Record {
    pub place: Rect,
    pub channels: Vec<Channel>,
    pub mask: Option<Mask>,
    pub blend: Option<Blend>,
    pub opacity: u8,
    /// 填充的不透明度，合成时和不透明度相乘。
    pub fill: Option<u8>,
    pub clipped: bool,
    pub hidden: bool,
    pub name: String,
    pub section: Section,
    pub board: Option<Rect>,
    pub text: Option<String>,
    pub fonts: Vec<String>,
    /// 纯色填充的颜色。
    pub solid: Option<[u8; 3]>,
    pub adjustment: bool,
    pub vector: bool,
    pub smart: bool,
    pub effects: bool,
}

/// 图层和全局数据。
#[derive(Default)]
pub struct Contents {
    /// 照文件里的次序，从最下面往上。
    pub records: Vec<Record>,
    /// 合并图后面第一个多出来的通道是透明度。
    pub merged_alpha: bool,
    pub links: Vec<Wanted>,
}

/// 读「图层和蒙版」一整段。
pub fn read(reader: &mut Reader, start: u64, size: u64, large: bool) -> Result<Contents, String> {
    let mut contents = Contents::default();
    if size == 0 {
        return Ok(contents);
    }
    let end = start + size;
    let (info, length) = reader.size(start, large)?;
    if length > 0 {
        records(reader, info, info + length, large, &mut contents)?;
    }
    let mut at = info + length;
    if at + 4 > end {
        return Ok(contents);
    }
    let (global, length) = reader.size(at, false)?;
    at = global + length;
    while let Some(block) = next_block(reader, &mut at, end, large)? {
        match &block.key {
            // 16 位和 32 位的图层放在这里，不在前面。
            b"Lr16" | b"Lr32" | b"Layr" if contents.records.is_empty() => {
                let to = block.start + block.length;
                records(reader, block.start, to, large, &mut contents)?;
            }
            b"Mt16" | b"Mt32" | b"Mtrn" => contents.merged_alpha = true,
            b"lnkD" | b"lnk2" | b"lnk3" | b"lnkE" => {
                if let Err(error) = links(reader, &block, &mut contents.links) {
                    eprintln!("design links not read: {error}");
                }
            }
            _ => {}
        }
    }
    Ok(contents)
}

struct Block {
    key: [u8; 4],
    start: u64,
    length: u64,
}

/// PSB 里长度是八个字节的几种。
const LONG: &[&[u8; 4]] = &[
    b"LMsk", b"Lr16", b"Lr32", b"Layr", b"Mt16", b"Mt32", b"Mtrn", b"Alph", b"FMsk", b"lnk2",
    b"lnkE", b"FEid", b"FXid", b"PxSD",
];

/// 下一项附加数据。各家软件补齐到两个或四个字节的都有，所以往后找几个字节。
fn next_block(
    reader: &mut Reader,
    at: &mut u64,
    end: u64,
    large: bool,
) -> Result<Option<Block>, String> {
    for _ in 0..4 {
        if *at + 12 > end {
            return Ok(None);
        }
        let head = reader.at(*at, 8)?;
        if &head[..4] != b"8BIM" && &head[..4] != b"8B64" {
            *at += 1;
            continue;
        }
        let key = [head[4], head[5], head[6], head[7]];
        let long = large && (LONG.contains(&&key) || &head[..4] == b"8B64");
        let (start, length) = reader.size(*at + 8, long)?;
        if start + length > end {
            return Err(SHORT.into());
        }
        *at = start + length;
        return Ok(Some(Block { key, start, length }));
    }
    Ok(None)
}

/// 图层记录，后面紧跟着每个图层的通道数据。
fn records(
    reader: &mut Reader,
    start: u64,
    end: u64,
    large: bool,
    contents: &mut Contents,
) -> Result<(), String> {
    let count = Bytes(&reader.at(start, 2)?).u16()? as i16;
    contents.merged_alpha |= count < 0;
    let mut at = start + 2;
    for _ in 0..count.unsigned_abs() {
        contents.records.push(record(reader, &mut at, end, large)?);
    }
    for channel in contents
        .records
        .iter_mut()
        .flat_map(|record| &mut record.channels)
    {
        channel.start = at;
        at = at.checked_add(channel.length).ok_or(SHORT)?;
        if at > end {
            // 有的软件不写完最后几个通道，读到时再报错。
            channel.length = end.saturating_sub(channel.start);
            at = end;
        }
    }
    Ok(())
}

fn record(reader: &mut Reader, at: &mut u64, end: u64, large: bool) -> Result<Record, String> {
    let head = reader.at(*at, 18)?;
    let mut head = Bytes(&head);
    let place = edges(&mut head)?;
    let count = head.u16()?;
    if count > MAX_CHANNELS {
        return Err("图层的通道数不对".into());
    }
    let wide = if large { 10 } else { 6 };
    let bytes = reader.at(*at + 18, u64::from(count) * wide + 16)?;
    let mut bytes = Bytes(&bytes);
    let mut channels = Vec::new();
    for _ in 0..count {
        channels.push(Channel {
            id: bytes.u16()? as i16,
            start: 0,
            length: if large {
                bytes.u64()?
            } else {
                u64::from(bytes.u32()?)
            },
        });
    }
    if bytes.take(4)? != b"8BIM" {
        return Err("图层清单损坏".into());
    }
    let mut record = Record {
        place,
        channels,
        blend: Some(Blend::from_psd(bytes.take(4)?)),
        opacity: bytes.u8()?,
        clipped: bytes.u8()? != 0,
        ..Record::default()
    };
    record.hidden = bytes.u8()? & 2 != 0;
    bytes.u8()?;
    let extra = *at + 18 + u64::from(count) * wide + 16;
    let stop = extra + u64::from(bytes.u32()?);
    if stop > end {
        return Err(SHORT.into());
    }
    let (mask, length) = reader.size(extra, false)?;
    if length >= 18 {
        let bytes = reader.at(mask, length.min(256))?;
        record.mask = read_mask(&bytes).unwrap_or_else(|error| {
            eprintln!("design layer mask skipped: {error}");
            None
        });
    }
    let (ranges, length) = reader.size(mask + length, false)?;
    let name = ranges + length;
    let bytes = reader.at(name, 256.min(stop.saturating_sub(name)))?;
    let short = Bytes(&bytes).pascal().unwrap_or_default();
    record.name = legacy_text(short);
    // 名字连同长度补齐到四个字节。
    let mut here = name + (short.len() as u64 + 1).next_multiple_of(4);
    while let Some(block) = next_block(reader, &mut here, stop, large)? {
        if let Err(error) = extra_block(reader, &block, &mut record) {
            let key = String::from_utf8_lossy(&block.key).into_owned();
            eprintln!("design layer data {key} skipped: {error}");
        }
    }
    *at = stop;
    Ok(record)
}

/// 老软件写的名字用的是系统的编码，国内多半是 GBK。
fn legacy_text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => match encoding_rs::GBK.decode_without_bom_handling(bytes) {
            (text, false) => text.into_owned(),
            _ => encoding_rs::MACINTOSH.decode(bytes).0.into_owned(),
        },
    }
}

fn edges(bytes: &mut Bytes) -> Result<Rect, String> {
    let [top, left, bottom, right] = [bytes.i32()?, bytes.i32()?, bytes.i32()?, bytes.i32()?];
    Ok(Rect::from_edges(
        top.into(),
        left.into(),
        bottom.into(),
        right.into(),
    ))
}

/// 图层蒙版的位置和参数；关掉的蒙版当作没有。
fn read_mask(bytes: &[u8]) -> Result<Option<Mask>, String> {
    let mut bytes = Bytes(bytes);
    let place = edges(&mut bytes)?;
    let outside = bytes.u8()?;
    let flags = bytes.u8()?;
    let mut density = 255;
    if flags & 16 != 0 {
        let kinds = bytes.u8()?;
        if kinds & 1 != 0 {
            density = bytes.u8()?;
        }
    }
    let mask = Mask {
        place,
        outside,
        inverted: flags & 4 != 0,
        density,
    };
    Ok((flags & 2 == 0).then_some(mask))
}

/// 调整图层和填充图层的几种。
const ADJUSTMENTS: &[&[u8; 4]] = &[
    b"levl", b"curv", b"expA", b"vibA", b"hue ", b"hue2", b"blnc", b"blwh", b"phfl", b"mixr",
    b"clrL", b"nvrt", b"post", b"thrs", b"grdm", b"selc", b"brit", b"CgEd", b"SoCo", b"GdFl",
    b"PtFl",
];

fn extra_block(reader: &mut Reader, block: &Block, record: &mut Record) -> Result<(), String> {
    let key = &block.key;
    if ADJUSTMENTS.contains(&key) {
        record.adjustment = true;
    }
    match key {
        b"vmsk" | b"vsms" | b"vogk" | b"vscg" => record.vector = true,
        b"SoLd" | b"SoLE" | b"PlLd" | b"plLd" => record.smart = true,
        b"lfx2" | b"lrFX" | b"lmfx" => record.effects = true,
        _ => {}
    }
    let wanted: &[&[u8; 4]] = &[
        b"luni", b"lsct", b"lsdk", b"iOpa", b"TySh", b"SoCo", b"artb", b"artd", b"abdd",
    ];
    if !wanted.contains(&key) {
        return Ok(());
    }
    if block.length > MAX_BLOCK {
        return Err("太大".into());
    }
    let bytes = reader.at(block.start, block.length)?;
    let mut bytes = Bytes(&bytes);
    match key {
        b"luni" => record.name = bytes.unicode()?,
        b"iOpa" => record.fill = Some(bytes.u8()?),
        b"lsct" | b"lsdk" => {
            record.section = match bytes.u32()? {
                1 | 2 => Section::Group,
                3 => Section::End,
                _ => Section::Layer,
            };
            if bytes.0.len() >= 8 {
                bytes.take(4)?;
                record.blend = Some(Blend::from_psd(bytes.take(4)?));
            }
        }
        b"TySh" => {
            // 版本、六个数的变换、文字的版本。
            bytes.take(2 + 48 + 2)?;
            let item = descriptor::read(&mut bytes)?;
            let text = item.text(b"Txt ").unwrap_or_default();
            let text = text.replace(['\r', '\u{3}'], "\n");
            record.text = Some(text.trim_end_matches(['\n', '\0']).to_string());
            if let Some(Item::Raw(data)) = item.get(b"EngineData") {
                record.fonts = engine::fonts(&engine::parse(data));
            }
        }
        b"SoCo" => {
            let item = descriptor::read(&mut bytes)?;
            record.solid = item.get(b"Clr ").and_then(solid);
        }
        _ => {
            let item = descriptor::read(&mut bytes)?;
            let place = item.get(b"artboardRect");
            record.board = place.and_then(|place| {
                let side = |key: &[u8]| place.number(key).map(|side| side.round() as i64);
                let (top, left) = (side(b"Top ")?, side(b"Left")?);
                Some(Rect::from_edges(top, left, side(b"Btom")?, side(b"Rght")?))
            });
        }
    }
    Ok(())
}

/// 填充的颜色，RGB、灰度和 CMYK 都换成 RGB。
fn solid(color: &Item) -> Option<[u8; 3]> {
    let byte = |value: f64| value.round().clamp(0.0, 255.0) as u8;
    let (red, green) = (color.number(b"Rd  "), color.number(b"Grn "));
    if let (Some(red), Some(green), Some(blue)) = (red, green, color.number(b"Bl  ")) {
        return Some([red, green, blue].map(byte));
    }
    if let Some(gray) = color.number(b"Gry ") {
        return Some([byte(255.0 - gray * 2.55); 3]);
    }
    let light = |key: &[u8]| color.number(key).map(|ink| 1.0 - ink / 100.0);
    let dark = light(b"Blck")?;
    let inks = [light(b"Cyn ")?, light(b"Mgnt")?, light(b"Ylw ")?];
    Some(inks.map(|ink| byte(ink * dark * 255.0)))
}

/// 链接的智能对象。嵌在文件里的不算，只跳过去。
fn links(reader: &mut Reader, block: &Block, links: &mut Vec<Wanted>) -> Result<(), String> {
    let end = block.start + block.length;
    let mut at = block.start;
    while at + 8 < end && links.len() < 1000 {
        let (start, length) = reader.size(at, true)?;
        if start + length > end {
            return Err(SHORT.into());
        }
        let bytes = reader.at(start, length.min(MAX_LINK))?;
        if bytes.starts_with(b"liFE") {
            links.push(link(&bytes)?);
        }
        at = start + length.next_multiple_of(4);
    }
    Ok(())
}

fn link(bytes: &[u8]) -> Result<Wanted, String> {
    let mut bytes = Bytes(bytes);
    bytes.take(8)?;
    bytes.pascal()?;
    let mut wanted = Wanted {
        name: bytes.unicode()?,
        paths: Vec::new(),
    };
    // 类型、创建者、长度。
    bytes.take(4 + 4 + 8)?;
    if bytes.u8()? != 0 {
        descriptor::read(&mut bytes)?;
    }
    let file = descriptor::read(&mut bytes)?;
    if let Some(name) = file.text(b"Nm  ").filter(|_| wanted.name.is_empty()) {
        wanted.name = name.to_string();
    }
    let paths: [&[u8]; 3] = [b"relPath", b"originalPath", b"fullPath"];
    let paths = paths.into_iter().filter_map(|key| file.text(key));
    wanted.paths = paths.map(String::from).collect();
    Ok(wanted)
}
