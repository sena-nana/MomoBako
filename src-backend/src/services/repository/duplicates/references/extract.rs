//! 从文字里挑出写着的引用。只挑，不管指着的在不在：多挑出来的指不到任何文件，不碍事。

use serde_json::Value;

use super::ReferenceSyntax;

/// 比这长的不是路径（多半是内嵌的图）。
const LONGEST: usize = 2_048;

/// 写着的一个引用。
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(in super::super) enum Written {
    /// 网址的写法：有 `%20`，后面可能跟着 `?` 和 `#`。
    Url(String),
    /// 照文件名原样写的。
    File(String),
    /// 笔记里的 `[[…]]`。
    Note(String),
}

impl Written {
    /// 笔记里只写了名字、没说在哪个文件夹的。
    pub(in super::super) fn bare_note(&self) -> Option<&str> {
        match self {
            Self::Note(text) if !text.contains('/') => Some(text),
            _ => None,
        }
    }
}

/// 收着挑出来的，太长的、内嵌的、指着自己的不要，重复的只留一个。
#[derive(Default)]
struct Picked(Vec<Written>);

impl Picked {
    fn url(&mut self, text: &str) {
        let text = text.trim();
        let skipped = text.is_empty() || text.starts_with('#') || text.contains("://");
        if !skipped && text.len() <= LONGEST && !text.starts_with("data:") {
            self.0.push(Written::Url(text.to_string()));
        }
    }

    fn done(mut self) -> Vec<Written> {
        self.0.sort_unstable();
        self.0.dedup();
        self.0
    }
}

/// 网页：每个标签的每个属性，样式里的 `url(…)`，脚本里的字符串。哪个属性放的是网址不用认，不是的指不到文件。
pub(super) fn page(text: &str) -> Vec<Written> {
    let mut picked = Picked::default();
    tags(text, &mut picked);
    picked.done()
}

/// 样式表：`url(…)` 和 `@import "…"`。
pub(super) fn style(text: &str) -> Vec<Written> {
    let mut picked = Picked::default();
    styles(text, &mut picked);
    picked.done()
}

fn tags(text: &str, picked: &mut Picked) {
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        if let Some(comment) = rest.strip_prefix("!--") {
            rest = after(comment, "-->");
            continue;
        }
        let named = rest.trim_start_matches('/');
        let name: String = named
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect();
        if name.is_empty() {
            continue;
        }
        let closing = named.len() < rest.len();
        rest = attributes(&named[name.len()..], picked);
        if closing {
            continue;
        }
        let inside = |rest: &str, name: &str| {
            let end = find_ignoring_case(rest, &format!("</{name}"));
            end.unwrap_or(rest.len())
        };
        match name.to_ascii_lowercase().as_str() {
            "script" => {
                let end = inside(rest, "script");
                strings(&rest[..end], picked);
                rest = &rest[end..];
            }
            "style" => {
                let end = inside(rest, "style");
                styles(&rest[..end], picked);
                rest = &rest[end..];
            }
            _ => {}
        }
    }
}

/// 一个标签的属性，交回标签后面的。
fn attributes<'a>(text: &'a str, picked: &mut Picked) -> &'a str {
    let mut rest = text;
    loop {
        let Some(at) = rest.find(['=', '>', '"', '\'']) else {
            return "";
        };
        let (mark, next) = (rest.as_bytes()[at], &rest[at + 1..]);
        rest = match mark {
            b'>' => return next,
            b'=' => {
                let value = next.trim_start();
                match value.chars().next() {
                    Some(quote @ ('"' | '\'')) => {
                        let value = &value[1..];
                        let end = value.find(quote).unwrap_or(value.len());
                        attribute(&value[..end], picked);
                        value.get(end + 1..).unwrap_or_default()
                    }
                    _ => {
                        let end =
                            value.find(|letter: char| letter == '>' || letter.is_whitespace());
                        let end = end.unwrap_or(value.len());
                        attribute(&value[..end], picked);
                        &value[end..]
                    }
                }
            }
            quote => {
                let end = next.find(char::from(quote)).map(|end| end + 1);
                &next[end.unwrap_or(next.len())..]
            }
        };
    }
}

