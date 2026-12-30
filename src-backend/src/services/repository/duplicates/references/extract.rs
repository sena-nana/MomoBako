//! 从文字里挑出写着的引用。只挑，不管指着的在不在：多挑出来的对不上任何文件的名字，不碍事。
//! 只是一定不是文件的（`class`、`id`，没有扩展名的词）不要，不然每个网页都有几千个。笔记之间互相指着时不写扩展名，照收。
//!
//! 每种写法都只从头到尾走一遍；一条引用最长 [`LONGEST`]，没配对的记号堆在一起也不会越读越慢。

use serde_json::Value;

use super::{last, path_key, ReferenceSyntax};
use crate::services::repository::gather;

/// 比这长的不是路径（多半是内嵌的图）。
const LONGEST: usize = 2_048;
/// 一行里最多看这么多个词。
const MOST_WORDS: usize = 32;
/// 指着外面、或者自己带着内容的，不是资源库里的文件。
const OUTSIDE: [&str; 6] = ["data:", "mailto:", "tel:", "blob:", "about:", "#"];

/// 写着的一个引用。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in super::super) enum Written {
    /// 网址的写法：有 `%20`，后面可能跟着 `?` 和 `#`。
    Url(String),
    /// 照文件名原样写的。
    File(String),
    /// 笔记里的 `[[…]]`。
    Note(String),
}

impl Written {
    /// 照原样写着的。
    pub(super) fn text(&self) -> &str {
        match self {
            Self::Url(text) | Self::File(text) | Self::Note(text) => text,
        }
    }

    /// 可能是哪几种写法。网址先解开；有的工具照原样写，文件名里本来就有这些字。笔记之间互相指着时不写 `.md`。
    pub(in super::super) fn spellings(&self) -> Vec<String> {
        let mut found = match self {
            Self::Url(text) => {
                let path = text.split(['#', '?']).next().unwrap_or_default();
                vec![gather::percent_decode(path), text.clone()]
            }
            Self::File(text) => vec![text.clone()],
            Self::Note(text) => vec![text.clone(), format!("{text}.md")],
        };
        found.dedup();
        found
    }
}

/// 一条引用的一种读法。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in super::super) struct Alternative {
    pub(in super::super) written: Written,
    /// 指着的文件叫什么，[`path_key`] 的写法。
    pub(in super::super) names: Vec<String>,
}

/// 一条引用。读法说不准时有几种，有一种对得上就算找到了。
pub(in super::super) type Reference = Vec<Alternative>;

/// 收挑出来的，来一条交一条，一个大文件里的几百万条不用攒着。
pub(super) type Found<'a> = dyn FnMut(Reference) + 'a;

/// 太长的、指着外面的不要，剩下的交出去。
struct Picked<'a>(&'a mut Found<'a>);

impl Picked<'_> {
    fn add(&mut self, readings: impl IntoIterator<Item = Written>) {
        let reference: Reference = readings
            .into_iter()
            .map(|written| {
                let names = written.spellings();
                let mut names: Vec<_> = names.iter().map(|text| path_key(last(text))).collect();
                names.dedup();
                let bare = matches!(written, Written::Url(_));
                names.retain(|name| !name.is_empty() && !(bare && !has_extension(name)));
                Alternative { written, names }
            })
            .filter(|alternative| !alternative.names.is_empty())
            .collect();
        if !reference.is_empty() {
            (self.0)(reference);
        }
    }

    fn url(&mut self, text: &str) {
        self.urls(&[text]);
    }

    /// 同一处写着的几种读法。
    fn urls(&mut self, texts: &[&str]) {
        let texts = texts.iter().map(|text| text.trim());
        let local = |text: &&str| {
            let far = text.contains("://") && !starts_with(text, "file:");
            !text.is_empty() && !far && !is_outside(text) && text.len() <= LONGEST
        };
        self.add(
            texts
                .filter(local)
                .map(|text| Written::Url(text.to_string())),
        );
    }
}

/// 点后面还有字。
fn has_extension(name: &str) -> bool {
    let extension = name.rsplit_once('.');
    extension.is_some_and(|(_, extension)| !extension.trim().is_empty())
}

