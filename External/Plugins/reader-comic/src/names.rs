//! 从文件名和上层文件夹名认作品、卷、话、作者和汉化组。
//!
//! 一段名字拆成方括号里的和外面的两部分。外面的从左往右找「第 3 卷」「Vol.03」「第 12 话」「c012」这样的编号，
//! 编号前面是作品名，话的编号后面是这一话的标题。方括号里像汉化组的归汉化组，开头剩下的那个是作者；外面什么都
//! 没有时（`[作品][作者][Vol.01]`），第一个是作品名，第二个是作者。文件名里没写作品名就往上层文件夹找，归类用的
//! 文件夹（「漫画」「下载」）跳过。

/// 一段名字里认出来的。
#[derive(Debug, Default, PartialEq)]
pub struct Name {
    pub title: String,
    pub author: Option<String>,
    pub group: Option<String>,
    pub volume: Option<f64>,
    pub chapter: Option<f64>,
    /// 这一话的标题；一本里有好几话或好几卷时是「第 9 话到第 16 话」。
    pub chapter_title: Option<String>,
    /// 写着卷或话的字样，不是光一个数字。
    pub marked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Unit {
    Volume,
    Chapter,
}

/// 一处编号，`end` 是它后面那个字的位置。
struct Mark {
    end: usize,
    unit: Unit,
    from: f64,
    to: Option<f64>,
}

/// 归类用的文件夹，名字不会是作品名。
const SHELVES: &[&str] = &[
    "漫画",
    "漫畫",
    "マンガ",
    "manga",
    "mangas",
    "comic",
    "comics",
    "同人",
    "同人志",
    "下载",
    "downloads",
    "download",
    "新建文件夹",
    "未分类",
    "已完结",
    "完结",
    "连载中",
    "连载",
    "单行本",
    "单话",
    "temp",
    "书",
    "books",
];
/// 汉化组和扫图组的名字里会有的词。
const GROUP_WORDS: &[&str] = &[
    "汉化", "漢化", "翻译", "翻譯", "翻訳", "字幕", "扫图", "掃圖", "嵌字", "组", "組", "scan",
    "translat",
];
/// 说的是版本、语言这类事的方括号。
const NOISE: &[&str] = &[
    "中文",
    "中国翻訳",
    "中國翻譯",
    "完结",
    "完結",
    "完",
    "连载",
    "连载中",
    "全彩",
    "彩色",
    "无修正",
    "無修正",
    "漫画",
    "漫畫",
    "manga",
    "comic",
    "digital",
    "raw",
    "kmoe",
    "mox",
    "dl版",
    "电子版",
    "電子版",
    "短篇",
    "单行本",
];

/// 读资源库里的一条路径。
pub fn parse(path: &str) -> Name {
    let mut parts = path.rsplit('/');
    let file = parts.next().unwrap_or_default();
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let folders = parts
        .filter(|folder| !SHELVES.contains(&folder.trim().to_lowercase().as_str()))
        .collect::<Vec<_>>();
    let mut name = segment(stem, !folders.is_empty());
    for folder in folders {
        let above = segment(folder, false);
        let same = name.title.is_empty()
            || above.title.is_empty()
            || above.title.to_lowercase() == name.title.to_lowercase();
        if !same {
            break;
        }
        name.marked |= above.marked;
        name.volume = name.volume.or(above.volume.filter(|_| above.marked));
        name.author = name.author.or(above.author);
        name.group = name.group.or(above.group);
        if name.title.is_empty() {
            name.title = above.title.clone();
        }
        if !above.title.is_empty() {
            break;
        }
    }
    name
}

/// 拆一段名字。`numbered` 时开头的「012 雨天」算话号，只有文件夹里能找到作品名时才这样认。
fn segment(text: &str, numbered: bool) -> Name {
    let chars = text.chars().map(half_width).collect::<Vec<_>>();
    let (outer, brackets) = split_brackets(&chars);
    let mut name = outside(&outer, numbered);
    let bare = name.title.is_empty();
    let mut unknown = Vec::new();
    for bracket in brackets {
        let lower = bracket.text.to_lowercase();
        if GROUP_WORDS.iter().any(|word| lower.contains(word)) {
            name.group.get_or_insert(bracket.text);
        } else if bracket.square && !is_noise(&lower) && (bracket.leading || bare) {
            unknown.push(bracket.text);
        }
    }
    let mut unknown = unknown.into_iter();
    if bare {
        name.title = unknown.next().unwrap_or_default();
    }
    name.author = unknown.next();
    name
}

struct Bracket {
    text: String,
    square: bool,
    /// 前面还没有别的字。
    leading: bool,
}

/// 把括号挑出来。里面写着编号的（`[Vol.01]`）当成外面的字。
fn split_brackets(chars: &[char]) -> (Vec<char>, Vec<Bracket>) {
    let (mut outer, mut brackets) = (Vec::new(), Vec::new());
    let mut at = 0;
    while at < chars.len() {
        let open = chars[at];
        let close = match open {
            '[' => ']',
            '【' => '】',
            '(' => ')',
            _ => {
                outer.push(open);
                at += 1;
                continue;
            }
        };
        let mut depth = 0;
        let end = (at..chars.len()).find(|index| {
            depth += i32::from(chars[*index] == open) - i32::from(chars[*index] == close);
            depth == 0
        });
        let Some(end) = end else {
            // 没有配对的括号，丢掉这一个字。
            at += 1;
            continue;
        };
        let inside = &chars[at + 1..end];
        at = end + 1;
        // 开头的「(C99)」是展会，不是第 99 话。
        let event = open == '('
            && matches!(inside, ['C' | 'c', digits @ ..] if (2..=3).contains(&digits.len())
                && digits.iter().all(char::is_ascii_digit));
        if event && outer.iter().all(|c| c.is_whitespace()) {
            continue;
        }
        if (0..inside.len()).any(|index| mark(inside, index).is_some()) {
            outer.push(' ');
            outer.extend(inside);
            outer.push(' ');
            continue;
        }
        let text = tidy(inside);
        if !text.is_empty() {
            brackets.push(Bracket {
                text,
                square: open != '(',
                leading: outer.iter().all(|c| c.is_whitespace()),
            });
        }
        outer.push(' ');
    }
    (outer, brackets)
}

/// 括号外面的字：作品名、编号、这一话的标题。
fn outside(chars: &[char], numbered: bool) -> Name {
    let mut name = Name::default();
    let mut spans = Vec::new();
    let (mut first, mut last, mut at) = (None, 0, 0);
    while at < chars.len() {
        let Some(found) = mark(chars, at) else {
            at += 1;
            continue;
        };
        first.get_or_insert(at);
        let slot = match found.unit {
            Unit::Volume => &mut name.volume,
            Unit::Chapter => &mut name.chapter,
        };
        match found.to {
            Some(to) => spans.push((found.unit, found.from, to)),
            None => *slot = slot.or(Some(found.from)),
        }
        at = found.end;
        last = at;
    }
    if let Some(first) = first {
        name.marked = true;
        name.title = tidy(&chars[..first]);
        let rest = tidy(&chars[last..]);
        // 一话的标题写在话号后面；只有卷号时后面多半是版本说明。
        name.chapter_title = (name.chapter.is_some() && !rest.is_empty()).then_some(rest);
        let widest = spans
            .iter()
            .find(|(unit, ..)| *unit == Unit::Chapter)
            .or(spans.first());
        if let Some((unit, from, to)) = widest {
            let word = match unit {
                Unit::Volume => "卷",
                Unit::Chapter => "话",
            };
            name.chapter_title = Some(format!("第 {from} {word}到第 {to} {word}"));
            if *unit == Unit::Chapter {
                name.chapter = None;
            }
        }
        return name;
    }
    bare_number(chars, numbered, &mut name);
    name
}

/// 没有「卷」「话」字样时看光写的数字：末尾的「作品 03」是卷，三位数「作品 012」是话。
fn bare_number(chars: &[char], numbered: bool, name: &mut Name) {
    let text = tidy(chars);
    let chars = text.chars().collect::<Vec<_>>();
    if numbered && chars.first() == Some(&'0') {
        if let Some((length, value)) = number(&chars) {
            let rest = &chars[length..];
            if rest.first().is_some_and(|c| " -_.".contains(*c)) {
                name.chapter = Some(value);
                let rest = tidy(rest);
                name.chapter_title = (!rest.is_empty()).then_some(rest);
                return;
            }
        }
    }
    let digits = chars
        .iter()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .count();
    let start = chars.len() - digits;
    let apart = start == 0 || " -_".contains(chars[start - 1]);
    let value = chars[start..].iter().collect::<String>().parse::<f64>();
    let year = digits == 4 && matches!(chars[start], '1' | '2');
    match value {
        Ok(value) if apart && digits <= 4 && !year && (start > 0 || numbered) => {
            if digits >= 3 {
                name.chapter = Some(value);
            } else {
                name.volume = Some(value);
            }
            name.title = tidy(&chars[..start]);
        }
        _ => name.title = text,
    }
}

/// `at` 处是不是一个编号的开头。
fn mark(chars: &[char], at: usize) -> Option<Mark> {
    let here = &chars[at..];
    let before = at.checked_sub(1).map(|before| chars[before]);
    match here.first()? {
        '第' => {
            let from = 1 + spaces(&here[1..]);
            let (length, value) =
                number(&here[from..]).or_else(|| chinese_number(&here[from..]))?;
            with_unit(here, from + length, value, true).map(|mark| shifted(mark, at))
        }
        first @ ('卷' | '巻' | '话' | '話') => {
            let from = 1 + spaces(&here[1..]);
            let (length, value) = number(&here[from..])?;
            let unit = unit_of(*first)?;
            let (end, to) = range(here, from + length, None);
            broken(here, end).then_some(Mark {
                end: at + end,
                unit,
                from: value,
                to,
            })
        }
        digit if digit.is_ascii_digit() => {
            if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '.') {
                return None;
            }
            let (length, value) = number(here)?;
            with_unit(here, length, value, false).map(|mark| shifted(mark, at))
        }
        _ => {
            if before.is_some_and(|c| c.is_ascii_alphanumeric()) {
                return None;
            }
            latin(here).map(|mark| shifted(mark, at))
        }
    }
}