fn attribute(value: &str, picked: &mut Picked) {
    let value = entities(value);
    picked.url(&value);
    // srcset：几个地址隔着逗号，每个后面跟着多宽。
    if value.contains([',', ' ']) {
        for part in value.split(',') {
            picked.url(part.split_whitespace().next().unwrap_or_default());
        }
    }
    if value.contains("url(") {
        styles(&value, picked);
    }
}

fn styles(text: &str, picked: &mut Picked) {
    let plain = |text: &str| text.trim().trim_matches(['"', '\'']).replace('\\', "");
    let mut rest = text;
    while let Some(at) = find_ignoring_case(rest, "url(") {
        rest = &rest[at + 4..];
        let end = rest.find(')').unwrap_or(rest.len());
        picked.url(&plain(&rest[..end]));
        rest = &rest[end..];
    }
    rest = text;
    while let Some(at) = find_ignoring_case(rest, "@import") {
        rest = &rest[at + 7..];
        let end = rest.find([';', '\n']).unwrap_or(rest.len());
        strings(&rest[..end], picked);
        rest = &rest[end..];
    }
}

/// 引号里的都算，转义的引号不收尾；一行里没收尾的不算。
fn strings(text: &str, picked: &mut Picked) {
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let quote = bytes[at];
        at += 1;
        if !matches!(quote, b'"' | b'\'' | b'`') {
            continue;
        }
        let start = at;
        while at < bytes.len() && bytes[at] != quote && bytes[at] != b'\n' {
            at += if bytes[at] == b'\\' { 2 } else { 1 };
        }
        if bytes.get(at) == Some(&quote) {
            picked.url(text.get(start..at).unwrap_or_default());
            at += 1;
        }
    }
}

/// Markdown：`](…)`、`[名字]: …`、`[[…]]`，和夹在里面的网页标签。
pub(super) fn markdown(text: &str) -> Vec<Written> {
    let mut picked = Picked::default();
    tags(text, &mut picked);
    let mut rest = text;
    while let Some(at) = rest.find("](") {
        rest = &rest[at + 2..];
        let end = closing(rest);
        destination(&rest[..end], &mut picked);
    }
    for line in text.lines() {
        let line = line.trim_start().trim_start_matches(['>', ' ']);
        if let Some((_, target)) = line
            .strip_prefix('[')
            .and_then(|line| line.split_once("]:"))
        {
            destination(target, &mut picked);
        }
    }
    rest = text;
    while let Some(at) = rest.find("[[") {
        rest = &rest[at + 2..];
        let end = rest.find(['\n', ']']).unwrap_or(rest.len());
        let target = rest[..end].split(['|', '#']).next().unwrap_or_default();
        let target = target.trim();
        if !target.is_empty() && target.len() <= LONGEST {
            picked.0.push(Written::Note(target.to_string()));
        }
        rest = &rest[end..];
    }
    picked.done()
}

/// `](` 后面到配对的 `)`，里面的括号成对地跳过；一行里没有配对的到行尾。
fn closing(text: &str) -> usize {
    let mut depth = 0;
    let mut escaped = false;
    for (at, letter) in text.char_indices() {
        match letter {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '\n' => return at,
            '(' => depth += 1,
            ')' if depth == 0 => return at,
            ')' => depth -= 1,
            _ => {}
        }
    }
    text.len()
}

/// `路径 "标题"` 或 `<路径>`。没有尖括号又带空格的不合规矩，但常见，整段也算一个。
fn destination(text: &str, picked: &mut Picked) {
    let text = text.trim();
    let mut plain = String::with_capacity(text.len());
    let mut letters = text.chars().peekable();
    while let Some(letter) = letters.next() {
        let escapes = letter == '\\' && letters.peek().is_some_and(char::is_ascii_punctuation);
        plain.extend(if escapes {
            letters.next()
        } else {
            Some(letter)
        });
    }
    let text = entities(&plain);
    if let Some(inside) = text.strip_prefix('<') {
        picked.url(inside.split('>').next().unwrap_or_default());
        return;
    }
    picked.url(text.split_whitespace().next().unwrap_or_default());
    let titled = text.find(" \"").or_else(|| text.find(" '"));
    picked.url(&text[..titled.unwrap_or(text.len())]);
}

