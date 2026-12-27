//! 拆 FB2：一份 XML，开头是书的资料，接着是正文，图片用 base64 写在最后。扩展名是 fbz 的外面还有一层 ZIP。

use std::collections::HashMap;
use std::io::{BufReader, Read};
use std::path::Path;

use base64::Engine as _;
use momobako_mutsuki_plugin_sdk::disk;
use roxmltree::Node;
use zip::ZipArchive;

use crate::css::Sheet;
use crate::markup::{self, Source};
use crate::meta::Info;
use crate::text::{measure, Anchors, Kind, Picture, Room, Section, TextBook, HEAD_BYTES};
use crate::xml::{self, text_of};

pub fn open(path: &Path) -> Result<TextBook, String> {
    let text = read(path)?;
    let mut book = TextBook::default();
    if let Some(description) = element(&text, "description") {
        match description_of(description) {
            Ok((info, cover)) => {
                book.info = info;
                book.cover = cover;
            }
            Err(error) => eprintln!("description skipped: {error}"),
        }
    }
    let pictures = pictures(&text);
    book.cover = book
        .cover
        .filter(|cover| pictures.contains_key(cover.as_str()));
    // 图片在正文后面，一起切标签太慢。
    let body = text.find("<binary").map_or(text.as_str(), |at| &text[..at]);
    book.sections.push(Section::default());
    let mut room = Room::default();
    markup::read(
        Source {
            text: body,
            fb2: true,
            sheet: &Sheet::default(),
            room: &mut room,
        },
        "",
        &mut book.sections,
        &mut Anchors::default(),
        &mut |link| {
            let name = link.strip_prefix('#')?;
            let head = decode(pictures.get(name)?, HEAD_BYTES)?;
            let (width, height) = measure(&head)?;
            Some(Picture {
                name: name.to_string(),
                width,
                height,
            })
        },
    );
    room.check()?;
    // 一级标题各起一节，换章时另起一页。
    let blocks = book.sections.drain(..).flat_map(|section| section.blocks);
    let mut sections = vec![Section::default()];
    let mut heading = false;
    for block in blocks {
        let opens = block.kind == Kind::Heading && block.level == 1;
        if opens && !heading {
            sections.push(Section::default());
        }
        heading = opens;
        if let Some(section) = sections.last_mut() {
            section.blocks.push(block);
        }
    }
    book.sections = sections;
    book.finish()
}

pub fn file(path: &Path, name: &str) -> Result<Vec<u8>, String> {
    let text = read(path)?;
    let pictures = pictures(&text);
    pictures
        .get(name)
        .and_then(|picture| decode(picture, usize::MAX))
        .ok_or_else(|| "书里没有这个文件".into())
}

fn read(path: &Path) -> Result<String, String> {
    let file = disk::open(path).map_err(|error| format!("读不出文件（{error}）"))?;
    let mut reader = BufReader::new(file);
    let bad = |error| format!("读不出文件（{error}）");
    let mut head = [0; 2];
    reader.read_exact(&mut head).map_err(bad)?;
    let file = disk::open(path).map_err(|error| format!("读不出文件（{error}）"))?;
    let mut reader = BufReader::new(file);
    let mut bytes = Vec::new();
    let limit = crate::MAX_FILE_BYTES + 1;
    if &head == b"PK" {
        let mut zip =
            ZipArchive::new(reader).map_err(|error| format!("压缩包打不开（{error}）"))?;
        let name = zip
            .file_names()
            .flatten()
            .find(|name| name.to_lowercase().ends_with(".fb2"));
        let name = name.ok_or("压缩包里没有 FB2")?.to_string();
        let entry = zip
            .by_name(&name)
            .map_err(|error| format!("压缩包打不开（{error}）"))?;
        entry.take(limit).read_to_end(&mut bytes).map_err(bad)?;
    } else {
        reader
            .by_ref()
            .take(limit)
            .read_to_end(&mut bytes)
            .map_err(bad)?;
    }
    if bytes.len() as u64 >= limit {
        return Err("文件太大".into());
    }
    let text = xml::decode(&bytes);
    if !text.contains("<FictionBook") {
        return Err("不是能识别的 FB2 文件".into());
    }
    Ok(text)
}

