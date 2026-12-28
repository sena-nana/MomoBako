//! 程序里的版本信息资源：一棵由「长度、值的长度、类型、名字、值、下一层」组成的树。

use std::collections::BTreeMap;

use crate::source::{u16_le, u32_le};
use crate::text::utf16;

/// 正常只有四层：总表、文字表、语言、一条。
const MAX_DEPTH: usize = 4;
const MAX_TEXTS: usize = 64;

#[derive(Debug, Default)]
pub struct Info {
    texts: BTreeMap<String, String>,
    file: Option<[u16; 4]>,
}

impl Info {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.texts.get(key).map(String::as_str)
    }

    /// 产品版本里没有数字的用文件版本，都没写的用数字的那份。
    pub fn version(&self) -> Option<String> {
        let written = ["ProductVersion", "FileVersion"];
        let mut written = written.into_iter().filter_map(|key| self.get(key));
        written.find_map(crate::naming::version).or_else(|| {
            let parts = self.file?.map(|part| part.to_string());
            crate::naming::version(&parts.join("."))
        })
    }

    pub fn mentions(&self, word: &str) -> bool {
        self.texts.values().any(|text| text.contains(word))
    }
}

pub fn read(bytes: &[u8]) -> Info {
    let mut info = Info::default();
    visit(bytes, 0, &mut info);
    info
}

/// 一个节点，交回它占多长。
fn visit(bytes: &[u8], depth: usize, info: &mut Info) -> Option<usize> {
    let len = usize::from(u16_le(bytes, 0)?);
    let value_len = usize::from(u16_le(bytes, 2)?);
    let text = u16_le(bytes, 4)? == 1;
    let node = bytes.get(..len).filter(|node| node.len() >= 6)?;
    let name = utf16(&node[6..]);
    let mut at = align(6 + (name.encode_utf16().count() + 1) * 2);
    // 文字的长度按字算，别的按字节算。有的工具写错，超出去的截到末尾。
    let value_len = value_len * if text { 2 } else { 1 };
    let value = node.get(at..(at + value_len).min(len)).unwrap_or_default();
    if depth == 0 && u32_le(value, 0) == Some(0xFEEF_04BD) {
        let high = |at: usize| u32_le(value, at).unwrap_or(0);
        let halves = |number: u32| [(number >> 16) as u16, number as u16];
        let ([a, b], [c, d]) = (halves(high(8)), halves(high(12)));
        info.file = Some([a, b, c, d]);
    }
    if depth == MAX_DEPTH - 1 {
        let text = utf16(value);
        let text = text.trim();
        // 有几种语言时留第一种。
        if !text.is_empty() && info.texts.len() < MAX_TEXTS {
            info.texts.entry(name).or_insert_with(|| text.into());
        }
        return Some(len);
    }
    at = align(at + value_len);
    while let Some(rest) = node.get(at..).filter(|rest| rest.len() >= 6) {
        let step = visit(rest, depth + 1, info).filter(|step| *step >= 6)?;
        at = align(at + step);
    }
    Some(len)
}

fn align(at: usize) -> usize {
    at.next_multiple_of(4)
}
