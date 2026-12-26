//! 包里的名字：旧 ZIP 按当地编码存的要猜回来，路径要去掉能写到别处去的部分。

use encoding_rs::{BIG5, GB18030, SHIFT_JIS};

/// 猜编码时最多看这么多字节。
const SAMPLE: usize = 256 * 1024;

/// 把一个包的名字都变成文字。是 UTF-8 的照用；其余的合在一起猜，同一个包里用的是同一种编码。
///
/// 算法：按日文解没有错字、有平假名或片假名、而且比半角片假名多的是日文（中文按日文解会冒出一串半角
/// 片假名）；否则依次试简体、繁体、日文，头一个没有错字的就是；都不行按简体解，错字照留。
pub fn decode(names: &[Vec<u8>]) -> Vec<String> {
    let mut sample = Vec::new();
    for name in names
        .iter()
        .filter(|name| std::str::from_utf8(name).is_err())
    {
        if sample.len() > SAMPLE {
            break;
        }
        sample.extend_from_slice(name);
        sample.push(b'\n');
    }
    let clean = |encoding: &'static encoding_rs::Encoding| {
        encoding.decode_without_bom_handling_and_without_replacement(&sample)
    };
    let japanese = clean(SHIFT_JIS).is_some_and(|text| {
        let kana = text
            .chars()
            .filter(|c| ('\u{3041}'..='\u{30fa}').contains(c))
            .count();
        let half = text
            .chars()
            .filter(|c| ('\u{ff61}'..='\u{ff9f}').contains(c))
            .count();
        kana > half
    });
    let encoding = if japanese {
        SHIFT_JIS
    } else {
        [GB18030, BIG5, SHIFT_JIS]
            .into_iter()
            .find(|encoding| clean(encoding).is_some())
            .unwrap_or(GB18030)
    };
    names
        .iter()
        .map(|name| match std::str::from_utf8(name) {
            Ok(text) => text.to_string(),
            Err(_) => encoding.decode_without_bom_handling(name).0.into_owned(),
        })
        .collect()
}

/// 规整成用 `/` 分隔的相对路径。带 `..` 的、什么都不剩的不要。
pub fn clean(name: &str) -> Option<String> {
    let mut parts = Vec::new();
    for part in name.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => return None,
            // 盘符。
            drive if parts.is_empty() && drive.len() == 2 && drive.ends_with(':') => {}
            part => parts.push(part.replace(|c: char| c.is_control(), "_")),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// 系统自动生成的文件，不列出来。
pub fn system_file(name: &str) -> bool {
    let file = file_name(name);
    name.starts_with("__MACOSX/")
        || name == "__MACOSX"
        || matches!(file, ".DS_Store" | "Thumbs.db" | "desktop.ini")
}

pub fn file_name(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

/// 不带目录和扩展名的小写文件名。
pub fn stem(name: &str) -> String {
    let file = file_name(name);
    file.rsplit_once('.')
        .map_or(file, |(stem, _)| stem)
        .to_lowercase()
}

pub fn extension(name: &str) -> String {
    match file_name(name).rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => extension.to_lowercase(),
        _ => String::new(),
    }
}