fn shifted(mut mark: Mark, at: usize) -> Mark {
    mark.end += at;
    mark
}

/// 数字后面的「卷」「话」，和「第 9-16 话」「第 9 话-第 16 话」这样的范围。
fn with_unit(here: &[char], after: usize, from: f64, ordinal: bool) -> Option<Mark> {
    let (end, to) = range(here, after, None);
    let end = end + spaces(&here[end..]);
    let word = *here.get(end)?;
    let unit = unit_of(word)
        .or_else(|| (ordinal && matches!(word, '回' | '章' | '集')).then_some(Unit::Chapter))?;
    let end = end + 1;
    if to.is_some() {
        return Some(Mark {
            end,
            unit,
            from,
            to,
        });
    }
    let (end, to) = range(here, end, Some(word));
    Some(Mark {
        end,
        unit,
        from,
        to,
    })
}

fn unit_of(word: char) -> Option<Unit> {
    match word {
        '卷' | '巻' | '册' | '冊' => Some(Unit::Volume),
        '话' | '話' => Some(Unit::Chapter),
        _ => None,
    }
}

/// `Vol.03`、`v03`、`Chapter 12`、`c012`、`#12`。单个字母后面要紧跟数字。
fn latin(here: &[char]) -> Option<Mark> {
    const WORDS: &[(&str, Unit, bool)] = &[
        ("volume", Unit::Volume, true),
        ("vol", Unit::Volume, true),
        ("chapter", Unit::Chapter, true),
        ("chap", Unit::Chapter, true),
        ("ch", Unit::Chapter, true),
        ("v", Unit::Volume, false),
        ("c", Unit::Chapter, false),
        ("#", Unit::Chapter, false),
    ];
    WORDS.iter().find_map(|(word, unit, loose)| {
        let length = word.len();
        let same = here.len() > length
            && here
                .iter()
                .zip(word.chars())
                .all(|(c, w)| c.eq_ignore_ascii_case(&w));
        if !same {
            return None;
        }
        let mut from = length;
        if *loose {
            from += usize::from(here[from] == '.');
            from += spaces(&here[from..]);
        }
        let (digits, value) = number(&here[from..])?;
        let (end, to) = range(here, from + digits, None);
        broken(here, end).then_some(Mark {
            end,
            unit: *unit,
            from: value,
            to,
        })
    })
}

