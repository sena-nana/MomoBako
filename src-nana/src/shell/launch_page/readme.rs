//! 把说明拆成一段一段：Markdown 交给 NanaUI 解析，纯文字按空行分段。

use nana_ui::runtime::{MarkdownBlock, MarkdownBlockKind, MarkdownSpan, NativeMarkdown};

use crate::backend::services::mutsuki_host::WorkText;

/// 最多排这么多段，再长的说明用别的程序看。
const MAX_PARTS: usize = 400;
/// 一段文字最多这么长，免得一整份没有空行的日志排成一段。
const MAX_LINES: usize = 60;

/// 一小截文字。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Span {
    pub text: String,
    pub strong: bool,
    pub emphasis: bool,
    pub code: bool,
    pub link: Option<String>,
}

/// 说明里的一段。
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Part {
    /// 标题，级别从 1 起。
    Heading(u8, String),
    Text(Vec<Span>),
    /// 列表里的一项，缩进几层；项目符号已经在文字前面。
    Item(usize, Vec<Span>),
    Quote(Vec<Span>),
    Code(String),
    /// 资源库里的一张图。
    Picture(String),
    /// 表头和各行。
    Table(Vec<Vec<String>>),
    Rule,
}

/// 读好的说明。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Reading {
    pub parts: Vec<Part>,
    /// 太长，后面的没有排。
    pub cut: bool,
}

impl Reading {
    /// 里面的图，按出现的次序。
    pub(super) fn pictures(&self) -> impl Iterator<Item = &str> {
        self.parts.iter().filter_map(|part| match part {
            Part::Picture(path) => Some(path.as_str()),
            _ => None,
        })
    }

    /// 开头的两段正文，没有展开完整说明时写它们。标题、代码和分隔线不算。
    pub(super) fn opening(&self) -> Vec<Part> {
        let words = |spans: &[Span]| {
            let text = spans.iter().flat_map(|span| span.text.chars());
            text.filter(|c| c.is_alphanumeric()).count() > 4
        };
        let paragraphs = self
            .parts
            .iter()
            .filter(|part| matches!(part, Part::Text(spans) if words(spans)));
        paragraphs.take(2).cloned().collect()
    }
}

/// 读一份说明。
pub(super) fn read(text: &str, readme: &WorkText) -> Reading {
    let mut parts = match readme.format.as_str() {
        "markdown" => markdown(text, &readme.path),
        _ => plain(text),
    };
    let cut = parts.len() > MAX_PARTS;
    parts.truncate(MAX_PARTS);
    Reading { parts, cut }
}

fn plain(text: &str) -> Vec<Part> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut parts = Vec::new();
    let mut lines: Vec<&str> = Vec::new();
    let mut close = |lines: &mut Vec<&str>| {
        let words = lines.join("\n");
        lines.clear();
        // 「======」是画的线。
        if !words.contains(char::is_alphanumeric) && words.trim().chars().count() > 3 {
            parts.push(Part::Rule);
        } else if !words.trim().is_empty() {
            parts.push(Part::Text(vec![Span {
                text: words.trim_matches('\n').to_string(),
                ..Span::default()
            }]));
        }
    };
    for line in text.lines() {
        if line.trim().is_empty() || lines.len() >= MAX_LINES {
            close(&mut lines);
        }
        if !line.trim().is_empty() {
            lines.push(line.trim_end());
        }
    }
    close(&mut lines);
    parts
}

fn markdown(text: &str, path: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    for block in NativeMarkdown::from_source(&without_html(text)).blocks() {
        match block {
            MarkdownBlock::Text { kind, spans } => text_parts(&mut parts, kind, spans, path),
            MarkdownBlock::Code { source, .. } => {
                parts.push(Part::Code(source.trim_end().to_string()));
            }
            MarkdownBlock::Mermaid(source) | MarkdownBlock::DisplayMath(source) => {
                parts.push(Part::Code(source.to_string()));
            }
            MarkdownBlock::Table(table) => {
                let words = |spans: &Vec<MarkdownSpan>| {
                    let texts = spans.iter().map(|span| span.text.as_str());
                    texts.collect::<String>()
                };
                let rows = std::iter::once(&table.header).chain(&table.rows);
                parts.push(Part::Table(
                    rows.map(|row| row.iter().map(words).collect()).collect(),
                ));
            }
            MarkdownBlock::Rule => parts.push(Part::Rule),
        }
    }
    parts
}

