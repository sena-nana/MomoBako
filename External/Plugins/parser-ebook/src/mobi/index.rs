//! 索引记录（`INDX`）：目录、KF8 的骨架表和碎片表都存成这样。
//!
//! 第一条说有几条数据记录、每一项带哪些值（`TAGX`）；数据记录里一项接一项，末尾的 `IDXT` 写着每项从哪儿开始；
//! 再后面几条存着长短不一的字，数据项里只写它们的位置。

use super::{long_at, short_at, Header, Tags};

/// 一项：它的键，和各个值。
pub struct Entry {
    pub key: Vec<u8>,
    pub tags: Tags,
    /// 目录项的标题，别的索引是空的。
    pub label: String,
}

impl Entry {
    pub fn first(&self, tag: u8) -> Option<u32> {
        self.value(tag, 0)
    }

    pub fn value(&self, tag: u8, at: usize) -> Option<u32> {
        self.tags.get(&tag)?.get(at).copied()
    }
}

/// `TAGX` 里的一行：第几号值，一组几个，控制字节里占哪几位，这一行是不是一个控制字节的结尾。
struct Column {
    tag: u8,
    each: usize,
    mask: u8,
    end: bool,
}

const MAX_ENTRIES: usize = 200_000;
/// 全部标题合起来最多这么多字节：坏文件的每一项可以指着同一条很长的字。
const MAX_LABELS: usize = 16 * 1024 * 1024;

pub fn read(header: &Header, first: usize) -> Result<Vec<Entry>, String> {
    read_parts(header, first).ok_or_else(|| "索引记录不完整".into())
}

fn read_parts(header: &Header, first: usize) -> Option<Vec<Entry>> {
    let main = header.part(first)?;
    if main.get(..4)? != b"INDX" {
        return None;
    }
    let count = long_at(main, 24)? as usize;
    let table = main.get(long_at(main, 4)? as usize..)?;
    if table.get(..4)? != b"TAGX" {
        return None;
    }
    let end = long_at(table, 4)? as usize;
    let controls = long_at(table, 8)? as usize;
    let columns = table
        .get(12..end)?
        .chunks_exact(4)
        .map(|part| Column {
            tag: part[0],
            each: part[1] as usize,
            mask: part[2],
            end: part[3] == 1,
        })
        .collect::<Vec<_>>();
    let mut entries = Vec::new();
    for at in first + 1..=first.checked_add(count)? {
        let part = header.part(at)?;
        if part.get(..4)? != b"INDX" {
            return None;
        }
        let (offsets, items) = (long_at(part, 20)? as usize, long_at(part, 24)? as usize);
        for item in 0..items {
            let start = short_at(part, offsets + 4 + item * 2)? as usize;
            let end = match item + 1 < items {
                true => short_at(part, offsets + 6 + item * 2)? as usize,
                false => offsets,
            };
            let body = part.get(start..end)?;
            let length = *body.first()? as usize;
            let key = body.get(1..1 + length)?.to_vec();
            let tags = values(&columns, controls, body.get(1 + length..)?)?;
            if entries.len() >= MAX_ENTRIES {
                return Some(entries);
            }
            entries.push(Entry {
                key,
                tags,
                label: String::new(),
            });
        }
    }
    // 标题：高位是第几条字记录，低十六位是在里面的位置。
    let words = first + count + 1;
    let mut left = MAX_LABELS;
    for entry in &mut entries {
        let label = entry.first(3).and_then(|at| {
            let part = header.part(words + (at >> 16) as usize)?;
            let mut rest = part.get((at & 0xffff) as usize..)?;
            let length = number(&mut rest)? as usize;
            left = left.checked_sub(length)?;
            Some(header.decode(rest.get(..length)?))
        });
        entry.label = label
            .map(|text| text.trim().to_string())
            .unwrap_or_default();
    }
    Some(entries)
}

/// 照 `TAGX` 解一项的值。控制字节说每种值有没有、有几组；占好几位又全是 1 的，后面另写着占多少字节。
fn values(columns: &[Column], controls: usize, body: &[u8]) -> Option<Tags> {
    let (mut control, mut rest) = body.split_at_checked(controls)?;
    let mut wanted = Vec::new();
    for column in columns {
        if column.end {
            control = control.get(1..)?;
            continue;
        }
        let value = control.first()? & column.mask;
        if value == 0 {
            continue;
        }
        if value == column.mask && column.mask.count_ones() > 1 {
            wanted.push((column, None, number(&mut rest)? as usize));
        } else {
            let groups = (value >> column.mask.trailing_zeros()) as usize;
            wanted.push((column, Some(groups * column.each), 0));
        }
    }
    let mut tags = Tags::new();
    for (column, count, bytes) in wanted {
        let mut found = Vec::new();
        match count {
            Some(count) => {
                for _ in 0..count {
                    found.push(number(&mut rest)?);
                }
            }
            None => {
                let (mut part, after) = rest.split_at_checked(bytes)?;
                while !part.is_empty() {
                    found.push(number(&mut part)?);
                }
                rest = after;
            }
        }
        tags.insert(column.tag, found);
    }
    Some(tags)
}

/// 变长的数：一个字节七位，最高位为 1 的是最后一个字节。
fn number(rest: &mut &[u8]) -> Option<u32> {
    let mut value = 0_u32;
    for (at, byte) in rest.iter().enumerate().take(5) {
        value = value << 7 | u32::from(byte & 0x7f);
        if byte & 0x80 != 0 {
            *rest = &rest[at + 1..];
            return Some(value);
        }
    }
    None
}
