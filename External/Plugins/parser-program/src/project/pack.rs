//! 从 git 的包文件里取一个提交。索引按编号排好序，照它找到位置；对象可能只存了和另一个对象的差别。

use std::path::{Path, PathBuf};

use momobako_mutsuki_plugin_sdk::disk;

use super::git::MAX_OBJECT;
use crate::source::{read_capped, u32_be, u64_be, Source};

const MAX_PACKS: usize = 2_000;
/// 差别套差别最多这么多层，git 自己默认 50。
const MAX_CHAIN: usize = 300;
/// 一串差别同时留在内存里的总量。
const MAX_HELD: u64 = 64 * 1024 * 1024;
const COMMIT: u8 = 1;

/// 每个包都找一遍；哪个包里都没有时是 `None`。
pub fn find(folder: &Path, id: &str) -> Result<Option<Vec<u8>>, String> {
    let bytes: Option<Vec<u8>> = (0..id.len() / 2)
        .map(|at| u8::from_str_radix(&id[at * 2..at * 2 + 2], 16).ok())
        .collect();
    let id = bytes.ok_or("提交号不对")?;
    let Ok(entries) = disk::read_dir(folder) else {
        return Ok(None);
    };
    let mut indexes: Vec<PathBuf> = entries
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "idx"))
        .take(MAX_PACKS)
        .collect();
    indexes.sort();
    for index in indexes {
        let pack = Pack::open(&index, id.len());
        let found = pack.and_then(|pack| match pack.place(&id)? {
            Some(at) => pack.object(at, 0, 0).map(Some),
            None => Ok(None),
        });
        match found {
            Ok(Some((COMMIT, bytes))) => return Ok(Some(bytes)),
            Ok(Some(_)) => return Err("指向的不是一次提交".into()),
            Ok(None) => {}
            // 坏了一个包，别的包里可能有。
            Err(error) => eprintln!("git pack skipped {}: {error}", index.display()),
        }
    }
    Ok(None)
}

struct Pack {
    index: Source,
    data: Source,
    /// 编号占几个字节。
    width: usize,
    count: u64,
}

impl Pack {
    fn open(path: &Path, width: usize) -> Result<Self, String> {
        let index = Source::open(path)?;
        let head = index.read(0, 8)?;
        // 第一版索引十几年前就不写了。
        if !head.starts_with(b"\xFFtOc") || u32_be(&head, 4) != Some(2) {
            return Err("索引的版本不认得".into());
        }
        let count = u32_be(&index.read(8 + 255 * 4, 4)?, 0).unwrap_or(0);
        Ok(Self {
            data: Source::open(&path.with_extension("pack"))?,
            count: u64::from(count),
            index,
            width,
        })
    }

    /// 编号对应的位置。头一个字节分了 256 档，在那一档里二分。
    fn place(&self, id: &[u8]) -> Result<Option<u64>, String> {
        let row = |at: u64| -> Result<u64, String> {
            Ok(u64::from(
                u32_be(&self.index.read(8 + at * 4, 4)?, 0).unwrap_or(0),
            ))
        };
        let first = u64::from(id[0]);
        let mut from = if first == 0 { 0 } else { row(first - 1)? };
        let mut to = row(first)?.min(self.count);
        let ids = 8 + 256 * 4;
        let width = self.width as u64;
        while from < to {
            let middle = (from + to) / 2;
            match self
                .index
                .read(ids + middle * width, self.width)?
                .as_slice()
                .cmp(id)
            {
                std::cmp::Ordering::Equal => return self.offset(ids, middle).map(Some),
                std::cmp::Ordering::Less => from = middle + 1,
                std::cmp::Ordering::Greater => to = middle,
            }
        }
        Ok(None)
    }