/// 一段文字：里面的图单独排，网上的图（多半是徽章）不要。
fn text_parts(parts: &mut Vec<Part>, kind: &MarkdownBlockKind, spans: &[MarkdownSpan], path: &str) {
    let mut words = Vec::new();
    let mut pictures = Vec::new();
    for span in spans {
        if let Some(source) = &span.image {
            pictures.extend(beside(path, source).filter(|path| !path.ends_with(".svg")));
        } else if !span.text.is_empty() {
            words.push(Span {
                text: span.text.clone(),
                strong: span.strong,
                emphasis: span.emphasis,
                code: span.code || span.inline_math,
                link: span.link.clone(),
            });
        }
    }
    let written = words.iter().any(|span| !span.text.trim().is_empty());
    if written {
        parts.push(match kind {
            MarkdownBlockKind::Heading(level) => {
                Part::Heading(*level, words.into_iter().map(|span| span.text).collect())
            }
            MarkdownBlockKind::ListItem { depth } => Part::Item(usize::from(*depth), words),
            MarkdownBlockKind::Quote | MarkdownBlockKind::Alert { .. } => Part::Quote(words),
            MarkdownBlockKind::Paragraph => Part::Text(words),
        });
    }
    parts.extend(pictures.into_iter().map(Part::Picture));
}

/// 去掉排版用的 HTML：`<img src>` 换成 Markdown 的图，`<br>` 换行，别的标签只留里面的字。代码里的原样留着。
fn without_html(text: &str) -> String {
    let mut done = String::with_capacity(text.len());
    let mut fence: Option<&str> = None;
    let mut comment = false;
    for line in text.lines() {
        let start = line.trim_start();
        let mark = ["```", "~~~"]
            .into_iter()
            .find(|mark| start.starts_with(mark));
        let inside = fence.is_some();
        match (fence, mark) {
            (None, Some(mark)) => fence = Some(mark),
            (Some(open), Some(mark)) if open == mark => fence = None,
            _ => {}
        }
        if inside || fence.is_some() || line.starts_with("    ") {
            done.push_str(line);
        } else {
            strip_tags(line, &mut comment, &mut done);
        }
        done.push('\n');
    }
    done
}

fn strip_tags(line: &str, comment: &mut bool, done: &mut String) {
    let mut rest = line;
    let mut code = false;
    loop {
        if *comment {
            let Some((_, after)) = rest.split_once("-->") else {
                return;
            };
            *comment = false;
            rest = after;
        }
        let Some(at) = rest.find(['<', '`']) else {
            done.push_str(rest);
            return;
        };
        done.push_str(&rest[..at]);
        rest = &rest[at..];
        if rest.starts_with('`') || code {
            code ^= rest.starts_with('`');
            done.push_str(&rest[..1]);
            rest = &rest[1..];
            continue;
        }
        if let Some(after) = rest.strip_prefix("<!--") {
            *comment = true;
            rest = after;
            continue;
        }
        let named = rest[1..].starts_with(|c: char| c == '/' || c.is_ascii_alphabetic());
        // `<https://…>` 是链接，不是标签。
        let tag = rest.split_once('>').filter(|(tag, _)| {
            named && !tag.contains("://") | tag.contains(' ') && !tag.contains('@')
        });
        let Some((tag, after)) = tag else {
            done.push('<');
            rest = &rest[1..];
            continue;
        };
        let name = tag[1..].split([' ', '/', '\t']).next().unwrap_or_default();
        if name.eq_ignore_ascii_case("img") {
            if let Some(source) = attribute(tag, "src") {
                done.push_str(&format!("![](<{source}>)"));
            }
        } else if name.eq_ignore_ascii_case("br") {
            done.push(' ');
        }
        rest = after;
    }
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let at = tag.find(&format!("{name}="))?;
    let value = &tag[at + name.len() + 1..];
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    value[1..].split_once(quote).map(|(value, _)| value)
}

/// 说明里写的相对位置在资源库里是哪个路径。网址、绝对路径和跑到资源库外面的没有。
pub(super) fn beside(readme: &str, target: &str) -> Option<String> {
    let target = target.split(['#', '?']).next().unwrap_or_default().trim();
    if target.is_empty() || target.contains(':') || target.starts_with(['/', '\\']) {
        return None;
    }
    let folder = readme.rsplit_once('/').map_or("", |(folder, _)| folder);
    let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    let target = decoded(target);
    for part in target.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/")).filter(|path| !path.is_empty())
}

/// 网址里的 `%E5%9B%BE` 换回字。
fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut done = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = text.get(at + 1..at + 3).filter(|_| bytes[at] == b'%');
        if let Some(byte) = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
            done.push(byte);
            at += 3;
        } else {
            done.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(done).unwrap_or_else(|_| text.to_string())
}