/// 插件说的写法。
pub(super) fn declared(text: &str, syntax: &ReferenceSyntax) -> Result<Vec<Written>, String> {
    match syntax {
        ReferenceSyntax::JsonPointers(pointers) => {
            let document: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
            let mut picked = Picked::default();
            for pointer in pointers {
                let steps: Vec<_> = pointer.split('/').skip(1).collect();
                values(&document, &steps, &mut |value| picked.url(value));
            }
            Ok(picked.done())
        }
        ReferenceSyntax::LineWords(words) => Ok(lines(text, words)),
    }
}

/// 顺着一条路径走到底，`*` 是每一个。
fn values(value: &Value, steps: &[&str], found: &mut impl FnMut(&str)) {
    let Some((step, rest)) = steps.split_first() else {
        if let Some(text) = value.as_str() {
            found(text);
        }
        return;
    };
    match (value, *step) {
        (Value::Array(items), "*") => {
            for item in items {
                values(item, rest, found);
            }
        }
        (Value::Object(fields), "*") => {
            for field in fields.values() {
                values(field, rest, found);
            }
        }
        _ => {
            let step = step.replace("~1", "/").replace("~0", "~");
            if let Some(next) =
                value.pointer(&format!("/{}", step.replace('~', "~0").replace('/', "~1")))
            {
                values(next, rest, found);
            }
        }
    }
}

/// 以这几个词开头的行，后面是文件名。行末的反斜杠表示下一行接着写。
///
/// 文件名里可以有空格，前面又可以有 `-s 1 1 1` 这样的选项，几个选项各带几个数归格式管：有选项时从每个词起到行尾都算一个，
/// 没有时整段算一个，每个词也各算一个（一行可以写几个文件）。
fn lines(text: &str, words: &[String]) -> Vec<Written> {
    let mut picked = Vec::new();
    let mut joined = String::new();
    for line in text.lines() {
        if let Some(start) = line.strip_suffix('\\') {
            joined.push_str(start);
            joined.push(' ');
            continue;
        }
        joined.push_str(line);
        let line = std::mem::take(&mut joined);
        let line = line.trim();
        let Some((word, rest)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        if !words.iter().any(|known| known.eq_ignore_ascii_case(word)) {
            continue;
        }
        let rest = rest.trim();
        let mut add = |text: &str| {
            let text = text.trim_matches('"');
            if !text.is_empty() && text.len() <= LONGEST {
                picked.push(Written::File(text.to_string()));
            }
        };
        if rest.len() > LONGEST {
            continue;
        }
        add(rest);
        let mut from = 0;
        for part in rest.split_whitespace() {
            let at = rest[from..].find(part).map_or(from, |at| at + from);
            from = at + part.len();
            match rest.starts_with('-') {
                true => add(&rest[at..]),
                false => add(part),
            }
        }
    }
    picked.sort_unstable();
    picked.dedup();
    picked
}

fn after<'a>(text: &'a str, mark: &str) -> &'a str {
    text.find(mark).map_or("", |at| &text[at + mark.len()..])
}

/// `mark` 是小写的 ASCII。
fn find_ignoring_case(text: &str, mark: &str) -> Option<usize> {
    let (text, mark) = (text.as_bytes(), mark.as_bytes());
    text.windows(mark.len())
        .position(|part| part.eq_ignore_ascii_case(mark))
}

/// 网页里的转义：`&amp;`、`&#23454;`、`&#x5b9e;`。
fn entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.bytes().take(12).position(|byte| byte == b';');
        let letter = end.and_then(|end| {
            let name = &rest[1..end];
            let code = |digits: &str, radix| {
                let code = u32::from_str_radix(digits, radix).ok()?;
                char::from_u32(code)
            };
            match name {
                "amp" => Some('&'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "nbsp" => Some('\u{a0}'),
                name => match name.strip_prefix(['#']) {
                    Some(hex) if hex.starts_with(['x', 'X']) => code(&hex[1..], 16),
                    Some(digits) => code(digits, 10),
                    None => None,
                },
            }
        });
        match letter.zip(end) {
            Some((letter, end)) => {
                out.push(letter);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}