fn is_outside(text: &str) -> bool {
    OUTSIDE.iter().any(|start| starts_with(text, start))
}

fn starts_with(text: &str, start: &str) -> bool {
    let front = text.as_bytes().get(..start.len());
    front.is_some_and(|front| front.eq_ignore_ascii_case(start.as_bytes()))
}

/// 前面最多这么长的一段。
fn clipped(text: &str) -> &str {
    &text[..text.floor_char_boundary(LONGEST)]
}

/// 网页：每个标签的每个属性，样式里的 `url(…)`，脚本里的字符串。哪个属性放的是网址不用认，不是的指不到文件。
pub(super) fn page<'a>(text: &str, found: &'a mut Found<'a>) {
    tags(text, true, &mut Picked(found));
}

/// 样式表：`url(…)`、`@import "…"` 和 `image-set("…" 1x)`。
pub(super) fn style<'a>(text: &str, found: &'a mut Found<'a>) {
    sheet(text, &mut Picked(found));
}

/// 不知道从哪里断开的一段、写坏了的文件：自己在标签、样式、脚本还是注释里都不知道，凡是可能写着路径的地方都看。
pub(super) fn loose<'a>(text: &str, found: &'a mut Found<'a>) {
    anywhere(text, &mut Picked(found));
}

/// 两个引号之间的（分不清哪个是开头，三种引号各切一遍）、`url(…)`、等号后面没有引号的。
/// 脚本也这样看：字符串里可以是一段网页，里面又有引号。
fn anywhere(text: &str, picked: &mut Picked<'_>) {
    styles(text, picked);
    for quote in ['"', '\'', '`'] {
        text.split(quote).for_each(|part| value(part, picked));
        // 名字里有转义的引号，不能在那里切开。
        if text.contains(&format!("\\{quote}")) {
            let mut rest = text;
            while let Some(end) = unescaped(rest, quote) {
                value(&rest[..end], picked);
                rest = &rest[end + 1..];
            }
            value(rest, picked);
        }
    }
    let mut rest = text;
    while let Some(at) = rest.find('=') {
        rest = rest[at + 1..].trim_start();
        let bare = clipped(rest);
        let end = bare.find(|letter: char| {
            matches!(letter, '>' | '"' | '\'' | '`') || letter.is_whitespace()
        });
        let end = end.unwrap_or(bare.len());
        value(&bare[..end], picked);
        // 值里面的等号是网址的一部分，不再从那里看一遍。
        rest = &rest[end..];
    }
}

/// 不知道写在哪里的一个值：当成属性看，脚本和 JSON 里的转义解开了再看一遍。
fn value(text: &str, picked: &mut Picked<'_>) {
    if !text.contains('.') && !text.contains('\\') {
        return;
    }
    attribute("", text, picked);
    if text.contains('\\') {
        attribute("", &unescape(text), picked);
    }
}

/// `raw` 是照网页的规矩：注释跳过，样式和脚本里面的不是标签。
fn tags(text: &str, raw: bool, picked: &mut Picked<'_>) {
    let mut rest = text;
    // 有一个注释没收尾，后面的也不会有。
    let mut unclosed = false;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        if let Some(comment) = rest.strip_prefix("!--").filter(|_| raw && !unclosed) {
            let empty = ["->", ">"].iter().find_map(|end| comment.strip_prefix(end));
            let closed = || comment.split_once("-->").map(|(_, after)| after);
            let after = empty.or_else(closed);
            unclosed = after.is_none();
            // 没收尾的多半不是真的注释，后面的照看。
            rest = after.unwrap_or(comment);
            continue;
        }
        let named = rest.trim_start_matches(['/', '?']);
        let name: String = named
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect();
        if name.is_empty() {
            continue;
        }
        let closing = named.len() < rest.len();
        rest = attributes(&named[name.len()..], picked);
        if closing || !raw {
            continue;
        }
        let inside = |rest: &str, name: &str| {
            let end = find_ignoring_case(rest, &format!("</{name}"));
            end.unwrap_or(rest.len())
        };
        match name.to_ascii_lowercase().as_str() {
            "script" => {
                let end = inside(rest, "script");
                anywhere(&rest[..end], picked);
                rest = &rest[end..];
            }
            "style" => {
                let end = inside(rest, "style");
                sheet(&rest[..end], picked);
                rest = &rest[end..];
            }
            _ => {}
        }
    }
}