/// 编号后面要断开，`c012a`、`v2ray` 不算。
fn broken(here: &[char], end: usize) -> bool {
    !here.get(end).is_some_and(|c| c.is_ascii_alphanumeric())
}

/// `end` 处接着的「-16」。`word` 是前一个数后面写过的量词，这时后一个数也要带着它。
fn range(here: &[char], end: usize, word: Option<char>) -> (usize, Option<f64>) {
    let found = || {
        let mut at = end + spaces(&here[end..]);
        if !here.get(at).is_some_and(|c| "-~–—至到".contains(*c)) {
            return None;
        }
        at += 1;
        at += spaces(&here[at..]);
        at += usize::from(here.get(at) == Some(&'第'));
        let (length, value) = number(&here[at..])?;
        at += length;
        if let Some(word) = word {
            at += spaces(&here[at..]);
            if here.get(at) != Some(&word) {
                return None;
            }
            at += 1;
        }
        Some((at, value))
    };
    match found() {
        Some((end, to)) => (end, Some(to)),
        None => (end, None),
    }
}

fn spaces(chars: &[char]) -> usize {
    chars.iter().take_while(|c| **c == ' ').count()
}

/// 开头的「12」「12.5」。
fn number(chars: &[char]) -> Option<(usize, f64)> {
    let whole = chars.iter().take_while(|c| c.is_ascii_digit()).count();
    if !(1..=4).contains(&whole) {
        return None;
    }
    let part = chars.get(whole) == Some(&'.')
        && chars.get(whole + 1).is_some_and(char::is_ascii_digit)
        && !chars.get(whole + 2).is_some_and(char::is_ascii_digit);
    let length = whole + usize::from(part) * 2;
    let text = chars[..length].iter().collect::<String>();
    Some((length, text.parse().ok()?))
}

