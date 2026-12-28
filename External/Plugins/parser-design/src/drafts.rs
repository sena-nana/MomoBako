//! 从文件名看出是哪份设计的第几稿：「海报 v2」「海报_v03」「海报第2稿」「海报 终稿」「海报 (2)」「海报 副本 2」。
//!
//! 从末尾一段一段去掉版本后缀，剩下的就是这份设计的名字。没有数字的「终稿」要看旁边同名的排到第几，
//! 排在最大的后面；没有后缀的原稿只有旁边真有别的稿时才算第 1 稿。

use std::collections::HashMap;

/// 文件名里读出来的稿。
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub title: String,
    /// 写着的号；只写「终稿」的没有。
    number: Option<f64>,
    last: bool,
}

/// 表示最后一稿的词，长的在前。
const LAST: &[&str] = &[
    "最终稿",
    "最终版",
    "终稿",
    "终版",
    "定稿",
    "最终",
    "final",
    "finished",
];
const COPY: &[&str] = &["副本", "copy"];

/// 名字（不带扩展名）里的版本后缀；没有就是 `None`。
pub fn parse(stem: &str) -> Option<Draft> {
    let mut left = trim(stem);
    let mut numbers = Vec::new();
    let mut last = false;
    let mut found = false;
    while let Some((before, mark)) = suffix(left) {
        // 去掉以后什么都不剩的，那本来就是名字。
        if !before.chars().any(char::is_alphanumeric) {
            break;
        }
        found = true;
        match mark {
            Mark::Number(number) => numbers.push(number),
            Mark::Last(number) => {
                last = true;
                numbers.extend(number);
            }
            // 「副本 2」后面的号已经收进来了，光写「副本」是第二份。
            Mark::Copy if numbers.is_empty() && !last => numbers.push(2.0),
            Mark::Copy => {}
        }
        left = before;
    }
    // 几个后缀叠着时，写在前面的才是稿号：「v3 (2)」是第 3 稿的又一份。
    found.then(|| Draft {
        title: left.to_string(),
        number: numbers.last().copied(),
        last,
    })
}

enum Mark {
    Number(f64),
    Last(Option<f64>),
    Copy,
}

const GAPS: &[char] = &[' ', '_', '-', '.', '·', '　', '—', '–'];

fn trim(text: &str) -> &str {
    text.trim_end_matches(GAPS).trim_start()
}

/// 末尾的一个后缀，交回它前面的名字。
fn suffix(text: &str) -> Option<(&str, Mark)> {
    // （2）
    for (open, close) in [('(', ')'), ('（', '）')] {
        let inside = text.strip_suffix(close);
        if let Some((before, digits)) = inside.and_then(|inside| inside.rsplit_once(open)) {
            let number = small(digits.trim())?;
            return Some((trim(before), Mark::Number(number)));
        }
    }
    // 第2稿、二稿、初稿。
    for unit in ["稿", "版"] {
        if let Some(before) = text.strip_suffix(unit) {
            if let Some(before) = before.strip_suffix('初') {
                return Some((trim(before), Mark::Number(1.0)));
            }
            let start = before
                .char_indices()
                .rev()
                .take_while(|(_, letter)| letter.is_ascii_digit() || CHINESE.contains(*letter))
                .last();
            let read = start.and_then(|(at, _)| Some((at, small(&before[at..])?)));
            if let Some((at, number)) = read {
                let before = &before[..at];
                let named = before.strip_suffix('第');
                // 「第」可以省，不过「2024版」「标准版」不是稿号。
                return Some((trim(named.unwrap_or(before)), Mark::Number(number)));
            }
        }
    }
    let digits = text
        .bytes()
        .rev()
        .take_while(|byte| byte.is_ascii_digit() || *byte == b'.')
        .count();
    let (head, digits) = text.split_at(text.len() - digits);
    let number = decimal(digits);
    let lower = head.to_ascii_lowercase();
    // v2、ver2、version 2、rev2。号和字母之间只许有空格。
    if let Some(number) = number {
        let word = lower.trim_end();
        for mark in ["version", "ver.", "ver", "rev", "v"] {
            if let Some(before) = word.strip_suffix(mark) {
                let before = &head[..before.len()];
                if stands_alone(before, mark) {
                    return Some((trim(before), Mark::Number(number)));
                }
            }
        }
    }
    let number = small(digits);
    if !digits.is_empty() && number.is_none() {
        return None;
    }
    let word = lower.trim_end_matches(GAPS);
    for mark in LAST {
        if let Some(before) = word.strip_suffix(mark) {
            let before = &head[..before.len()];
            if stands_alone(before, mark) {
                return Some((trim(before), Mark::Last(number)));
            }
        }
    }
    for mark in COPY {
        if let Some(before) = word.strip_suffix(mark) {
            let before = &head[..before.len()];
            if stands_alone(before, mark) {
                let mark = number.map_or(Mark::Copy, Mark::Number);
                return Some((trim(before), mark));
            }
        }
    }
    None
}

/// 英文的标记前面不能紧挨着字母，`TV2`、`semifinal` 不算；中文的随便接在哪里。
fn stands_alone(before: &str, mark: &str) -> bool {
    let joined = before.ends_with(|letter: char| letter.is_ascii_alphabetic());
    !(mark.is_ascii() && joined)
}

const CHINESE: &str = "一二三四五六七八九十";

