//! 游戏光盘：PSP、PS1、PS2、PS3 的 ISO 9660 镜像（PSP 的还可能压成 CSO），和 GameCube、Wii 的盘。

use std::io::Read;

use super::rom::region_of_letter;
use crate::facts::Facts;
use crate::source::{u16_le, u32_be, u32_le, u64_le, Source};
use crate::text;

const SECTOR: u64 = 2048;
const MAX_FOLDER: usize = 1024 * 1024;
const MAX_FILE: usize = 8 * 1024 * 1024;

/// 按扇区取内容的盘。
pub enum Disc {
    Plain(Source),
    /// 每块各自压缩，前面有一张各块在哪的表。
    Packed {
        source: Source,
        block: u32,
        shift: u8,
        blocks: u64,
    },
}

impl Disc {
    pub fn open(source: Source) -> Result<Self, String> {
        let head = source.read_some(0, 24)?;
        if !head.starts_with(b"CISO") {
            return Ok(Self::Plain(source));
        }
        let (total, block) = (u64_le(&head, 8), u32_le(&head, 16));
        let shift = head.get(21).copied().unwrap_or(0);
        match (total, block) {
            (Some(total), Some(block @ 2048..=65536)) if shift < 16 => Ok(Self::Packed {
                source,
                block,
                shift,
                blocks: total / u64::from(block),
            }),
            _ => Err("压缩镜像的头不对".into()),
        }
    }

    fn read(&self, at: u64, len: usize) -> Result<Vec<u8>, String> {
        let Self::Packed {
            source,
            block,
            shift,
            blocks,
        } = self
        else {
            let Self::Plain(source) = self else {
                unreachable!()
            };
            return source.read(at, len);
        };
        let size = u64::from(*block);
        let mut bytes = Vec::with_capacity(len);
        while bytes.len() < len {
            let from = at + bytes.len() as u64;
            let index = from / size;
            if index >= *blocks {
                return Err("镜像不完整".into());
            }
            let row = source.read(24 + index * 4, 8)?;
            let place = |at| u32_le(&row, at).unwrap_or(0);
            let (first, next) = (place(0), place(4));
            let start = u64::from(first & 0x7FFF_FFFF) << shift;
            let end = u64::from(next & 0x7FFF_FFFF) << shift;
            let stored =
                source.read_some(start, end.saturating_sub(start).min(size * 2) as usize)?;
            let plain = if first & 0x8000_0000 != 0 {
                stored
            } else {
                let mut plain = Vec::new();
                let reader = flate2::read::DeflateDecoder::new(&stored[..]);
                // 块后面可能有对齐用的 0，解够一块就行。
                let read = reader.take(size).read_to_end(&mut plain);
                read.map_err(|error| format!("镜像解不开（{error}）"))?;
                plain
            };
            let part = plain
                .get((from % size) as usize..)
                .filter(|part| !part.is_empty());
            let part = part.ok_or("镜像不完整")?;
            bytes.extend(&part[..part.len().min(len - bytes.len())]);
        }
        Ok(bytes)
    }

    /// 按路径找文件，不分大小写；交回位置和大小。
    fn find(&self, path: &str) -> Option<(u64, usize)> {
        let volume = self.read(16 * SECTOR, 190).ok()?;
        if volume.get(1..6)? != b"CD001" {
            return None;
        }
        let mut at = u64::from(u32_le(&volume, 158)?) * SECTOR;
        let mut size = u32_le(&volume, 166)? as usize;
        for part in path.split('/') {
            let folder = self.read(at, size.min(MAX_FOLDER)).ok()?;
            (at, size) = entry(&folder, part)?;
        }
        Some((at, size))
    }

    pub fn file(&self, path: &str) -> Option<Vec<u8>> {
        let (at, size) = self.find(path)?;
        self.read(at, Some(size).filter(|size| *size <= MAX_FILE)?)
            .ok()
    }
}

fn entry(folder: &[u8], wanted: &str) -> Option<(u64, usize)> {
    let mut at = 0;
    while at < folder.len() {
        let len = usize::from(folder[at]);
        if len == 0 {
            // 一条不跨扇区，剩下的空着。
            at = (at / SECTOR as usize + 1) * SECTOR as usize;
            continue;
        }
        let row = folder.get(at..at + len)?;
        let name = row.get(33..33 + usize::from(*row.get(32)?))?;
        let name = name.split(|byte| *byte == b';').next()?;
        if name.eq_ignore_ascii_case(wanted.as_bytes()) {
            return Some((
                u64::from(u32_le(row, 2)?) * SECTOR,
                u32_le(row, 10)? as usize,
            ));
        }
        at += len;
    }
    None
}