/// 一个标签的属性，交回标签后面的。
fn attributes<'a>(text: &'a str, picked: &mut Picked<'_>) -> &'a str {
    let mut rest = text;
    loop {
        let Some(at) = rest.find(['=', '>']) else {
            return "";
        };
        let (mark, next) = (rest.as_bytes()[at], &rest[at + 1..]);
        let name = rest[..at].trim_end();
        let name = name.rsplit([' ', '\t', '\r', '\n', '"', '\'']).next();
        let name = name.unwrap_or_default();
        if mark == b'>' {
            return next;
        }
        let value = next.trim_start();
        let quote = value.chars().next();
        let quote = quote.filter(|letter| matches!(letter, '"' | '\''));
        let quoted = quote.and_then(|quote| value[1..].split_once(quote));
        rest = match quoted {
            Some((value, after)) => {
                attribute(name, value, picked);
                after
            }
            None => {
                // 没有收尾的引号，照没有引号的读。
                let value = value.strip_prefix(['"', '\'']).unwrap_or(value);
                let end = value.find(|letter: char| letter == '>' || letter.is_whitespace());
                let end = end.unwrap_or(value.len());
                // `<img src=a.png/>` 的斜杠是收尾的。
                attribute(name, value[..end].trim_end_matches('/'), picked);
                &value[end..]
            }
        };
    }
}

fn attribute(name: &str, value: &str, picked: &mut Picked<'_>) {
    let value = entities(value);
    // 给页面自己用的，和画图软件记着的「自己叫什么」「导出到哪」，都不是用着别的文件。
    const OWN: [&str; 4] = [
        "class",
        "id",
        "sodipodi:docname",
        "inkscape:export-filename",
    ];
    let own = OWN.iter().any(|own| name.eq_ignore_ascii_case(own));
    if own && name.contains(':') {
        return;
    }
    // 样式和脚本写在属性里的（`style=`、`onclick=`、一段 JSON）。
    if value.contains('(') {
        styles(&value, picked);
    }
    if own {
        return;
    }
    if value.contains(['"', '\'', '`']) {
        strings(&value, picked);
    }
    if is_outside(&value) {
        return;
    }
    // `<meta http-equiv=refresh content="0; url=…">`。
    let refresh = find_ignoring_case(clipped(&value), "url=");
    if let Some(at) = refresh {
        picked.url(value[at + 4..].trim_matches([' ', '"', '\'']));
    }
    // srcset：几个地址隔着逗号，每个后面跟着多宽。文件名里也可以有逗号和空格，整段也算一种读法。
    for part in value.split(',').filter(|_| value.contains([',', ' '])) {
        let first = part.split_whitespace().next();
        picked.url(first.unwrap_or_default());
    }
    picked.url(&value);
}

/// 整张样式表：`image-set` 里可以只写引号。
fn sheet(text: &str, picked: &mut Picked<'_>) {
    styles(text, picked);
    strings(text, picked);
}

fn styles(text: &str, picked: &mut Picked<'_>) {
    let mut rest = text;
    while let Some(at) = find_ignoring_case(rest, "url(") {
        rest = rest[at + 4..].trim_start();
        let quote = rest.chars().next();
        let quote = quote.filter(|letter| matches!(letter, '"' | '\''));
        let inside = &rest[quote.map_or(0, char::len_utf8)..];
        // 有引号时到引号为止，里面的括号是名字的一部分；没有时到配对的括号，里面不会再有一个 `url(`。
        let bare = || {
            let inside = clipped(inside);
            let inside = &inside[..find_ignoring_case(inside, "url(").unwrap_or(inside.len())];
            let paired = Some(closing(inside)).filter(|end| *end < inside.len());
            paired.or_else(|| unescaped(inside, ')'))
        };
        let end = quote.and_then(|quote| unescaped(clipped(inside), quote));
        let end = end.or_else(bare);
        let Some(end) = end else {
            continue;
        };
        picked.url(&plain_style(&inside[..end]));
        rest = &inside[end..];
    }
    rest = text;
    while let Some(at) = find_ignoring_case(rest, "@import") {
        rest = &rest[at + 7..];
        let end = rest.find([';', '\n']).unwrap_or(rest.len());
        strings(&rest[..end], picked);
        rest = &rest[end..];
    }
}

