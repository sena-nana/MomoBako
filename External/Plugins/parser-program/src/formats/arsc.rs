//! 安卓包的资源表 `resources.arsc`：按编号查出文字和图片的路径，同一编号按语言和屏幕密度各有一份。

use std::collections::HashSet;

use super::axml::{chunk, value, Strings, Value};
use crate::source::{u16_le, u32_le};

const PACKAGE: u16 = 0x0200;
const TYPE: u16 = 0x0201;
/// 引用套引用最多跟这么多层。
const MAX_HOPS: usize = 8;
/// 一次查询最多看这么多个编号，交回这么多份取值。
const MAX_IDS: usize = 256;
const MAX_CHOICES: usize = 1024;

/// 一份取值和它适用的情况。
#[derive(Debug)]
pub struct Choice {
    pub value: Value,
    pub language: String,
    pub region: String,
    /// 每英寸多少点；0 是没写。
    pub density: u16,
}

pub struct Table<'a> {
    bytes: &'a [u8],
    strings: Strings<'a>,
}

impl<'a> Table<'a> {
    pub fn read(bytes: &'a [u8]) -> Option<Self> {
        let (_, head, bytes) = chunk(bytes, 0)?;
        let (_, _, strings) = chunk(bytes, head)?;
        Some(Self {
            bytes: bytes.get(head + strings.len()..)?,
            strings: Strings::read(strings)?,
        })
    }

    /// 一个编号的全部取值，指向别的编号的一直跟到底。
    pub fn choices(&self, id: u32) -> Vec<Choice> {
        let mut found = Vec::new();
        self.follow(id, MAX_HOPS, &mut HashSet::new(), &mut found);
        found
    }

    fn follow(&self, id: u32, hops: usize, seen: &mut HashSet<u32>, found: &mut Vec<Choice>) {
        // 看过的不再看：每个编号都能指着好几个别的，不去重就是指数级的。
        if seen.len() >= MAX_IDS || found.len() >= MAX_CHOICES || !seen.insert(id) {
            return;
        }
        for choice in self.direct(id) {
            match choice.value {
                Value::Reference(next) if hops > 0 => {
                    self.follow(next, hops - 1, seen, found);
                }
                Value::Reference(_) => {}
                _ => found.push(choice),
            }
        }
    }

    /// 编号由包、类型、序号三段组成。
    fn direct(&self, id: u32) -> Vec<Choice> {
        let mut found = Vec::new();
        let mut at = 0;
        while let Some((kind, head, package)) = chunk(self.bytes, at) {
            at += package.len();
            if kind != PACKAGE || u32_le(package, 8) != Some(id >> 24) {
                continue;
            }
            let mut inner = head;
            while let Some((kind, head, body)) = chunk(package, inner) {
                inner += body.len();
                let ours = body.get(8).map(|own| u32::from(*own)) == Some(id >> 16 & 0xFF);
                if kind == TYPE && ours && found.len() < MAX_CHOICES {
                    found.extend(self.entry(body, head, id as usize & 0xFFFF));
                }
            }
        }
        found
    }

    fn entry(&self, body: &[u8], head: usize, wanted: usize) -> Option<Choice> {
        const NONE: usize = u32::MAX as usize;
        const SPARSE: u8 = 1;
        const SHORT: u8 = 2;
        let flags = *body.get(9)?;
        let count = u32_le(body, 12)? as usize;
        let offset = if flags & SPARSE != 0 {
            let rows = body.get(head..)?.chunks_exact(4).take(count);
            let mut rows = rows.filter(|row| u16_le(row, 0).map(usize::from) == Some(wanted));
            usize::from(u16_le(rows.next()?, 2)?) * 4
        } else if wanted >= count {
            return None;
        } else if flags & SHORT != 0 {
            match u16_le(body, head + wanted * 2)? {
                u16::MAX => NONE,
                offset => usize::from(offset) * 4,
            }
        } else {
            u32_le(body, head + wanted * 4)? as usize
        };
        if offset == NONE {
            return None;
        }
        let at = (u32_le(body, 16)? as usize).checked_add(offset)?;
        let (size, flags) = (usize::from(u16_le(body, at)?), u16_le(body, at + 2)?);
        let value = if flags & 8 != 0 {
            // 紧凑写法：头的高八位是类型，后面直接是值。
            let data = u32_le(body, at + 4)?;
            match flags >> 8 {
                1 => Value::Reference(data),
                3 => Value::Text(self.strings.get(data)?),
                _ => Value::Number(data),
            }
        } else if flags & 1 != 0 {
            return None;
        } else {
            value(body, at + size, &self.strings)?
        };
        let config = body.get(20..head)?;
        Some(Choice {
            value,
            language: letters(config.get(8..10)),
            region: letters(config.get(10..12)),
            density: u16_le(config, 14).unwrap_or(0),
        })
    }
}

fn letters(bytes: Option<&[u8]>) -> String {
    let bytes = bytes.unwrap_or_default();
    let letters = bytes.iter().filter(|byte| byte.is_ascii_alphanumeric());
    letters.map(|byte| char::from(*byte)).collect()
}