/// 三位以内的整数，或二十以内的中文数字。
fn small(text: &str) -> Option<f64> {
    if text.is_empty() || text.chars().count() > 3 {
        return None;
    }
    if text.bytes().all(|byte| byte.is_ascii_digit()) {
        return text.parse().ok();
    }
    let digit = |letter: char| {
        let at = CHINESE.chars().position(|known| known == letter)?;
        Some(at as u32 + 1)
    };
    let letters = text.chars().collect::<Vec<_>>();
    let value = match letters[..] {
        [one] => digit(one)?,
        ['十', one] => 10 + digit(one).filter(|one| *one < 10)?,
        [tens, '十'] => digit(tens).filter(|tens| *tens < 10)? * 10,
        [tens, '十', one] => {
            digit(tens).filter(|tens| *tens < 10)? * 10 + digit(one).filter(|one| *one < 10)?
        }
        _ => return None,
    };
    Some(f64::from(value))
}

/// 版本号，可以带一位小数点。
fn decimal(text: &str) -> Option<f64> {
    let (whole, rest) = text.split_once('.').unwrap_or((text, "0"));
    let number = |part: &str| {
        (1..=3).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_digit())
    };
    (number(whole) && number(rest)).then(|| text.parse().ok())?
}

/// 一个文件夹里的各份设计，按小写的名字。
#[derive(Default)]
pub struct Folder(HashMap<String, Vec<Draft>>);

impl Folder {
    /// `stems` 是设计稿的文件名，不带扩展名。
    pub fn new<'a>(stems: impl IntoIterator<Item = &'a str>) -> Self {
        let mut all = Self::default();
        for draft in stems.into_iter().filter_map(parse) {
            let title = draft.title.to_lowercase();
            all.0.entry(title).or_default().push(draft);
        }
        all
    }

    /// 这个文件是哪份设计的第几稿。
    pub fn place(&self, stem: &str) -> Option<(String, f64)> {
        let Some(draft) = parse(stem) else {
            let title = trim(stem);
            let known = self.0.contains_key(&title.to_lowercase());
            return known.then(|| (title.to_string(), 1.0));
        };
        if !draft.last {
            return Some((draft.title, draft.number.unwrap_or(1.0)));
        }
        let siblings = self.0.get(&draft.title.to_lowercase());
        let siblings = siblings.map(Vec::as_slice).unwrap_or_default();
        let numbered = siblings.iter().filter(|other| !other.last);
        let largest = numbered
            .filter_map(|other| other.number)
            .fold(1.0, f64::max);
        // 几个终稿之间照自己写的号排，没写的在最前。
        let own = draft.number.unwrap_or(0.0);
        let mut before = siblings
            .iter()
            .filter(|other| other.last)
            .map(|other| other.number.unwrap_or(0.0))
            .filter(|number| *number < own)
            .collect::<Vec<_>>();
        before.sort_by(f64::total_cmp);
        before.dedup();
        Some((draft.title, largest.floor() + before.len() as f64 + 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(stem: &str) -> Option<(String, Option<f64>, bool)> {
        parse(stem).map(|draft| (draft.title, draft.number, draft.last))
    }

    #[test]
    fn suffixes_are_taken_off() {
        for (stem, title, number) in [
            ("海报 v2", "海报", 2.0),
            ("海报v2", "海报", 2.0),
            ("poster_v03", "poster", 3.0),
            ("poster-V1.2", "poster", 1.2),
            ("poster version 4", "poster", 4.0),
            ("海报第2稿", "海报", 2.0),
            ("海报 第十二稿", "海报", 12.0),
            ("海报二稿", "海报", 2.0),
            ("海报 初稿", "海报", 1.0),
            ("海报 (2)", "海报", 2.0),
            ("海报（3）", "海报", 3.0),
            ("海报 副本 2", "海报", 2.0),
            ("海报 副本", "海报", 2.0),
            ("海报 - 副本 (3)", "海报", 3.0),
            ("poster copy", "poster", 2.0),
            ("海报 v3 副本", "海报", 3.0),
        ] {
            let read = read(stem);
            assert_eq!(read, Some((title.into(), Some(number), false)), "{stem}");
        }
        for (stem, title, number) in [
            ("海报 终稿", "海报", None),
            ("poster-final", "poster", None),
            ("海报_最终版2", "海报", Some(2.0)),
            ("海报 v3 final", "海报", Some(3.0)),
        ] {
            assert_eq!(read(stem), Some((title.into(), number, true)), "{stem}");
        }
    }

    #[test]
    fn ordinary_names_are_left_alone() {
        for stem in [
            "海报",
            "v2",
            "终稿",
            "TV2",
            "semifinal",
            "海报2024版",
            "标准版",
            "photocopy",
            "图标 64",
            "会议 (2024)",
            "iPhone 15",
            "2023.10",
            "",
        ] {
            assert_eq!(read(stem), None, "{stem}");
        }
    }

    #[test]
    fn drafts_are_placed_beside_each_other() {
        let around = [
            "海报",
            "海报 v2",
            "海报 v5",
            "海报 终稿",
            "海报 终稿 v6",
            "单张",
        ];
        let folder = Folder::new(around);
        let place = |stem: &str| folder.place(stem);
        assert_eq!(place("海报"), Some(("海报".into(), 1.0)));
        assert_eq!(place("海报 v5"), Some(("海报".into(), 5.0)));
        assert_eq!(place("海报 终稿"), Some(("海报".into(), 6.0)));
        assert_eq!(place("单张"), None);
        assert_eq!(place("海报 终稿 v6"), Some(("海报".into(), 7.0)));
        assert_eq!(place("终局 final"), Some(("终局".into(), 2.0)));
    }
}
