//! 把一份 HTML 或 FB2 换成段落。
//!
//! 用浏览器同一套规则切标签（`html5ever` 的词法部分），不建整棵树：书里常有没关好的标签，边读边换不会出错，也
//! 不怕有意套上几十万层的文件。块级标签开始或结束时把手上的字收成一段；段是标题、引文还是列表，看它正套在什么
//! 标签里面。

use std::cell::RefCell;

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    BufferQueue, StartTag, Tag, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};

use crate::css::Sheet;
use crate::text::{
    Align, Anchors, Block, Kind, Look, Pictures, Room, Section, Span, PARAGRAPH_CHARS,
};

/// 标签最多记这么多层，再深的不管样子，照样出字。
const MAX_DEPTH: usize = 200;
/// 夹在字里、比这还小的图是装饰或生僻字，不单独成段。
const TINY: u32 = 64;

/// 一份正文怎么读。
pub struct Source<'a> {
    pub text: &'a str,
    /// 按 FB2 的标签认。
    pub fb2: bool,
    pub sheet: &'a Sheet,
    /// 整本书共用一份，用完了后面的都不读，调用方最后要 [`Room::check`]。
    pub room: &'a mut Room,
}

/// 换成段落接在 `sections` 最后一节后面，锚点的位置记进 `anchors`，名字前面加上 `file`。
///
/// 遇到 MOBI 的分页标签（`mbp:pagebreak`）另起一节。
pub fn read(
    source: Source,
    file: &str,
    sections: &mut Vec<Section>,
    anchors: &mut Anchors,
    pictures: &mut Pictures,
) {
    let reader = RefCell::new(Reader {
        fb2: source.fb2,
        sheet: source.sheet,
        room: source.room,
        file,
        sections,
        anchors,
        pictures,
        open: Vec::new(),
        deep: 0,
        spans: Vec::new(),
        written: 0,
        space: Space::None,
        waiting: Vec::new(),
        ruby: None,
        marker: None,
    });
    let input = BufferQueue::default();
    input.push_back(StrTendril::from_slice(source.text));
    let tokenizer = Tokenizer::new(Sink(reader), TokenizerOpts::default());
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    tokenizer.sink.0.borrow_mut().flush();
}

/// 只要字：简介里常夹着标签。
pub fn plain(text: &str) -> String {
    let mut sections = vec![Section::default()];
    read(
        Source {
            text,
            fb2: false,
            sheet: &Sheet::default(),
            room: &mut Room::default(),
        },
        "",
        &mut sections,
        &mut Anchors::default(),
        &mut |_| None,
    );
    let blocks = sections.iter().flat_map(|section| &section.blocks);
    blocks.map(Block::text).collect::<Vec<_>>().join("\n")
}

/// 一个还没关的标签。
struct Open {
    name: String,
    look: Look,
    align: Align,
    /// 里面的字不要。
    hidden: bool,
    /// 列表数到第几条了。
    items: usize,
}

/// 攒着还没写出去的空白。
#[derive(Clone, Copy, PartialEq)]
enum Space {
    None,
    /// 有空格。
    Plain,
    /// 有换行：两边都是中日文时什么都不留。
    Line,
}

struct Reader<'a, 'p> {
    fb2: bool,
    sheet: &'a Sheet,
    room: &'a mut Room,
    file: &'a str,
    sections: &'a mut Vec<Section>,
    anchors: &'a mut Anchors,
    pictures: &'a mut Pictures<'p>,
    open: Vec<Open>,
    /// 超出 [`MAX_DEPTH`] 的有几层。
    deep: usize,
    spans: Vec<Span>,
    /// 手上这一段有多少字节了。
    written: usize,
    space: Space,
    /// 等下一段出来才知道位置的锚点。
    waiting: Vec<String>,
    /// 正在读的注音。
    ruby: Option<String>,
    /// 列表项开头的记号，等字出来时写。
    marker: Option<String>,
}

struct Sink<'a, 'p>(RefCell<Reader<'a, 'p>>);

