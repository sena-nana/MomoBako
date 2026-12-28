//! 一本书的资料：书自己写着的，加上名字里看得出来的卷号，换成元数据字段。

use momobako_mutsuki_plugin_sdk::candidates::{put_number, put_text};
use serde_json::{json, Map, Value};

use crate::markup::plain;

/// 简介最多留这么多字。
const DESCRIPTION_CHARS: usize = 5_000;

/// 书自己写着的资料，没写的是空的。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub title: String,
    pub author: String,
    pub publisher: String,
    pub language: String,
    pub isbn: String,
    pub series: String,
    pub volume: Option<f64>,
    pub published: String,
    pub description: String,
}

/// 多大的一本：文字书说多少字，一页一页的说多少页。
pub enum Size {
    Pages(usize),
    Words(usize),
}

/// 换成元数据字段。书名没写或写的是软件自动填的，用文件名。
pub fn fields(info: Info, path: &str, size: Size) -> Map<String, Value> {
    let name = file_name(path);
    let title = tidy(&info.title);
    let named = is_filler(&title);
    let title = if named { name.clone() } else { title };
    let mut series = tidy(&info.series);
    let mut volume = info
        .volume
        .filter(|volume| *volume > 0.0 && volume.is_finite());
    if series.is_empty() {
        // 名字里明写着第几卷的，前面那截就是系列名；书名和文件名都看。
        if let Some((prefix, number)) = [&title, &name].into_iter().find_map(|name| volume_in(name))
        {
            series = prefix;
            volume = volume.or(Some(number));
        }
    }
    let mut fields = Map::new();
    let description = plain(&info.description);
    let description = description.trim().chars().take(DESCRIPTION_CHARS);
    for (key, value) in [
        ("title", title),
        ("author", tidy(&info.author)),
        ("publisher", tidy(&info.publisher)),
        ("language", tidy(&info.language)),
        ("isbn", isbn(&info.isbn).unwrap_or_default()),
        ("series", series),
        ("publishedAt", day(&info.published)),
        ("description", description.collect()),
    ] {
        put_text(&mut fields, key, &value);
    }
    if let Some(volume) = volume {
        let whole = volume.fract() == 0.0;
        let value = if whole {
            json!(volume as u64)
        } else {
            json!(volume)
        };
        fields.insert("volumeNumber".into(), value);
    }
    match size {
        Size::Pages(count) => put_number(&mut fields, "pageCount", Some(count as u64)),
        Size::Words(count) => put_number(&mut fields, "wordCount", Some(count as u64)),
    }
    fields
}

