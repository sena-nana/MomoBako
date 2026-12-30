//! 把一个文件的字节变成文字。不是 UTF-8 的也要读：里面的英文路径照样指着文件，认不出的字写成 U+FFFD。

use std::borrow::Cow;

use encoding_rs::{Encoding, ISO_2022_JP, UTF_16BE, UTF_16LE, UTF_8};

/// 在开头这么长里找声明的编码、看是不是二进制。
const HEAD: usize = 4_096;

/// 一个文件用什么编码写的，看开头就定。
pub(super) struct Script {
    /// 文件头的标记说的，和标记有多长。
    marked: Option<(&'static Encoding, usize)>,
    /// 写着的（`charset=gbk`、`encoding="gbk"`）。
    declared: Option<&'static Encoding>,
    /// 有零字节又没有标记：二进制，或者没写标记的 UTF-16。
    zeros: bool,
}

impl Script {
    pub(super) fn of(bytes: &[u8]) -> Self {
        let head = &bytes[..bytes.len().min(HEAD)];
        Self {
            marked: Encoding::for_bom(head),
            declared: declared(head),
            zeros: head.contains(&0),
        }
    }

    /// 文件头的标记有多长。
    pub(super) fn mark(&self) -> usize {
        self.marked.map_or(0, |(_, length)| length)
    }

    /// 从中间断开就解不对，只能整个读。
    pub(super) fn is_one_piece(&self) -> bool {
        let wide = |(encoding, _): (&'static Encoding, usize)| encoding != UTF_8;
        self.zeros || self.marked.is_some_and(wide) || self.declared == Some(ISO_2022_JP)
    }

    /// 可能是哪几种文字，说得准时只有一种；另外交回是不是像二进制，说不准看没看全。
    ///
    /// 次序：文件头的标记；本来就是 UTF-8；声明的编码解得开。都不行时声明的、当成两个字节一个字的、当成 UTF-8 的
    /// 各算一种，哪一种里读到引用都算：前两种不会把一个字的后一半认成括号和引号，后一种不会把单独一个字节后面的字母吃掉。
    pub(super) fn readings<'a>(&self, bytes: &'a [u8]) -> (Vec<Cow<'a, str>>, bool) {
        if let Some((encoding, _)) = self.marked {
            let (text, _) = encoding.decode_without_bom_handling(bytes);
            return (vec![text], false);
        }
        if self.zeros {
            let zeros = |from: usize| bytes[from..].iter().step_by(2).filter(|byte| **byte == 0);
            // 英文写成 UTF-16 时零都在同一边。
            let wide = match bytes.len() > 1 && zeros(1).count() > zeros(0).count() {
                true => UTF_16LE,
                false => UTF_16BE,
            };
            let (wide, _) = wide.decode_without_bom_handling(bytes);
            return (vec![wide, String::from_utf8_lossy(bytes)], true);
        }
        // 只有这一种全用 ASCII 的字节写别的字，看着也是 UTF-8。
        let shifted = self.declared.filter(|encoding| *encoding == ISO_2022_JP);
        let shifted =
            shifted.and_then(|one| one.decode_without_bom_handling_and_without_replacement(bytes));
        if let Some(text) = shifted {
            return (vec![text], false);
        }
        if let Ok(text) = std::str::from_utf8(bytes) {
            return (vec![Cow::Borrowed(text)], false);
        }
        let declared = self.declared.filter(|encoding| *encoding != UTF_8);
        let mut found = Vec::new();
        if let Some(encoding) = declared {
            let (text, failed) = encoding.decode_without_bom_handling(bytes);
            // 一个字节一个字的编码什么都解得开，解开了也不说明声明得对。
            if !failed && !encoding.is_single_byte() {
                return (vec![text], false);
            }
            found.push(text);
        }
        found.push(Cow::Owned(paired(bytes)));
        found.push(String::from_utf8_lossy(bytes));
        (found, false)
    }
}

/// 网页、样式表和 XML 里写着的编码。
fn declared(head: &[u8]) -> Option<&'static Encoding> {
    let head = String::from_utf8_lossy(head).to_ascii_lowercase();
    ["charset", "encoding"].into_iter().find_map(|mark| {
        let mut places = head.match_indices(mark);
        places.find_map(|(at, _)| {
            let label = head[at + mark.len()..].trim_start_matches(['=', ' ', '"', '\'']);
            let end = label.find(|letter: char| {
                !letter.is_ascii_alphanumeric() && !matches!(letter, '-' | '_' | ':' | '.')
            });
            Encoding::for_label(&label.as_bytes()[..end.unwrap_or(label.len())])
        })
    })
}

/// 不是 ASCII 的字节带着后面一个一起换掉，中日韩的旧编码都是这样写一个字。
fn paired(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(byte) = bytes.get(at) {
        at += 1;
        if byte.is_ascii() {
            text.push(char::from(*byte));
            continue;
        }
        text.push(char::REPLACEMENT_CHARACTER);
        at += usize::from(bytes.get(at).is_some_and(|next| *next >= 0x40));
    }
    text
}