/// PSP 和 PS3 的资料表里的一项文字。
fn parameter(bytes: &[u8], wanted: &str) -> Option<String> {
    if !bytes.starts_with(b"\0PSF") {
        return None;
    }
    let (keys, values) = (u32_le(bytes, 8)? as usize, u32_le(bytes, 12)? as usize);
    let count = u32_le(bytes, 16)?.min(256) as usize;
    (0..count).find_map(|index| {
        let row = 20 + index * 16;
        let key = bytes.get(keys + usize::from(u16_le(bytes, row)?)..)?;
        let key = key.split(|byte| *byte == 0).next()?;
        if key != wanted.as_bytes() {
            return None;
        }
        let len = (u32_le(bytes, row + 4)? as usize).min(1024);
        let at = values.checked_add(u32_le(bytes, row + 12)? as usize)?;
        let value = bytes.get(at..at.checked_add(len)?)?;
        let value = value.split(|byte| *byte == 0).next()?;
        let value = text::one_line(&text::decode(value));
        (!value.is_empty()).then_some(value)
    })
}

/// 索尼的编号第三个字母说在哪里卖：`ULJM`、`BLUS`、`SLES`。
fn region_of_code(code: &str) -> Option<&'static str> {
    Some(match code.as_bytes().get(2)?.to_ascii_uppercase() {
        b'J' | b'P' => "日本",
        b'U' => "美国",
        b'E' => "欧洲",
        b'K' => "韩国",
        b'A' | b'H' => "亚洲",
        _ => return None,
    })
}

/// 认出是哪种盘；不是游戏盘的没有。
pub fn read(source: Source, icon: bool) -> Result<Option<Facts>, String> {
    if let Some(facts) = nintendo(&source)? {
        return Ok(Some(facts));
    }
    let disc = Disc::open(source)?;
    for (folder, platform) in [("PSP_GAME", "PSP"), ("PS3_GAME", "PS3")] {
        let Some(table) = disc.file(&format!("{folder}/PARAM.SFO")) else {
            continue;
        };
        let code = parameter(&table, "DISC_ID").or_else(|| parameter(&table, "TITLE_ID"));
        let picture = || disc.file(&format!("{folder}/ICON0.PNG"));
        return Ok(Some(Facts {
            title: parameter(&table, "TITLE"),
            version: parameter(&table, "DISC_VERSION").or_else(|| parameter(&table, "VERSION")),
            platform: Some(platform),
            region: code.as_deref().and_then(region_of_code),
            icon: if icon {
                picture().and_then(|bytes| crate::picture::from_bytes(&bytes))
            } else {
                None
            },
            game: true,
            ..Facts::default()
        }));
    }
    // PS1 和 PS2 只写了启动哪个程序，程序名就是编号；标题用文件名。
    let Some(start) = disc.file("SYSTEM.CNF") else {
        return Ok(None);
    };
    let start = text::decode(&start);
    let platform = if start.contains("BOOT2") {
        "PS2"
    } else {
        "PS1"
    };
    if !start.contains("BOOT") {
        return Ok(None);
    }
    let code = start.split(['\\', '/', ':']).find(|part| {
        let part = part.as_bytes();
        part.len() > 8 && part[..4].iter().all(u8::is_ascii_alphabetic) && part[4] == b'_'
    });
    Ok(Some(Facts {
        platform: Some(platform),
        region: code.and_then(region_of_code),
        game: true,
        ..Facts::default()
    }))
}

/// GameCube 和 Wii 的盘头：六个字母的编号、标题和各自的记号。RVZ、WIA 和 WBFS 在前面另有一段。
fn nintendo(source: &Source) -> Result<Option<Facts>, String> {
    let head = source.read_some(0, 0x300)?;
    let at = match head.get(..4) {
        Some(b"RVZ\x01" | b"WIA\x01") => 0x58,
        Some(b"WBFS") => 0x200,
        _ => 0,
    };
    let platform = if u32_be(&head, at + 0x18) == Some(0x5D1C_9EA3) {
        "Wii"
    } else if u32_be(&head, at + 0x1C) == Some(0xC233_9F3D) {
        "GameCube"
    } else {
        return Ok(None);
    };
    let title = head
        .get(at + 0x20..(at + 0x60).min(head.len()))
        .unwrap_or_default();
    let title = title.split(|byte| *byte == 0).next().unwrap_or_default();
    Ok(Some(Facts {
        title: Some(text::one_line(&text::decode(title))).filter(|title| !title.is_empty()),
        platform: Some(platform),
        region: head
            .get(at + 3)
            .and_then(|letter| region_of_letter(*letter)),
        game: true,
        ..Facts::default()
    }))
}