fn tidy(text: &str) -> String {
    let text = text.replace('\0', "");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 文件名，去掉扩展名。
fn file_name(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    tidy(&stem.replace('_', " "))
}

/// 转换软件自己填的标题，不是书名。
fn is_filler(title: &str) -> bool {
    let title = title.to_lowercase();
    let made_by = [
        "microsoft word",
        "microsoft powerpoint",
        "powerpoint 演示文稿",
    ];
    let source = [
        ".doc", ".docx", ".wps", ".indd", ".tex", ".dvi", ".pdf", ".ps", ".rtf", ".txt", ".qxd",
        ".ppt", ".pptx", ".html", ".htm", ".cdr",
    ];
    title.is_empty()
        || made_by.iter().any(|name| title.starts_with(name))
        || source.iter().any(|ending| title.ends_with(ending))
        || matches!(title.as_str(), "untitled" | "unknown" | "未知" | "未命名" | "无标题")
        || title.starts_with("untitled-")
        // 编码坏了的。
        || title.contains('\u{fffd}')
}

/// 名字里明写着的卷号和它前面的系列名：`潮汐邮局 第二卷`、`潮汐邮局 Vol.2`。光一个数字的不算，常是书名的一部分。
fn volume_in(name: &str) -> Option<(String, f64)> {
    let series = |before: &str| {
        let before = before.trim_end_matches([' ', '-', '—', ':', '：', ',', '，', '(', '（', '·']);
        (before.chars().count() > 1).then(|| before.to_string())
    };
    for (at, _) in name.match_indices('第') {
        let rest = &name[at + '第'.len_utf8()..];
        let end = rest.find(['卷', '册', '部', '集']);
        let Some(end) = end else { continue };
        if let (Some(number), Some(series)) = (number(rest[..end].trim()), series(&name[..at])) {
            return Some((series, number));
        }
    }
    let lower = name.to_ascii_lowercase();
    // 小写以后长度不变，位置对得上。
    for mark in ["vol.", "vol ", "volume "] {
        let Some(at) = lower.rfind(mark) else {
            continue;
        };
        let rest = lower[at + mark.len()..].trim_start();
        let digits = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        if let (Ok(number), Some(series)) = (rest[..digits].parse(), series(&name[..at])) {
            return Some((series, number));
        }
    }
    None
}

/// 阿拉伯数字，或者九十九以内的汉字数字。
fn number(text: &str) -> Option<f64> {
    if let Ok(number) = text.parse::<u32>() {
        return Some(f64::from(number));
    }
    let digit = |c: char| {
        "一二三四五六七八九"
            .chars()
            .position(|d| d == c)
            .map(|at| at as u32 + 1)
    };
    let chars = text.chars().collect::<Vec<_>>();
    let number = match chars[..] {
        ['十'] => 10,
        ['十', ones] => 10 + digit(ones)?,
        [tens, '十'] => digit(tens)? * 10,
        [tens, '十', ones] => digit(tens)? * 10 + digit(ones)?,
        [one] => digit(one)?,
        _ => return None,
    };
    Some(f64::from(number))
}

/// `2026-12-01T00:00:00+00:00` 只留日期，免得界面按时区换算到前一天。`D:20260102…` 是 PDF 的写法。
pub fn day(text: &str) -> String {
    let text = text.trim();
    let digits = text.strip_prefix("D:").unwrap_or(text);
    if digits.len() >= 8 && digits.as_bytes()[..8].iter().all(u8::is_ascii_digit) {
        return format!("{}-{}-{}", &digits[..4], &digits[4..6], &digits[6..8]);
    }
    // calibre 不知道日期时写公元 101 年。
    let day = text.split('T').next().unwrap_or(text);
    let known = !day.starts_with("0101") && day.starts_with(|c: char| c.is_ascii_digit());
    if known {
        day.to_string()
    } else {
        String::new()
    }
}

/// 是 ISBN 的话去掉前缀和连字符交回。标识符里还会有 UUID 和书店编号，靠长度和校验位分辨。
pub fn isbn(text: &str) -> Option<String> {
    let text = text.trim().to_uppercase();
    let text = text.trim_start_matches("URN:").trim_start_matches("ISBN");
    let text = text.trim_start_matches(':').replace(['-', ' '], "");
    let digits = text
        .chars()
        .enumerate()
        .map(|(index, c)| match c {
            'X' if index == 9 => Some(10),
            _ => c.to_digit(10),
        })
        .collect::<Option<Vec<_>>>()?;
    let valid = match digits.len() {
        10 => {
            let sum = digits.iter().zip((1..=10).rev()).map(|(d, w)| d * w);
            sum.sum::<u32>() % 11 == 0
        }
        13 => {
            let sum = digits.iter().zip([1, 3].into_iter().cycle());
            let book = text.starts_with("978") || text.starts_with("979");
            book && sum.map(|(d, w)| d * w).sum::<u32>() % 10 == 0
        }
        _ => false,
    };
    valid.then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isbn_needs_a_valid_check_digit() {
        assert_eq!(isbn("0-8044-2957-X").as_deref(), Some("080442957X"));
        assert_eq!(isbn("ISBN:9787020002207").as_deref(), Some("9787020002207"));
        assert_eq!(isbn("9787020002208"), None);
        assert_eq!(isbn("1234567890123"), None);
    }

    /// 自动填的标题不要，用文件名；名字里写着第几卷的认出系列。
    #[test]
    fn names_stand_in_for_missing_details() {
        let named = |title: &str, path: &str| {
            let info = Info {
                title: title.into(),
                ..Info::default()
            };
            let mut fields = fields(info, path, Size::Pages(3));
            let mut take = |key: &str| fields.remove(key).unwrap_or(Value::Null);
            (take("title"), take("series"), take("volumeNumber"))
        };
        assert_eq!(
            named("Microsoft Word - 稿子.doc", "书/潮汐邮局_第十二卷.pdf"),
            (json!("潮汐邮局 第十二卷"), json!("潮汐邮局"), json!(12))
        );
        assert_eq!(
            named("Tides Vol. 3", "a.pdf"),
            (json!("Tides Vol. 3"), json!("Tides"), json!(3))
        );
        assert_eq!(
            named("Python 3", "a.pdf"),
            (json!("Python 3"), Value::Null, Value::Null)
        );
    }

    #[test]
    fn dates_keep_only_the_day() {
        assert_eq!(day("2008-07-01T00:00:00+00:00"), "2008-07-01");
        assert_eq!(day("D:20210402083000Z"), "2021-04-02");
        assert_eq!(day("2019"), "2019");
        assert_eq!(day("0101-01-01T00:00:00+00:00"), "");
    }
}
