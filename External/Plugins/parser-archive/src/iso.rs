//! 光盘镜像（ISO 9660）的目录：有 Joliet 目录时用它，长名字和中文都在那里。
//!
//! 只有 UDF 目录的镜像读不了。每个扇区 2048 字节，描述从第 16 个扇区起。

use std::collections::HashSet;
use std::io::{self, Read, Seek, SeekFrom};

use crate::directory::{invalid, Listing, RawEntry};
use crate::stamp;

const SECTOR: u64 = 2048;
/// 一个文件夹的目录最多读这么大。
const MAX_FOLDER: u32 = 64 * 1024 * 1024;

/// 一个文件的内容：几段连着的字节，起点和长度。
pub type Extents = Vec<(u64, u64)>;

/// 是不是光盘镜像。
pub fn is_iso(reader: &mut (impl Read + Seek)) -> bool {
    let mut mark = [0; 5];
    let read = reader
        .seek(SeekFrom::Start(16 * SECTOR + 1))
        .and_then(|_| reader.read_exact(&mut mark));
    read.is_ok() && (&mark == b"CD001" || &mark == b"BEA01")
}

/// 全部文件夹和文件，连同各自在哪里。
pub fn entries(reader: &mut (impl Read + Seek)) -> io::Result<Vec<(RawEntry, Extents)>> {
    let (root, wide) = root(reader)?;
    let mut listing = Listing::default();
    let mut extents = Vec::new();
    let mut folders = vec![(Vec::new(), root.0, root.1)];
    let mut seen = HashSet::new();
    while let Some((prefix, at, length)) = folders.pop() {
        // 有意造出来的镜像可能把文件夹指回自己。
        if !seen.insert(at) {
            continue;
        }
        if length > MAX_FOLDER {
            return Err(invalid("目录太大"));
        }
        let mut body = vec![0; length as usize];
        reader.seek(SeekFrom::Start(u64::from(at) * SECTOR))?;
        reader.read_exact(&mut body)?;
        // 大文件分成几条连着的记录，前面几条带「还有」的标记。
        let mut unfinished: Option<Extents> = None;
        for record in records(&body) {
            let Some(raw) = record.get(33..33 + usize::from(record[32])) else {
                return Err(invalid("目录已损坏"));
            };
            // 自己和上一层。
            if matches!(raw, [0] | [1]) {
                continue;
            }
            let (start, size) = (long(record, 2), long(record, 10));
            let directory = record[25] & 2 != 0;
            let mut name = prefix.clone();
            name.extend(file_name(raw, wide).into_bytes());
            if directory {
                folders.push(([&name[..], b"/"].concat(), start, size));
            }
            let mut parts = unfinished.take().unwrap_or_default();
            parts.push((u64::from(start) * SECTOR, u64::from(size)));
            if record[25] & 0x80 != 0 {
                unfinished = Some(parts);
                continue;
            }
            listing.push(RawEntry {
                name,
                size: if directory {
                    0
                } else {
                    parts.iter().map(|(_, size)| size).sum()
                },
                directory,
                encrypted: false,
                modified: record_time(&record[18..25]),
            })?;
            extents.push(parts);
        }
    }
    Ok(listing.items.into_iter().zip(extents).collect())
}

/// 根目录在哪、多大，名字是不是 UTF-16。
fn root(reader: &mut (impl Read + Seek)) -> io::Result<((u32, u32), bool)> {
    let mut found = None;
    for sector in 16..80 {
        let mut block = [0; SECTOR as usize];
        reader.seek(SeekFrom::Start(sector * SECTOR))?;
        reader.read_exact(&mut block)?;
        if &block[1..6] != b"CD001" {
            break;
        }
        let root = (long(&block, 158), long(&block, 166));
        match block[0] {
            1 => found = Some((root, false)),
            // 补充描述的转义序列是 `%/@`、`%/C`、`%/E` 之一时是 Joliet。
            2 if matches!(&block[88..91], b"%/@" | b"%/C" | b"%/E") => return Ok((root, true)),
            255 => break,
            _ => {}
        }
    }
    found.ok_or_else(|| invalid("这种光盘镜像（UDF）还读不了"))
}

/// 一段目录里的各条记录。记录不跨扇区，扇区末尾用 0 补齐。
fn records(body: &[u8]) -> impl Iterator<Item = &[u8]> {
    body.chunks(SECTOR as usize).flat_map(|sector| {
        let mut rest = sector;
        std::iter::from_fn(move || {
            let length = usize::from(*rest.first()?);
            if length < 34 || length > rest.len() {
                return None;
            }
            let (record, after) = rest.split_at(length);
            rest = after;
            Some(record)
        })
    })
}

/// 名字去掉末尾的版本号 `;1`，没有扩展名时去掉末尾的点。
fn file_name(raw: &[u8], wide: bool) -> String {
    let name = if wide {
        let units = raw
            .chunks_exact(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]));
        String::from_utf16_lossy(&units.collect::<Vec<_>>())
    } else {
        String::from_utf8_lossy(raw).into_owned()
    };
    let name = match name.rsplit_once(';') {
        Some((name, version)) if version.bytes().all(|byte| byte.is_ascii_digit()) => name,
        _ => &name,
    };
    name.strip_suffix('.').unwrap_or(name).replace('/', "_")
}

/// 七个字节：年（从 1900 起）、月、日、时、分、秒、时区（每格 15 分钟）。
fn record_time(bytes: &[u8]) -> Option<String> {
    let [year, month, day, hour, minute, second, zone] = bytes.first_chunk::<7>().copied()?;
    if !(1..=12).contains(&month) || day == 0 {
        return None;
    }
    // 从 0000-03-01 数起的天数，和 `stamp::utc` 正好相反。
    let (month, day) = (i64::from(month), i64::from(day));
    let year = 1900 + i64::from(year) - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    let clock = i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second);
    Some(stamp::utc(
        days * 86_400 + clock - i64::from(zone as i8) * 900,
    ))
}

fn long(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}