/// 「一」到「九十九」。
fn chinese_number(chars: &[char]) -> Option<(usize, f64)> {
    let digit = |c: char| {
        "一二三四五六七八九"
            .chars()
            .position(|d| d == c)
            .map(|at| at + 1)
    };
    let mut at = 0;
    let first = chars.first().copied().and_then(digit);
    at += usize::from(first.is_some());
    let value = if chars.get(at) == Some(&'十') {
        at += 1;
        let last = chars.get(at).copied().and_then(digit);
        at += usize::from(last.is_some());
        first.unwrap_or(1) * 10 + last.unwrap_or(0)
    } else {
        first?
    };
    Some((at, value as f64))
}

fn is_noise(lower: &str) -> bool {
    NOISE.contains(&lower)
        || (lower.ends_with('版') && lower.chars().count() <= 6)
        || lower
            .chars()
            .all(|c| c.is_ascii_digit() || " -.x".contains(c))
}

/// 全角的数字、字母和括号按半角认。
fn half_width(c: char) -> char {
    match c {
        '０'..='９'
        | 'ａ'..='ｚ'
        | 'Ａ'..='Ｚ'
        | '（'
        | '）'
        | '［'
        | '］'
        | '－'
        | '～'
        | '＃' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
        '　' | '_' => ' ',
        _ => c,
    }
}

/// 去掉首尾的分隔符，中间连着的空格并成一个。
fn tidy(chars: &[char]) -> String {
    let text = chars.iter().collect::<String>();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    text.trim_matches(|c: char| " -–—·.~:：".contains(c))
        .to_string()
}