/// 前面没有反斜杠的那个记号在哪。
fn unescaped(text: &str, mark: char) -> Option<usize> {
    let mut escaped = false;
    text.char_indices().find_map(|(at, letter)| {
        let hit = letter == mark && !escaped;
        escaped = letter == '\\' && !escaped;
        hit.then_some(at)
    })
}

/// 样式里的转义：`\(` 是括号，`\6d77 ` 是一个字的编号，后面的空格一起算。
fn plain_style(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let digits = rest
            .bytes()
            .take(6)
            .take_while(u8::is_ascii_hexdigit)
            .count();
        let code = u32::from_str_radix(&rest[..digits], 16).ok();
        if let Some(letter) = code.and_then(char::from_u32) {
            out.push(letter);
            rest = &rest[digits..];
            rest = rest.strip_prefix(' ').unwrap_or(rest);
        } else if let Some(letter) = rest.chars().next() {
            out.push(letter);
            rest = &rest[letter.len_utf8()..];
        }
    }
    out.push_str(rest);
    out
}

/// 引号里的都算，转义的引号不收尾；一行里没收尾的不算。
fn strings(text: &str, picked: &mut Picked<'_>) {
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
            let text = text.get(start..at).unwrap_or_default();
            let plain = text.contains('\\') && text.len() <= LONGEST;
            let plain = plain.then(|| unescape(text)).unwrap_or_default();
            picked.urls(&[text, &plain]);
            at += 1;
        }
    }
}

/// 脚本和 JSON 里的转义：`\/`、`\u6728`、`\u{6728}`、`\x2e`。认不出的去掉反斜杠。
fn unescape(text: &str) -> String {
    let mut units: Vec<u16> = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        units.extend(rest[..at].encode_utf16());
        rest = &rest[at + 1..];
        let code = |from: usize, length: usize| {
            let digits = rest.get(from..from + length)?;
            let hex = digits.bytes().all(|digit| digit.is_ascii_hexdigit());
            let code = u32::from_str_radix(digits, 16).ok().filter(|_| hex)?;
            Some((code, from + length))
        };
        let (code, length) = match rest.as_bytes().first() {
            Some(b'u') if rest[1..].starts_with('{') => {
                let end = rest.bytes().take(9).position(|byte| byte == b'}');
                let code = end.and_then(|end| code(2, end - 2));
                (code.map(|(code, end)| (code, end + 1))).unzip()
            }
            Some(b'u') => code(1, 4).unzip(),
            Some(b'x') => code(1, 2).unzip(),
            _ => (None, None),
        };
        match code {
            // 一个字拆成两个编号的，拼起来再解。
            Some(code) if code <= 0xFFFF => units.push(code as u16),
            Some(code) => {
                let letter = char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER);
                units.extend(letter.encode_utf16(&mut [0; 2]).iter());
            }
            None => {
                let letter = rest.chars().next();
                units.extend(
                    letter
                        .iter()
                        .flat_map(|one| one.encode_utf16(&mut [0; 2]).to_vec()),
                );
            }
        }
        let first = rest.chars().next().map_or(0, char::len_utf8);
        rest = &rest[length.unwrap_or(first)..];
    }
    units.extend(rest.encode_utf16());
    String::from_utf16_lossy(&units)
}