/// 一个标签连同里面的全部内容。
fn element<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let start = text.find(&format!("<{name}"))?;
    let close = format!("</{name}>");
    let end = text[start..].find(&close)?;
    Some(&text[start..start + end + close.len()])
}

/// 编号到 base64。
fn pictures(text: &str) -> HashMap<&str, &str> {
    let parts = text.split("<binary").skip(1);
    parts
        .filter_map(|part| {
            let (tag, body) = part.split_once('>')?;
            let id = tag.split_once("id=")?.1;
            let id = id.get(1..)?.split(['"', '\'']).next()?;
            Some((id, body.split('<').next()?))
        })
        .collect()
}

/// 解 base64，最多要 `limit` 个字节。里面的换行去掉。
fn decode(text: &str, limit: usize) -> Option<Vec<u8>> {
    let wanted = limit.div_ceil(3).saturating_mul(4);
    let kept = text.bytes().filter(|byte| !byte.is_ascii_whitespace());
    let kept = kept.take(wanted).collect::<Vec<_>>();
    base64::engine::general_purpose::STANDARD.decode(kept).ok()
}

/// 书的资料，和封面图的编号。
fn description_of(text: &str) -> Result<(Info, Option<String>), String> {
    // 命名空间写在外层的标签上，单独拿出来要补一个。
    let text = format!("<r xmlns:l=\"l\" xmlns:xlink=\"x\">{text}</r>");
    let text = xml::checked(&text)?;
    let document = xml::parse(&text)?;
    let find = |parent: Node<'_, '_>, name: &str| {
        let found = parent
            .descendants()
            .find(|node| node.tag_name().name() == name);
        found.map(|node| node.id())
    };
    let node = |parent: &str, name: &str| {
        let parent = document.get_node(find(document.root(), parent)?)?;
        document.get_node(find(parent, name)?)
    };
    let text = |parent: &str, name: &str| {
        node(parent, name)
            .map(|node| text_of(&node))
            .unwrap_or_default()
    };
    let title = document
        .descendants()
        .find(|node| node.tag_name().name() == "title-info");
    let authors = title
        .iter()
        .flat_map(|title| title.children())
        .filter(|node| node.tag_name().name() == "author")
        .map(|author| {
            let part = |name: &str| {
                let found = author
                    .children()
                    .find(|node| node.tag_name().name() == name);
                found.map(|node| text_of(&node)).unwrap_or_default()
            };
            let names = ["first-name", "middle-name", "last-name"].map(part);
            let full = names.iter().filter(|name| !name.is_empty()).cloned();
            match full.collect::<Vec<_>>().join(" ") {
                empty if empty.is_empty() => part("nickname"),
                name => name,
            }
        })
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>();
    let sequence = node("title-info", "sequence");
    let attribute = |name: &str| sequence.and_then(|node| node.attribute(name)).unwrap_or("");
    let date = node("title-info", "date");
    let date = date
        .and_then(|node| node.attribute("value"))
        .map(str::to_string);
    let cover = node("title-info", "coverpage").and_then(|page| {
        let image = page
            .descendants()
            .find(|node| node.tag_name().name() == "image")?;
        let mut links = image.attributes();
        let link = links.find(|attribute| attribute.name() == "href")?;
        Some(link.value().trim_start_matches('#').to_string())
    });
    let info = Info {
        title: text("title-info", "book-title"),
        author: authors.join("、"),
        publisher: text("publish-info", "publisher"),
        language: text("title-info", "lang"),
        isbn: text("publish-info", "isbn"),
        series: attribute("name").to_string(),
        volume: attribute("number").parse().ok(),
        published: date
            .filter(|date| !date.is_empty())
            .unwrap_or_else(|| text("publish-info", "year")),
        description: text("title-info", "annotation"),
    };
    Ok((info, cover))
}
