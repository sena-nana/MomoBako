//! 苹果的二进制属性表，只读 Procreate 画布的尺寸。

use crate::bytes::SHORT;

/// 一个字典最多几个键，一份归档最多看几项。两样相乘就是要比较的次数。
const MAX_KEYS: usize = 1024;
const MAX_LISTED: usize = 50_000;
/// 表里最多这么多项。
const MAX_OBJECTS: usize = 2_000_000;

struct Table<'a> {
    bytes: &'a [u8],
    offsets: Vec<usize>,
    /// 引用占几个字节。
    wide: usize,
}

fn number(bytes: &[u8]) -> usize {
    bytes.iter().fold(0_usize, |sum, byte| {
        sum.wrapping_shl(8) | usize::from(*byte)
    })
}

impl<'a> Table<'a> {
    fn read(bytes: &'a [u8]) -> Result<Self, String> {
        if !bytes.starts_with(b"bplist00") || bytes.len() < 40 {
            return Err("不是二进制属性表".into());
        }
        let tail = &bytes[bytes.len() - 32..];
        let (each, wide) = (usize::from(tail[6]), usize::from(tail[7]));
        let (count, table) = (number(&tail[8..16]), number(&tail[24..32]));
        if !(1..=8).contains(&each) || !(1..=8).contains(&wide) || count > MAX_OBJECTS {
            return Err("属性表损坏".into());
        }
        let end = table.checked_add(count * each).ok_or(SHORT)?;
        let table = bytes.get(table..end).ok_or(SHORT)?;
        Ok(Self {
            bytes,
            offsets: table.chunks_exact(each).map(number).collect(),
            wide,
        })
    }

    /// 一项的种类、长度和内容从哪里起。
    fn head(&self, index: usize) -> Option<(u8, usize, usize)> {
        let at = *self.offsets.get(index)?;
        let mark = *self.bytes.get(at)?;
        let (kind, short) = (mark >> 4, usize::from(mark & 15));
        // 长度写不下时后面跟着一个整数。
        if short == 15 && kind != 0 {
            let size = 1_usize << (self.bytes.get(at + 1)? & 7).min(3);
            let length = self.bytes.get(at + 2..at + 2 + size)?;
            return Some((kind, number(length), at + 2 + size));
        }
        Some((kind, short, at + 1))
    }

    fn text(&self, index: usize) -> Option<String> {
        let (kind, length, at) = self.head(index)?;
        match kind {
            5 => {
                let text = self.bytes.get(at..at.checked_add(length)?)?;
                Some(String::from_utf8_lossy(text).into_owned())
            }
            6 => {
                let end = at.checked_add(length.checked_mul(2)?)?;
                let units = self.bytes.get(at..end)?;
                let text = encoding_rs::UTF_16BE.decode_without_bom_handling(units).0;
                Some(text.into_owned())
            }
            _ => None,
        }
    }

    fn items(&self, at: usize, count: usize) -> Option<impl Iterator<Item = usize> + 'a> {
        let end = at.checked_add(count.checked_mul(self.wide)?)?;
        Some(self.bytes.get(at..end)?.chunks_exact(self.wide).map(number))
    }

    /// 这一项是不是这个词。先比长度，免得一遍遍解开很长的文字。
    fn is(&self, index: usize, word: &str) -> bool {
        let same = self.head(index).is_some_and(|head| head.1 == word.len());
        same && self.text(index).as_deref() == Some(word)
    }

    /// 字典里一个键的值是第几项。
    fn value(&self, index: usize, key: &str) -> Option<usize> {
        let (kind, count, at) = self.head(index)?;
        if kind != 13 || count > MAX_KEYS {
            return None;
        }
        let mut keys = self.items(at, count)?;
        let place = keys.position(|item| self.is(item, key))?;
        self.items(at + count * self.wide, count)?.nth(place)
    }
}

/// 归档里带 `size` 的那一项就是画布，值是 `{宽, 高}` 这样的文字。
pub fn canvas_size(bytes: &[u8]) -> Result<(u32, u32), String> {
    let table = Table::read(bytes)?;
    let root = number(&bytes[bytes.len() - 16..bytes.len() - 8]);
    let objects = table.value(root, "$objects").ok_or("属性表里没有内容")?;
    let (_, count, at) = table.head(objects).ok_or(SHORT)?;
    let objects = table.items(at, count).ok_or(SHORT)?;
    let objects = objects.take(MAX_LISTED).collect::<Vec<_>>();
    let found = objects.iter().find_map(|item| {
        let (kind, length, at) = table.head(table.value(*item, "size")?)?;
        // 归档里的引用是编号，指着第几项。
        if kind != 8 {
            return None;
        }
        let place = number(table.bytes.get(at..at + length + 1)?);
        let text = table.text(*objects.get(place)?)?;
        let sides = text.trim_matches(['{', '}']).split(',');
        let sides = sides.map(|side| side.trim().parse::<f64>().ok());
        match sides.collect::<Option<Vec<_>>>()?[..] {
            [width, height] if width >= 1.0 && height >= 1.0 && width.max(height) <= 1e6 => {
                Some((width as u32, height as u32))
            }
            _ => None,
        }
    });
    found.ok_or_else(|| "没有写画布的尺寸".into())
}
