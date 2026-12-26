//! 认文字编码。游戏和老软件带的说明、配置常是 GBK 或 Shift-JIS，不写明是哪种。

use encoding_rs::{Encoding, GBK, SHIFT_JIS, UTF_16BE, UTF_16LE};

use crate::source::{small_file, u16_le};
use std::path::Path;

/// 说明和清单这类文字文件最多读这么大。
pub const MAX_TEXT: u64 = 2 * 1024 * 1024;

/// 读一份文字文件；读不出来的没有。
pub fn read(path: &Path) -> Option<String> {
    match small_file(path, MAX_TEXT) {
        Ok(bytes) => Some(decode(&bytes)),
        Err(error) => {
            eprintln!("text not read {}: {error}", path.display());
            None
        }
    }
}

/// 有字节序标记的照标记，是 UTF-8 的照 UTF-8，剩下的在 GBK 和 Shift-JIS 里挑。
pub fn decode(bytes: &[u8]) -> String {
    let marked = Encoding::for_bom(bytes).map(|(encoding, _)| encoding);
    if let Some(encoding) = marked {
        return encoding.decode(bytes).0.into_owned();
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_string();
    }
    if let Some(encoding) = wide(bytes) {
        return encoding.decode(bytes).0.into_owned();
    }
    let (japanese, _, broken) = SHIFT_JIS.decode(bytes);
    if !broken && kana(&japanese) {
        return japanese.into_owned();
    }
    let (chinese, _, chinese_broken) = GBK.decode(bytes);
    if chinese_broken && !broken {
        return japanese.into_owned();
    }
    chinese.into_owned()
}

/// 没有标记的 UTF-16：隔一个字节就是 0。
fn wide(bytes: &[u8]) -> Option<&'static Encoding> {
    let head = &bytes[..bytes.len().min(256)];
    let zeros = |odd: usize| {
        let skipped = head.iter().skip(odd).step_by(2);
        skipped.filter(|byte| **byte == 0).count()
    };
    let half = head.len() / 4;
    match (zeros(0) > half, zeros(1) > half) {
        (false, true) => Some(UTF_16LE),
        (true, false) => Some(UTF_16BE),
        _ => None,
    }
}

/// 平假名和全角片假名占到两成才算日文：GBK 的字凑巧也能解成几个假名。半角片假名不算，GBK 的字解出来多半是它。
fn kana(text: &str) -> bool {
    let kana = text.chars().filter(|c| matches!(c, 'ぁ'..='ヿ')).count();
    let other = text.chars().filter(|c| !c.is_ascii()).count();
    kana * 5 >= other && kana > 0
}

/// 固定长度的 UTF-16LE 文字，到第一个 0 为止。
pub fn utf16(bytes: &[u8]) -> String {
    let units =
        (0..bytes.len() / 2).map_while(|at| u16_le(bytes, at * 2).filter(|unit| *unit != 0));
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// 固定长度的单字节文字，到第一个 0 为止，不认得的字符整个不要。
pub fn ascii(bytes: &[u8]) -> Option<String> {
    let end = bytes.iter().position(|byte| *byte == 0);
    let text = &bytes[..end.unwrap_or(bytes.len())];
    let plain = text.iter().all(|byte| (0x20..0x7F).contains(byte));
    let text = plain.then(|| String::from_utf8_lossy(text).trim().to_string());
    text.filter(|text| !text.is_empty())
}

/// 截到最多 `most` 个字，截断的末尾加省略号；控制字符换成空格，连着的空白并成一个。
pub fn short(text: &str, most: usize) -> String {
    let text = one_line(text);
    if text.chars().count() <= most {
        return text;
    }
    let cut: String = text.chars().take(most.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// 换行、制表符和控制字符都当空白，连着的并成一个。
pub fn one_line(text: &str) -> String {
    let mut line = String::new();
    for c in text.chars() {
        // 换文字方向的控制符能让名字看着像别的，去掉。
        if matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
        {
            continue;
        }
        if c.is_whitespace() || c.is_control() {
            if !line.ends_with(' ') && !line.is_empty() {
                line.push(' ');
            }
        } else {
            line.push(c);
        }
    }
    line.trim_end().to_string()
}