/// 游戏和老软件的说明常是 GBK 或者 Shift-JIS，不写明是哪种。
///
/// 算法：有字节序标记或者是 UTF-8 的照旧读。剩下的先当 Shift-JIS 解，解得通而且假名占到两成才算日文：
/// GBK 的字凑巧也能解成几个假名。不然按 GBK。
pub(crate) fn decode(bytes: &[u8]) -> String {
    use encoding_rs::{Encoding, GBK, SHIFT_JIS};

    let whole = crate::prepare_preview_text(bytes);
    let head = match whole.truncated_at {
        Some(at) => &bytes[..at as usize],
        None => bytes,
    };
    let broken = whole.text.contains(char::REPLACEMENT_CHARACTER);
    if !broken || Encoding::for_bom(bytes).is_some() || std::str::from_utf8(bytes).is_ok() {
        return whole.text;
    }
    let (japanese, _, broken) = SHIFT_JIS.decode(head);
    let kana = japanese
        .chars()
        .filter(|c| matches!(c, 'ぁ'..='ヿ'))
        .count();
    let others = japanese.chars().filter(|c| !c.is_ascii()).count();
    if !broken && kana > 0 && kana * 5 >= others {
        return japanese.into_owned();
    }
    GBK.decode(head).0.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(format: &str) -> WorkText {
        WorkText {
            path: "p/docs/README.md".into(),
            format: format.into(),
        }
    }

    #[test]
    fn markdown_keeps_local_pictures_and_drops_badges() {
        let source = "# 潮汐时钟\n\n[![build](https://ci/x.svg)](https://ci)\n\n\
            桌面上的**一只钟**，见 [说明](https://a.b)。\n\n![](../shot%201.png)\n\n\
            <p align=\"center\"><img src='a.png' width=3></p>\n\n```sh\ncargo run <x>\n```\n";
        let reading = read(source, &text("markdown"));
        assert_eq!(
            reading.pictures().collect::<Vec<_>>(),
            ["p/shot 1.png", "p/docs/a.png"]
        );
        assert_eq!(reading.parts[0], Part::Heading(1, "潮汐时钟".into()));
        let Part::Text(spans) = &reading.parts[1] else {
            panic!("第二段是文字：{:?}", reading.parts);
        };
        assert!(spans[1].strong && spans[1].text == "一只钟");
        assert!(
            spans
                .iter()
                .any(|span| span.link.as_deref() == Some("https://a.b"))
        );
        assert_eq!(
            reading.parts.last(),
            Some(&Part::Code("cargo run <x>".into()))
        );
        assert_eq!(reading.opening().len(), 1);
    }

    #[test]
    fn html_goes_away_but_its_words_stay() {
        let strip = |text: &str| without_html(text).trim_end().to_string();
        assert_eq!(
            strip("<b>要</b> a < b <!-- 不要\n还是不要 --> 尾"),
            "要 a < b \n 尾"
        );
        assert_eq!(strip("`<div>` <https://a.b>"), "`<div>` <https://a.b>");
        assert_eq!(strip("```\n<div>\n```"), "```\n<div>\n```");
    }

    #[test]
    fn plain_text_breaks_at_blank_lines() {
        let reading = read(
            "==========\r\n\r\n你在岛上当守夜人。\r\n白天修东西。\r\n\r\n方向键走动。",
            &text("text"),
        );
        assert_eq!(reading.parts.len(), 3);
        let opening = reading.opening();
        assert_eq!(opening.len(), 2, "画的线不算正文");
        assert!(matches!(&opening[0], Part::Text(spans) if spans[0].text.lines().count() == 2));
    }

    #[test]
    fn links_never_leave_the_repository() {
        assert_eq!(
            beside("p/README.md", "docs/a.md#x").as_deref(),
            Some("p/docs/a.md")
        );
        assert_eq!(beside("p/README.md", "../../x"), None);
        assert_eq!(beside("p/README.md", "C:\\x.exe"), None);
        assert_eq!(beside("p/README.md", "//host/x"), None);
        assert_eq!(beside("p/README.md", "#节"), None);
    }

    #[test]
    fn old_readmes_are_read_in_their_own_encoding() {
        let chinese = "方向键走动，睡觉时自动存档。";
        assert_eq!(decode(&encoding_rs::GBK.encode(chinese).0), chinese);
        let japanese = "これはゲームのせつめいです。";
        assert_eq!(decode(&encoding_rs::SHIFT_JIS.encode(japanese).0), japanese);
        assert_eq!(decode(chinese.as_bytes()), chinese);
    }
}
