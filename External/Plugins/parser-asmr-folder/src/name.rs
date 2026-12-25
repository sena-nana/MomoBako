//! 作品文件夹的名字怎么拆：`[社团] 标题 (CV.甲、乙) [RJ01234567]` 这类写法，次序不限。

/// 方括号里写这些的不是社团。
const NOT_CIRCLES: &[&str] = &[
    "asmr",
    "mp3",
    "wav",
    "flac",
    "ogg",
    "m4a",
    "mp4",
    "hi-res",
    "hires",
    "dlsite",
    "同人音声",
    "音声",
    "汉化",
    "漢化",
    "中文",
    "中文字幕",
    "中文音声",
    "简体中文",
    "繁体中文",
    "繁體中文",
    "日文",
    "日语",
    "日語",
    "中字",
    "字幕",
    "全年龄",
    "全年齢",
    "r18",
    "r-18",
];
const PAIRS: &[(char, char)] = &[
    ('[', ']'),
    ('［', '］'),
    ('【', '】'),
    ('(', ')'),
    ('（', '）'),
];

/// 名字里读出来的。
#[derive(Debug, Default, PartialEq)]
pub struct Work {
    pub title: String,
    pub circle: Option<String>,
    pub voices: Vec<String>,
}

/// 名字里的 RJ 号，统一写成大写。`RJ` 后面正好六到八位数字才算。
pub fn work_code(name: &str) -> Option<String> {
    code_span(name).map(|(start, end)| name[start..end].to_ascii_uppercase())
}

fn code_span(name: &str) -> Option<(usize, usize)> {
    let bytes = name.as_bytes();
    (0..bytes.len().saturating_sub(1)).find_map(|at| {
        let word = at > 0 && bytes[at - 1].is_ascii_alphanumeric();
        if word || !bytes[at..at + 2].eq_ignore_ascii_case(b"rj") {
            return None;
        }
        let digits = bytes[at + 2..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        (6..=8).contains(&digits).then_some((at, at + 2 + digits))
    })
}

/// 拆一个文件夹名。拆完什么都不剩时用作品编号当标题。
///
/// 先去掉编号，再取走写着 CV 的括号，最后看开头的方括号：日期和格式丢掉，第一个别的是社团。
/// `【】` 是标题常用的装饰，留在标题里。
pub fn read(name: &str, code: &str) -> Work {
    let mut work = Work::default();
    let mut left = without_code(name);
    while let Some((start, end, inside)) = bracket_with(&left, |inside| voices(inside).is_some()) {
        work.voices.extend(voices(&inside).unwrap_or_default());
        left.replace_range(start..end, " ");
    }
    while let Some((inside, rest)) = leading_square(&left) {
        let plain = inside.trim();
        let noise = plain.is_empty()
            || plain
                .chars()
                .all(|c| c.is_ascii_digit() || "-./".contains(c))
            || NOT_CIRCLES.contains(&plain.to_lowercase().as_str());
        if !noise {
            // 后面没有别的字：括起来的就是标题。
            if tidy(rest).is_empty() || work.circle.is_some() {
                if tidy(rest).is_empty() {
                    left = plain.to_string();
                }
                break;
            }
            work.circle = Some(plain.to_string());
        }
        left = rest.to_string();
    }
    let title = tidy(&left);
    work.title = if title.is_empty() {
        code.to_string()
    } else {
        title
    };
    work
}

/// 去掉编号；编号独占一对括号时连括号一起。
fn without_code(name: &str) -> String {
    let Some((mut start, mut end)) = code_span(name) else {
        return name.to_string();
    };
    let (before, after) = (name[..start].trim_end(), name[end..].trim_start());
    let pair = before.chars().next_back().zip(after.chars().next());
    if let Some((open, close)) = pair.filter(|pair| PAIRS.contains(pair)) {
        start = before.len() - open.len_utf8();
        end = name.len() - after.len() + close.len_utf8();
    }
    format!("{} {}", &name[..start], &name[end..])
}

/// 第一对里面合条件的括号：起止位置和里面的字。
fn bracket_with(text: &str, wanted: impl Fn(&str) -> bool) -> Option<(usize, usize, String)> {
    text.char_indices().find_map(|(start, open)| {
        let (_, close) = PAIRS.iter().find(|(left, _)| *left == open)?;
        let from = start + open.len_utf8();
        let to = from + text[from..].find(*close)?;
        let inside = &text[from..to];
        wanted(inside).then(|| (start, to + close.len_utf8(), inside.to_string()))
    })
}

/// `CV.甲、乙`、`CV：甲/乙`。没有写 CV，或者 CV 后面没有名字的为空。
fn voices(text: &str) -> Option<Vec<String>> {
    let text = text.trim();
    let rest = text
        .get(..2)
        .filter(|head| head.eq_ignore_ascii_case("cv"))
        .map(|_| &text[2..])?;
    let names = rest.strip_prefix(['.', ':', '：', '．', ' ', '/', '-'])?;
    let names: Vec<String> = names
        .split(['、', ',', '，', '/', '／', '&', '＆', '×'])
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect();
    (!names.is_empty()).then_some(names)
}

/// 开头的方括号里写了什么，和后面剩下的。
fn leading_square(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start();
    let (open, close) = PAIRS[..2]
        .iter()
        .find(|(open, _)| text.starts_with(*open))?;
    text[open.len_utf8()..].split_once(*close)
}

/// 去掉两头的空白和连接符，中间连着的空白合成一个。
fn tidy(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let joined = words.join(" ");
    joined
        .trim_matches(|c: char| c.is_whitespace() || "_-－—".contains(c))
        .to_string()
}
