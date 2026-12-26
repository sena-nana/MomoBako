//! 安卓包里的二进制 XML：一份文字表，接着一串开始和结束标签。只读开始标签的属性。

use crate::source::{u16_le, u32_le};
use crate::text::utf16;

const STRING_POOL: u16 = 0x0001;
const RESOURCE_IDS: u16 = 0x0180;
const START_TAG: u16 = 0x0102;
const MAX_STRINGS: usize = 500_000;
const MAX_TAGS: usize = 100_000;
/// 一段文字最长多少字节，更长的当没写；全部标签的文字加起来最多多少。
const MAX_TEXT: usize = 8 * 1024;
const MAX_TEXTS: usize = 32 * 1024 * 1024;

/// 一段数据的头：类型、头长、总长。
pub fn chunk(bytes: &[u8], at: usize) -> Option<(u16, usize, &[u8])> {
    let kind = u16_le(bytes, at)?;
    let head = usize::from(u16_le(bytes, at + 2)?);
    let len = u32_le(bytes, at + 4)? as usize;
    let body = bytes.get(at..at.checked_add(len)?)?;
    (len >= 8 && head <= len).then_some((kind, head, body))
}

/// 文字表。文字留在原处，用到哪条取哪条。
pub struct Strings<'a> {
    bytes: &'a [u8],
    count: usize,
    start: usize,
    utf8: bool,
}

impl<'a> Strings<'a> {
    /// `bytes` 是这一段的全部。
    pub fn read(bytes: &'a [u8]) -> Option<Self> {
        Some(Self {
            count: (u32_le(bytes, 8)? as usize).min(MAX_STRINGS),
            utf8: u32_le(bytes, 16)? & 0x100 != 0,
            start: u32_le(bytes, 20)? as usize,
            bytes,
        })
    }

    pub fn get(&self, index: u32) -> Option<String> {
        let index = index as usize;
        if index >= self.count {
            return None;
        }
        let at = self
            .start
            .checked_add(u32_le(self.bytes, 28 + index * 4)? as usize)?;
        if self.utf8 {
            // 先是按字数的长度，再是按字节的，各占一到两个字节。
            let (_, at) = self.length(at, 1)?;
            let (len, at) = self.length(at, 1).filter(|(len, _)| *len <= MAX_TEXT)?;
            let text = self.bytes.get(at..at.checked_add(len)?)?;
            return Some(String::from_utf8_lossy(text).into_owned());
        }
        let (len, at) = self.length(at, 2).filter(|(len, _)| *len <= MAX_TEXT)?;
        let text = self.bytes.get(at..at.checked_add(len * 2)?)?;
        Some(utf16(text))
    }

    /// 长度超过七位（或十五位）时占两格，交回长度和后面的位置。
    fn length(&self, at: usize, size: usize) -> Option<(usize, usize)> {
        let unit = |at: usize| match size {
            1 => self.bytes.get(at).map(|byte| usize::from(*byte)),
            _ => u16_le(self.bytes, at).map(usize::from),
        };
        let bits = size * 8 - 1;
        let first = unit(at)?;
        if first >> bits == 0 {
            return Some((first, at + size));
        }
        let len = (first & ((1 << bits) - 1)) << (size * 8) | unit(at + size)?;
        Some((len, at + size * 2))
    }
}

/// 属性的值。
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Text(String),
    Number(u32),
    /// 指向资源表。
    Reference(u32),
}

pub struct Attribute {
    /// 属性在系统里的编号，没有的是 0。改过名字的包只能靠它认。
    pub id: u32,
    pub name: String,
    pub value: Value,
}

pub struct Tag {
    pub name: String,
    pub attributes: Vec<Attribute>,
}

impl Tag {
    /// 按编号或名字取一个属性。
    pub fn get(&self, id: u32, name: &str) -> Option<&Value> {
        let found = self.attributes.iter();
        let mut found = found.filter(|attribute| match attribute.id {
            0 => attribute.name == name,
            own => own == id,
        });
        found.next().map(|attribute| &attribute.value)
    }
}

/// 一个带类型的值，资源表里也是这个写法。
pub fn value(bytes: &[u8], at: usize, strings: &Strings) -> Option<Value> {
    let data = u32_le(bytes, at + 4)?;
    Some(match bytes.get(at + 3)? {
        1 => Value::Reference(data),
        3 => Value::Text(strings.get(data)?),
        _ => Value::Number(data),
    })
}

/// 按先后列出全部开始标签。
pub fn tags(bytes: &[u8]) -> Result<Vec<Tag>, String> {
    let bad = "清单不完整";
    let (_, mut at, bytes) = chunk(bytes, 0).ok_or(bad)?;
    let mut strings = None;
    let mut ids = Vec::new();
    let mut tags = Vec::new();
    let mut left = MAX_TEXTS;
    while let Some((kind, head, body)) = chunk(bytes, at) {
        match kind {
            STRING_POOL if strings.is_none() => strings = Strings::read(body),
            RESOURCE_IDS => {
                let rows = body.get(head..).unwrap_or_default();
                ids = rows
                    .chunks_exact(4)
                    .filter_map(|row| u32_le(row, 0))
                    .collect();
            }
            START_TAG => {
                let strings = strings.as_ref().ok_or(bad)?;
                tags.push(tag(body, head, strings, &ids, &mut left).ok_or(bad)?);
                if tags.len() > MAX_TAGS || left == 0 {
                    return Err(bad.into());
                }
            }
            _ => {}
        }
        at += body.len();
    }
    Ok(tags)
}

/// `left` 是还能取多少文字，几十万个属性能指着同一段。
fn tag(body: &[u8], head: usize, strings: &Strings, ids: &[u32], left: &mut usize) -> Option<Tag> {
    let start = head + usize::from(u16_le(body, head + 8)?);
    let step = usize::from(u16_le(body, head + 10)?).max(20);
    let count = usize::from(u16_le(body, head + 12)?);
    let attributes = (0..count).map_while(|index| {
        let at = start + index * step;
        let name = u32_le(body, at + 4)?;
        let own = Attribute {
            id: ids.get(name as usize).copied().unwrap_or(0),
            name: strings.get(name).unwrap_or_default(),
            value: value(body, at + 12, strings).unwrap_or(Value::Number(0)),
        };
        let text = match &own.value {
            Value::Text(text) => text.len(),
            _ => 0,
        };
        *left = left.saturating_sub(own.name.len() + text + 20);
        (*left > 0).then_some(own)
    });
    let attributes = attributes.collect();
    let name = strings.get(u32_le(body, head + 4)?)?;
    *left = left.saturating_sub(name.len());
    Some(Tag { name, attributes })
}
