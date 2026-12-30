//! 把一个文件的字节变成文字。不是 UTF-8 的也要读：里面的英文路径照样指着文件，认不出的字写成 U+FFFD。

use std::borrow::Cow;

use encoding_rs::{Encoding, ISO_2022_JP, UTF_8};

/// 在开头这么长里找声明的编码、看是不是二进制。
const HEAD: usize = 4_096;

/// 可能是哪几种文字，说得准时只有一种。看着是二进制的报错。
///
/// 次序：文件头的标记；本来就是 UTF-8；声明的编码（`charset=gbk`、`encoding="gbk"`）解得开。都不行时声明的、
/// 当成两个字节一个字的、当成 UTF-8 的各算一种，哪一种里读到引用都算：前两种不会把一个字的后一半认成括号和引号，
/// 后一种不会把单独一个字节后面的字母吃掉。
pub(super) fn readings(bytes: &[u8]) -> Result<Vec<Cow<'_, str>>, String> {
    if let Some((encoding, mark)) = Encoding::for_bom(bytes) {
        let (text, _) = encoding.decode_without_bom_handling(&bytes[mark..]);
        return Ok(vec![text]);
    }
    let head = &bytes[..bytes.len().min(HEAD)];
    if head.contains(&0) {
        return Err("像是二进制".to_string());
    }
    let declared = declared(head);
    // 只有这一种全用 ASCII 的字节写别的字，看着也是 UTF-8。
    let shifted = declared.filter(|encoding| *encoding == ISO_2022_JP);
    if let Some(encoding) = shifted {
        if let Some(text) = encoding.decode_without_bom_handling_and_without_replacement(bytes) {
            return Ok(vec![text]);
        }
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Ok(vec![Cow::Borrowed(text)]);
    }
    let declared = declared.filter(|encoding| *encoding != UTF_8);
    let mut found = Vec::new();
    if let Some(encoding) = declared {
        let (text, failed) = encoding.decode_without_bom_handling(bytes);
        // 一个字节一个字的编码什么都解得开，解开了也不说明声明得对。
        if !failed && !encoding.is_single_byte() {
            return Ok(vec![text]);
        }
        found.push(text);
    }
    found.push(Cow::Owned(paired(bytes)));
    found.push(String::from_utf8_lossy(bytes));
    Ok(found)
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
