//! 文字书读出来的样子：一节一节的段落、目录、图片。EPUB、MOBI 和 FB2 各自拆包，都交回 [`TextBook`]。

use std::collections::HashMap;

use serde::Serialize;
use serde_json::{json, Value};

use crate::meta::Info;

/// 一节最多这么多字，再长的在段落处切开，一次调用的结果不会太大。
const SECTION_CHARS: usize = 30_000;
/// 一节最多这么多段：没有字的图片页可能一张接一张。
const SECTION_BLOCKS: usize = 2_000;
/// 一段最多这么多字，再长的切开：宿主画一页要把整段重新排一遍。
pub const PARAGRAPH_CHARS: usize = 4_000;
/// 拆出来的一整本大约最多占这么多内存。压缩过的坏书能展开成几十 GB。
const MAX_ROOM: usize = 256 * 1024 * 1024;
/// 图片的宽高写在开头这一段里。
pub const HEAD_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    #[default]
    Paragraph,
    Heading,
    Quote,
    Item,
    Pre,
    Image,
    Rule,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
}

/// 一段。合同见 `docs/api-design.md` 的 `textReader`。
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Block {
    pub kind: Kind,
    #[serde(skip_serializing_if = "is_default")]
    pub level: u8,
    #[serde(skip_serializing_if = "is_default")]
    pub align: Align,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub spans: Vec<Span>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<Picture>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Span {
    pub text: String,
    #[serde(flatten)]
    pub look: Look,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ruby: Option<String>,
}

/// 一截字的样子。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Look {
    #[serde(skip_serializing_if = "is_default")]
    pub bold: bool,
    #[serde(skip_serializing_if = "is_default")]
    pub italic: bool,
    #[serde(skip_serializing_if = "is_default")]
    pub small: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Picture {
    pub name: String,
    pub width: u32,
    pub height: u32,
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

impl Block {
    pub fn chars(&self) -> usize {
        self.spans
            .iter()
            .map(|span| span.text.chars().count())
            .sum()
    }

    pub fn text(&self) -> String {
        self.spans.iter().map(|span| span.text.as_str()).collect()
    }
}

/// 一本书还能拆出多少东西。每拆出一样记一笔，用完了就不再往下拆，整本当作打不开。
pub struct Room(usize);

impl Default for Room {
    fn default() -> Self {
        Self(MAX_ROOM)
    }
}

impl Room {
    /// 记一样东西：文字的字节数，加上装它的结构。
    pub fn take(&mut self, bytes: usize) {
        self.0 = self.0.saturating_sub(bytes + 128);
    }

    pub fn is_full(&self) -> bool {
        self.0 == 0
    }

    pub fn check(&self) -> Result<(), String> {
        match self.is_full() {
            true => Err("书里的内容太多，打不开".into()),
            false => Ok(()),
        }
    }
}

/// 书里的一个地方：第几节的第几段。
pub type Place = (usize, usize);

/// 目录里的一条。
#[derive(Clone, Debug, PartialEq)]
pub struct Heading {
    pub title: String,
    pub level: u8,
    pub place: Place,
}

/// 一节。`continues` 是从很长的一节里切出来的后半截，不用另起一页。
#[derive(Clone, Debug, Default)]
pub struct Section {
    pub blocks: Vec<Block>,
    pub continues: bool,
}

/// 拆好的一本书。
#[derive(Default)]
pub struct TextBook {
    pub info: Info,
    pub sections: Vec<Section>,
    pub outline: Vec<Heading>,
    pub cover: Option<String>,
    pub font: Option<String>,
}

impl TextBook {
    /// 收尾：没有像样的目录时用正文里的标题当目录，扔掉空的节，切开太长的节，目录跟着改指向。
    pub fn finish(mut self) -> Result<Self, String> {
        // 有的书目录里只有一条「开始」。
        if self.outline.len() < 2 {
            promote(&mut self.sections);
            let found = headings(&self.sections);
            if found.len() > self.outline.len() {
                self.outline = found;
            }
        }
        let mut sections = Vec::new();
        // 原来的每一节从新的第几节开始，里面每一刀切在第几段。
        let mut moved: Vec<(usize, Vec<usize>)> = Vec::new();
        for section in std::mem::take(&mut self.sections) {
            let first = sections.len();
            let mut cuts = vec![0];
            let (mut chars, mut part) = (0, Vec::new());
            for (at, block) in section.blocks.into_iter().enumerate() {
                let size = block.chars();
                let full = chars + size > SECTION_CHARS || part.len() >= SECTION_BLOCKS;
                if full && !part.is_empty() {
                    sections.push(Section {
                        blocks: std::mem::take(&mut part),
                        continues: cuts.len() > 1,
                    });
                    cuts.push(at);
                    chars = 0;
                }
                chars += size;
                part.push(block);
            }
            if !part.is_empty() {
                sections.push(Section {
                    blocks: part,
                    continues: cuts.len() > 1,
                });
            }
            moved.push((first, cuts));
        }
        if sections.is_empty() {
            return Err("里面没有能看的内容".into());
        }
        let count = sections.len();
        self.outline.retain_mut(|heading| {
            let Some((first, cuts)) = moved.get(heading.place.0) else {
                return false;
            };
            let part = cuts.partition_point(|cut| *cut <= heading.place.1) - 1;
            heading.place = (first + part, heading.place.1 - cuts[part]);
            // 指着空的一节时，落到后面一节的开头。
            heading.place.0 < count && !heading.title.is_empty()
        });
        self.sections = sections;
        Ok(self)
    }

    /// `text.open` 的结果。
    pub fn opened(&self) -> Value {
        let sections = self
            .sections
            .iter()
            .map(|section| json!({ "chars": section.chars(), "continues": section.continues }));
        let outline = self.outline.iter().map(|heading| {
            json!({
                "title": heading.title,
                "level": heading.level,
                "section": heading.place.0,
                "block": heading.place.1,
            })
        });
        json!({
            "sections": sections.collect::<Vec<_>>(),
            "outline": outline.collect::<Vec<_>>(),
            "language": self.info.language,
            "cover": self.cover,
            "font": self.font,
        })
    }

    /// 全书多少字，空白不算。
    pub fn words(&self) -> usize {
        let blocks = self.sections.iter().flat_map(|section| &section.blocks);
        let texts = blocks.flat_map(|block| &block.spans);
        texts
            .map(|span| span.text.chars().filter(|c| !c.is_whitespace()).count())
            .sum()
    }
}

impl Section {
    fn chars(&self) -> usize {
        self.blocks.iter().map(Block::chars).sum()
    }
}

/// 一整段都是粗体、又很短的，在没有标题的书里就是标题。
const TITLE_CHARS: usize = 40;

/// 全书没有一个标题时（旧的 MOBI 和一些 FB2 只把标题写成粗体），把短的粗体段落当标题。
fn promote(sections: &mut [Section]) {
    let blocks = || sections.iter().flat_map(|section| &section.blocks);
    let bold = |block: &Block| {
        let chars = block.chars();
        block.kind == Kind::Paragraph
            && (1..=TITLE_CHARS).contains(&chars)
            && block.spans.iter().all(|span| span.look.bold)
    };
    let titles = blocks().filter(|block| bold(block)).count();
    let all = blocks().count();
    // 粗体太多就不是标题，是排版用的。
    if blocks().any(|block| block.kind == Kind::Heading) || titles * 2 > all {
        return;
    }
    let blocks = sections.iter_mut().flat_map(|section| &mut section.blocks);
    for block in blocks.filter(|block| bold(block)) {
        block.kind = Kind::Heading;
        block.level = 1;
        for span in &mut block.spans {
            span.look.bold = false;
        }
    }
}

/// 正文里的一到三级标题。
fn headings(sections: &[Section]) -> Vec<Heading> {
    let mut all = Vec::new();
    for (section, part) in sections.iter().enumerate() {
        for (at, block) in part.blocks.iter().enumerate() {
            if block.kind == Kind::Heading && block.level <= 3 {
                all.push(Heading {
                    title: block.text().replace('\n', " ").trim().to_string(),
                    level: block.level.max(1),
                    place: (section, at),
                });
            }
        }
    }
    let top = all.iter().map(|heading| heading.level).min().unwrap_or(1);
    for heading in &mut all {
        heading.level -= top - 1;
    }
    all
}

/// 量一张图。SVG 看它自己写的宽高或 `viewBox`。
pub fn measure(head: &[u8]) -> Option<(u32, u32)> {
    if let Ok(size) = imagesize::blob_size(head) {
        return Some((size.width as u32, size.height as u32));
    }
    let text = String::from_utf8_lossy(&head[..head.len().min(4096)]);
    let tag = text.split_once("<svg")?.1.split_once('>')?.0;
    let value = |name: &str| {
        let rest = tag.split_once(name)?.1.trim_start().strip_prefix('=')?;
        let rest = rest.trim_start();
        let quote = rest.chars().next()?;
        rest[1..].split(quote).next()
    };
    let number = |text: &str| text.trim_end_matches("px").trim().parse::<f32>().ok();
    let size = |width: f32, height: f32| {
        let fine = (1.0..100_000.0).contains(&width) && (1.0..100_000.0).contains(&height);
        fine.then_some((width as u32, height as u32))
    };
    if let (Some(width), Some(height)) = (
        value(" width").and_then(number),
        value(" height").and_then(number),
    ) {
        return size(width, height);
    }
    let edges = value("viewBox")?.split([' ', ',']).filter_map(number);
    match edges.collect::<Vec<_>>()[..] {
        [_, _, width, height] => size(width, height),
        _ => None,
    }
}

/// 图片叫什么、多大，各格式自己找。找不到或量不出来的没有。
pub type Pictures<'a> = dyn FnMut(&str) -> Option<Picture> + 'a;

/// 锚点在哪一段，编号到地方。
pub type Anchors = HashMap<String, Place>;