impl TokenSink for Sink<'_, '_> {
    type Handle = ();

    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let mut reader = self.0.borrow_mut();
        if reader.room.is_full() {
            return TokenSinkResult::Continue;
        }
        match token {
            Token::CharacterTokens(text) => reader.text(&text),
            Token::TagToken(tag) => {
                let name = tag.name.to_string();
                if tag.kind != StartTag {
                    reader.close(&name);
                    return TokenSinkResult::Continue;
                }
                reader.start(&tag, &name);
                if tag.self_closing && !is_void(&name) {
                    reader.close(&name);
                } else if matches!(name.as_str(), "script" | "style") {
                    // 里面的小于号不是标签。
                    return TokenSinkResult::RawData(RawKind::Rawtext);
                }
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

fn is_void(name: &str) -> bool {
    matches!(
        name,
        "br" | "hr"
            | "img"
            | "image"
            | "link"
            | "meta"
            | "input"
            | "col"
            | "empty-line"
            | "mbp:pagebreak"
    )
}

/// 开始和结束时要另起一段的标签。
fn is_block(name: &str) -> bool {
    matches!(
        name,
        "p" | "div"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "li"
            | "ul"
            | "ol"
            | "dl"
            | "dt"
            | "dd"
            | "blockquote"
            | "pre"
            | "table"
            | "tr"
            | "caption"
            | "section"
            | "article"
            | "aside"
            | "header"
            | "footer"
            | "nav"
            | "main"
            | "figure"
            | "figcaption"
            | "body"
            | "center"
            | "address"
            | "hr"
            | "title"
            | "subtitle"
            | "epigraph"
            | "cite"
            | "poem"
            | "stanza"
            | "v"
            | "text-author"
            | "annotation"
            | "empty-line"
            | "date"
    )
}

/// 太长的一段切成几段：切在后半截最后一个句末，这一截里没有句末就从这一截起另起一段，整截都太长才硬切。
/// 带注音的一截不从中间切。
fn parts(spans: Vec<Span>) -> Vec<Vec<Span>> {
    let ends = |c: char| matches!(c, '\n' | '。' | '！' | '？' | '”' | '」' | '.' | '!' | '?');
    let mut done = Vec::new();
    let mut part = Vec::new();
    let mut used = 0;
    for span in spans {
        if used >= PARAGRAPH_CHARS {
            done.push(std::mem::take(&mut part));
            used = 0;
        }
        let mut rest = span.text.as_str();
        while span.ruby.is_none() {
            let Some((end, _)) = rest.char_indices().nth(PARAGRAPH_CHARS - used) else {
                break;
            };
            let near = rest[..end].char_indices().rev().take(PARAGRAPH_CHARS / 2);
            let sentence = near.into_iter().find(|(_, c)| ends(*c));
            let cut = match sentence {
                Some((at, c)) => at + c.len_utf8(),
                None if used > 0 => 0,
                None => end,
            };
            if cut > 0 {
                part.push(Span {
                    text: rest[..cut].to_string(),
                    look: span.look,
                    ruby: None,
                });
            }
            rest = rest[cut..].trim_start_matches(' ');
            done.push(std::mem::take(&mut part));
            used = 0;
        }
        used += rest.chars().count();
        if !rest.is_empty() {
            part.push(Span {
                text: rest.to_string(),
                ..span
            });
        }
    }
    done.push(part);
    done.retain(|spans| !spans.is_empty());
    done
}

impl Reader<'_, '_> {
    fn start(&mut self, tag: &Tag, name: &str) {
        let attribute = |wanted: &str| {
            let mut all = tag.attrs.iter();
            all.find(|attribute| {
                let local: &str = &attribute.name.local;
                local == wanted
                    || local
                        .rsplit_once(':')
                        .is_some_and(|(_, rest)| rest == wanted)
            })
            .map(|attribute| attribute.value.to_string())
        };
        let block = is_block(name);
        if block {
            self.flush();
        }
        for anchor in ["id", "name"].into_iter().filter_map(attribute) {
            let anchor = format!("{}#{anchor}", self.file);
            self.room.take(anchor.len());
            self.waiting.push(anchor);
        }
        let hidden = self.hidden();
        match name {
            "br" if !hidden => {
                self.trim_end();
                // 整章只用换行分段的书：连着两个换行，或者已经很长了，就是一段完了。
                let long = self.written > PARAGRAPH_CHARS;
                let prose = matches!(self.kind().0, Kind::Paragraph | Kind::Quote);
                if prose && self.ruby.is_none() && (long || self.last() == Some('\n')) {
                    self.flush();
                } else {
                    self.push("\n");
                }
            }
            "hr" if !hidden => self.block(Block {
                kind: Kind::Rule,
                ..Block::default()
            }),
            "img" | "image" if !hidden => {
                let source = attribute("src").or_else(|| attribute("href"));
                let source = source.or_else(|| attribute("recindex"));
                if let Some(source) = source {
                    self.picture(&source, attribute("alt"));
                }
            }
            "mbp:pagebreak" => {
                self.flush();
                self.sections.push(Section::default());
            }
            // 一格一格的字用全角空格隔开。
            "td" | "th" if !self.spans.is_empty() => self.push("\u{3000}"),
            // 套得太深、记不下的 `rt` 等不到结束，里面的字当正文。
            "rt" if self.open.len() < MAX_DEPTH => {
                self.annotate();
                self.ruby = Some(String::new());
            }
            "rp" | "rb" => self.annotate(),
            _ => {}
        }
        if is_void(name) {
            return;
        }
        if self.open.len() >= MAX_DEPTH {
            self.deep += 1;
            return;
        }
        if name == "li" {
            self.marker = Some(self.marker_of_item());
        }
        let mut rule = self.sheet.of(name, &attribute("class").unwrap_or_default());
        if let Some(style) = attribute("style") {
            rule.over(&Sheet::inline(&style));
        }
        let parent = self.open.last();
        let mut look = parent.map(|open| open.look).unwrap_or_default();
        let mut align = parent.map(|open| open.align).unwrap_or_default();
        match name {
            "b" | "strong" => look.bold = true,
            "i" | "em" | "emphasis" => look.italic = true,
            "cite" | "dfn" | "var" if !self.fb2 => look.italic = true,
            "sup" | "sub" | "small" => look.small = true,
            "center" => align = Align::Center,
            "text-author" => align = Align::End,
            _ => {}
        }
        match attribute("align").as_deref() {
            Some("center") => align = Align::Center,
            Some("right") => align = Align::End,
            _ => {}
        }
        // 标题的粗体由宿主定，样式表里写的不算。
        if let Some(bold) = rule.bold.filter(|_| !name.starts_with('h')) {
            look.bold = bold;
        }
        look.italic = rule.italic.unwrap_or(look.italic);
        align = rule.align.unwrap_or(align);
        let hidden = hidden
            || rule.hidden == Some(true)
            || match name {
                "head" | "script" | "style" | "rp" | "rtc" | "noscript" | "template" => true,
                "title" => !self.fb2,
                "description" | "binary" | "stylesheet" => self.fb2,
                _ => false,
            };
        self.open.push(Open {
            name: name.to_string(),
            look,
            align,
            hidden,
            items: 0,
        });
    }

    /// 有序列表写第几条，别的写圆点。
    fn marker_of_item(&mut self) -> String {
        let mut open = self.open.iter_mut().rev();
        match open.find(|open| matches!(open.name.as_str(), "ul" | "ol")) {
            Some(list) if list.name == "ol" => {
                list.items += 1;
                format!("{}. ", list.items)
            }
            _ => "• ".into(),
        }
    }

    fn close(&mut self, name: &str) {
        if self.deep > 0 {
            self.deep -= 1;
            return;
        }
        let Some(at) = self.open.iter().rposition(|open| open.name == name) else {
            return;
        };
        // 结束标签可以省，外面的关了，里面的注音也就完了。
        if self.open[at..].iter().any(|open| open.name == "rt") {
            self.annotate();
        }
        if is_block(name) {
            self.flush();
        }
        self.open.truncate(at);
    }

    /// 读音注在前面那截字上。
    fn annotate(&mut self) {
        let Some(ruby) = self.ruby.take() else {
            return;
        };
        let ruby = ruby.trim();
        let Some(span) = self.spans.last_mut() else {
            return;
        };
        if !ruby.is_empty() && span.ruby.is_none() {
            span.ruby = Some(ruby.to_string());
        }
    }

    fn hidden(&self) -> bool {
        self.open.last().is_some_and(|open| open.hidden)
    }

    fn inside(&self, name: &str) -> bool {
        self.open.iter().any(|open| open.name == name)
    }

    /// 一截字。连着的空白并成一个空格；中日文之间只因为源文件换行才有的空白不要。
    fn text(&mut self, text: &str) {
        if self.hidden() {
            return;
        }
        if let Some(ruby) = &mut self.ruby {
            self.room.take(text.len());
            ruby.push_str(text);
            return;
        }
        if self.inside("pre") {
            self.push(text);
            return;
        }
        let mut kept = String::with_capacity(text.len());
        for c in text.chars() {
            if matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{c}') {
                self.space = match (self.space, c) {
                    (Space::Line, _) | (_, '\n' | '\r') => Space::Line,
                    _ => Space::Plain,
                };
                continue;
            }
            if self.space != Space::None {
                let last = kept.chars().next_back().or_else(|| self.last());
                let wide = |c: char| c >= '\u{2e80}';
                let joined = self.space == Space::Line && last.is_some_and(wide) && wide(c);
                if last.is_some_and(|last| last != '\n') && !joined {
                    kept.push(' ');
                }
                self.space = Space::None;
            }
            // 软连字符只告诉排版哪里能断，宿主自己会断。
            if !matches!(c, '\u{ad}' | '\u{feff}') {
                kept.push(c);
            }
        }
        if !kept.is_empty() {
            self.push(&kept);
        }
    }

    fn last(&self) -> Option<char> {
        self.spans
            .iter()
            .rev()
            .find_map(|span| span.text.chars().next_back())
    }

    fn trim_end(&mut self) {
        self.space = Space::None;
        if let Some(span) = self.spans.last_mut() {
            span.text.truncate(span.text.trim_end_matches(' ').len());
        }
    }

    fn push(&mut self, text: &str) {
        self.room.take(text.len());
        self.written += text.len();
        let look = self.open.last().map(|open| open.look).unwrap_or_default();
        let ruby = self.inside("ruby");
        match self.spans.last_mut() {
            // 注过音的字后面另起一截；注音里的每一截也分开。
            Some(span) if span.look == look && span.ruby.is_none() && !ruby => {
                span.text.push_str(text);
            }
            _ => self.spans.push(Span {
                text: text.to_string(),
                look,
                ruby: None,
            }),
        }
    }

    fn picture(&mut self, source: &str, alt: Option<String>) {
        let Some(picture) = (self.pictures)(source) else {
            return;
        };
        let inline = !self.spans.is_empty() || self.inside("p") && picture.width < TINY;
        if inline && picture.width < TINY && picture.height < TINY {
            // 生僻字的图片常把字写在替代文字里。
            if let Some(alt) = alt.filter(|alt| alt.chars().count() == 1) {
                self.push(&alt);
            }
            return;
        }
        self.flush();
        self.block(Block {
            kind: Kind::Image,
            picture: Some(picture),
            ..Block::default()
        });
    }

    fn block(&mut self, block: Block) {
        if self.sections.is_empty() {
            self.sections.push(Section::default());
        }
        let section = self.sections.len() - 1;
        let place = (section, self.sections[section].blocks.len());
        for anchor in self.waiting.drain(..) {
            self.anchors.entry(anchor).or_insert(place);
        }
        self.room.take(0);
        self.sections[section].blocks.push(block);
    }

    /// 把手上的字收成一段。只有空白的不要。
    fn flush(&mut self) {
        self.annotate();
        self.space = Space::None;
        self.written = 0;
        let mut spans = std::mem::take(&mut self.spans);
        let pre = self.inside("pre");
        // 开头的全角空格是手打的缩进，宿主自己会缩进。
        while let Some(first) = spans.first_mut().filter(|_| !pre) {
            first.text = first.text.trim_start().to_string();
            if !first.text.is_empty() {
                break;
            }
            spans.remove(0);
        }
        while let Some(last) = spans.last_mut() {
            last.text.truncate(last.text.trim_end().len());
            if !last.text.is_empty() {
                break;
            }
            spans.pop();
        }
        if spans.is_empty() {
            return;
        }
        let align = self.open.last().map(|open| open.align).unwrap_or_default();
        let (kind, level) = self.kind();
        if kind == Kind::Item {
            if let Some(marker) = self.marker.take() {
                spans.insert(
                    0,
                    Span {
                        text: marker,
                        ..Span::default()
                    },
                );
            }
        }
        for spans in parts(spans) {
            self.block(Block {
                kind,
                level,
                align,
                spans,
                picture: None,
            });
        }
    }

    /// 手上这一段是什么，看它套在哪些标签里，里面的先算。
    fn kind(&self) -> (Kind, u8) {
        let count = |names: &[&str]| {
            let open = self.open.iter();
            open.filter(|open| names.contains(&open.name.as_str()))
                .count() as u8
        };
        for open in self.open.iter().rev() {
            let name = open.name.as_str();
            match name {
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    return (Kind::Heading, name.as_bytes()[1] - b'0');
                }
                "title" if self.fb2 => {
                    return (Kind::Heading, count(&["section"]).clamp(1, 6));
                }
                "subtitle" => return (Kind::Heading, (count(&["section"]) + 1).clamp(4, 6)),
                "li" => return (Kind::Item, count(&["ul", "ol"]).max(1)),
                "blockquote" | "epigraph" | "poem" | "annotation" => return (Kind::Quote, 0),
                "cite" if self.fb2 => return (Kind::Quote, 0),
                "pre" => return (Kind::Pre, 0),
                _ => {}
            }
        }
        (Kind::Paragraph, 0)
    }
}