/// Markdown：`](…)`、`[名字]: …`、`[[…]]`，和夹在里面的网页标签。
///
/// 代码里提到的 `<!--`、`<style>` 不是真的开头，网页标签不照注释、样式、脚本的规矩跳着看。
pub(super) fn markdown<'a>(text: &str, found: &'a mut Found<'a>) {
    let picked = &mut Picked(found);
    tags(text, false, picked);
    styles(text, picked);
    if find_ignoring_case(text, "<script").is_some() {
        anywhere(text, picked);
    }
    let mut rest = text;
    while let Some(at) = rest.find("](") {
        rest = &rest[at + 2..];
        // 一个地址里不会再有一个 `](`，没配对的到那里为止。
        let line = clipped(rest).split('\n').next().unwrap_or_default();
        let line = line.split("](").next().unwrap_or_default();
        destination(&line[..closing(line)], picked);
    }
    for line in text.lines() {
        let line = line.trim_start().trim_start_matches(['>', ' ']);
        if let Some((_, target)) = line
            .strip_prefix('[')
            .and_then(|line| line.split_once("]:"))
        {
            destination(target, picked);
        }
    }
    rest = text;
    while let Some(at) = rest.find("[[") {
        rest = &rest[at + 2..];
        let end = rest.find(['\n', ']']).unwrap_or(rest.len());
        let target = rest[..end].split(['|', '#']).next().unwrap_or_default();
        // 表格里的竖线前面要写一个反斜杠。
        let target = target.trim().trim_end_matches('\\');
        if !target.is_empty() && target.len() <= LONGEST {
            picked.add([Written::Note(target.to_string())]);
        }
        rest = &rest[end..];
    }
}

/// 从 `(` 后面到配对的 `)`，里面的括号成对地跳过；没有配对的到最后。
fn closing(text: &str) -> usize {
    let mut depth = 0;
    let mut escaped = false;
    for (at, letter) in text.char_indices() {
        match letter {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '(' => depth += 1,
            ')' if depth == 0 => return at,
            ')' => depth -= 1,
            _ => {}
        }
    }
    text.len()
}

/// `路径 "标题"` 或 `<路径>`。没有尖括号又带空格的不合规矩，但常见，整段也算一种读法。
fn destination(text: &str, picked: &mut Picked<'_>) {
    if text.len() > LONGEST {
        return;
    }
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
    let first = text.split_whitespace().next().unwrap_or_default();
    let titled = text.find(" \"").or_else(|| text.find(" '"));
    let whole = &text[..titled.unwrap_or(text.len())];
    // 第一段就指着外面的，后面的不是路径。
    if whole.trim() == first || first.contains("://") {
        picked.url(first);
    } else {
        picked.urls(&[whole, first]);
    }
}

/// 插件说的写法。
pub(super) fn declared<'a>(
    text: &str,
    syntax: &ReferenceSyntax,
    found: &'a mut Found<'a>,
) -> Result<(), String> {
    let picked = &mut Picked(found);
    match syntax {
        ReferenceSyntax::JsonPointers(pointers) => {
            let document: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
            for pointer in pointers {
                let steps: Vec<_> = pointer.split('/').skip(1).collect();
                values(&document, &steps, &mut |value| picked.url(value));
            }
        }
        ReferenceSyntax::LineWords(words) => lines(text, words, picked),
    }
    Ok(())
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
/// 文件名里可以有空格，前面又可以有 `-s 1 1 1` 这样的选项，几个选项各带几个数归格式管：有选项时从每个词起到行尾都算一种读法，
/// 没有时整段算一种，每个词也各算一种（一行可以写几个文件）。
fn lines(text: &str, words: &[String], picked: &mut Picked<'_>) {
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
        let rest = rest.trim();
        if rest.len() > LONGEST || !words.iter().any(|known| known.eq_ignore_ascii_case(word)) {
            continue;
        }
        let mut readings = vec![rest];
        let mut from = 0;
        for part in rest.split_whitespace().take(MOST_WORDS) {
            let at = rest[from..].find(part).map_or(from, |at| at + from);
            from = at + part.len();
            readings.push(if rest.starts_with('-') {
                &rest[at..]
            } else {
                part
            });
        }
        readings.dedup();
        let readings = readings.into_iter().map(|text| text.trim_matches('"'));
        picked.add(readings.map(|text| Written::File(text.to_string())));
    }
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