    fn offset(&self, ids: u64, row: u64) -> Result<u64, String> {
        // 编号、校验和各一张表，后面才是位置；超过 2 GB 的另有一张表。
        let table = ids + self.count * (self.width as u64 + 4);
        let short = u32_be(&self.index.read(table + row * 4, 4)?, 0).unwrap_or(0);
        if short & 0x8000_0000 == 0 {
            return Ok(u64::from(short));
        }
        let long = table + self.count * 4 + u64::from(short & 0x7FFF_FFFF) * 8;
        u64_be(&self.index.read(long, 8)?, 0).ok_or_else(|| "索引不完整".into())
    }

    /// 一个对象的类型和内容。`held` 是前面几层还留着的差别有多大。
    fn object(&self, at: u64, depth: usize, held: u64) -> Result<(u8, Vec<u8>), String> {
        const OFFSET_DELTA: u8 = 6;
        const NAMED_DELTA: u8 = 7;
        let bad = || "包里的对象不完整".to_string();
        if depth > MAX_CHAIN {
            return Err(bad());
        }
        let head = self.data.read_some(at, 64)?;
        let byte = |at: usize| head.get(at).copied().ok_or_else(bad);
        let mut next = 1;
        let first = byte(0)?;
        let kind = first >> 4 & 7;
        let mut size = u64::from(first & 15);
        let mut shift = 4;
        while byte(next - 1)? & 0x80 != 0 {
            let more = byte(next)?;
            if shift > 40 {
                return Err(bad());
            }
            size |= u64::from(more & 0x7F) << shift;
            shift += 7;
            next += 1;
        }
        let held = held + size;
        if size > MAX_OBJECT || held > MAX_HELD {
            return Err("提交太大".into());
        }
        let base = match kind {
            OFFSET_DELTA => {
                let mut back = u64::from(byte(next)? & 0x7F);
                while byte(next)? & 0x80 != 0 {
                    next += 1;
                    back = (back + 1).checked_mul(128).ok_or_else(bad)?
                        | u64::from(byte(next)? & 0x7F);
                }
                next += 1;
                Some(at.checked_sub(back).filter(|_| back > 0).ok_or_else(bad)?)
            }
            NAMED_DELTA => {
                let id = head.get(next..next + self.width).ok_or_else(bad)?;
                next += self.width;
                Some(self.place(id)?.ok_or_else(bad)?)
            }
            _ => None,
        };
        let stream = self.data.stream(at + next as u64)?;
        let plain = read_capped(flate2::read::ZlibDecoder::new(stream), size)?;
        let Some(base) = base else {
            return Ok((kind, plain));
        };
        let (kind, base) = self.object(base, depth + 1, held)?;
        apply(&base, &plain)
            .map(|whole| (kind, whole))
            .ok_or_else(bad)
    }
}

/// 照差别还原：一串「从原来的里抄一段」和「插进新的一段」。
fn apply(base: &[u8], delta: &[u8]) -> Option<Vec<u8>> {
    let mut at = 0;
    let mut number = || {
        let (mut value, mut shift) = (0u64, 0);
        loop {
            let byte = *delta.get(at)?;
            at += 1;
            value |= u64::from(byte & 0x7F).checked_shl(shift)?;
            shift += 7;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
    };
    let (from, size) = (number()?, number()?);
    if from != base.len() as u64 || size > MAX_OBJECT {
        return None;
    }
    let mut whole = Vec::with_capacity(size as usize);
    while let Some(order) = delta.get(at).copied() {
        at += 1;
        if order & 0x80 == 0 {
            let len = usize::from(order);
            if len == 0 {
                return None;
            }
            whole.extend(delta.get(at..at + len)?);
            at += len;
        } else {
            let (mut start, mut len) = (0usize, 0usize);
            for bit in 0..7 {
                if order >> bit & 1 != 0 {
                    let byte = usize::from(*delta.get(at)?);
                    at += 1;
                    if bit < 4 {
                        start |= byte << (bit * 8);
                    } else {
                        len |= byte << ((bit - 4) * 8);
                    }
                }
            }
            let len = if len == 0 { 0x10000 } else { len };
            whole.extend(base.get(start..start.checked_add(len)?)?);
        }
        if whole.len() as u64 > size {
            return None;
        }
    }
    (whole.len() as u64 == size).then_some(whole)
}
