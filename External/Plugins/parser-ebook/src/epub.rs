//! 拆 EPUB：一个 ZIP，里面一份包文档写着书名、章节文件的次序和目录在哪，章节是 XHTML。
//!
//! 整本一次换成段落。有版权保护的不拆，说明原因；只有字体被混淆的照常读，不用那几个字体。

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufReader, Read};
use std::path::Path;

use momobako_mutsuki_plugin_sdk::disk::{self, DiskFile};
use roxmltree::{Document, Node};
use zip::ZipArchive;

use crate::css::Sheet;
use crate::markup::{self, Source};
use crate::meta::{isbn, Info};
use crate::text::{measure, Anchors, Heading, Kind, Picture, Room, Section, TextBook, HEAD_BYTES};
use crate::xml::{self, text_of};

/// 一份章节的上限。
const MAX_CHAPTER_BYTES: u64 = 32 * 1024 * 1024;
/// 包文档、目录这些的上限。正常的只有几十 KB，再大多半是有意撑爆内存的文件。
const MAX_XML_BYTES: u64 = 8 * 1024 * 1024;
/// 全书的字最多这么多字节，一层层压出来的「压缩炸弹」到这里为止。
const MAX_BOOK_BYTES: u64 = 256 * 1024 * 1024;
/// 只把字体打乱、不算版权保护的两种做法。
const FONT_MANGLING: [&str; 2] = [
    "http://www.idpf.org/2008/embedding",
    "http://ns.adobe.com/pdf/enc#RC",
];

struct Package {
    book: ZipArchive<BufReader<DiskFile>>,
    /// 被打乱的字体。
    mangled: HashSet<String>,
    left: u64,
}

/// 包文档里列着的一个文件。
struct Item {
    path: String,
    media: String,
    properties: String,
}

pub fn open(path: &Path) -> Result<TextBook, String> {
    let file = disk::open(path).map_err(|error| format!("读不出文件（{error}）"))?;
    let book = ZipArchive::new(BufReader::new(file))
        .map_err(|error| format!("不是能识别的 EPUB 文件（{error}）"))?;
    let mut package = Package {
        book,
        mangled: HashSet::new(),
        left: MAX_BOOK_BYTES,
    };
    package.check_protection()?;
    let container = package.xml("META-INF/container.xml")?;
    let opf_path = xml::parse(&container)?
        .descendants()
        .find(|node| node.tag_name().name() == "rootfile")
        .and_then(|node| node.attribute("full-path"))
        .ok_or("EPUB 没有写包文档的位置")?
        .to_string();
    let opf = package.xml(&opf_path)?;
    let opf = xml::parse(&opf)?;
    let items = items(&opf, &opf_path);
    let mut anchors = Anchors::new();
    let mut book = TextBook {
        info: info(&opf),
        cover: cover(&opf, &items),
        ..TextBook::default()
    };

    let mut sheet = Sheet::default();
    for item in items.values().filter(|item| item.media == "text/css") {
        match package.text(&item.path, crate::css::MAX_BYTES as u64) {
            Ok(text) => sheet.read(&text, &|link| resolve(&item.path, link)),
            Err(error) => eprintln!("style sheet skipped: {error}"),
        }
    }
    let font = sheet.body_font().map(str::to_string);
    book.font = font.filter(|font| package.usable_font(font));

    let spine = opf
        .descendants()
        .filter(|node| node.tag_name().name() == "itemref")
        .filter_map(|node| items.get(node.attribute("idref")?))
        .filter(|item| item.media.contains("html") || item.media.contains("xml"));
    let mut broken = Vec::new();
    let mut sizes = HashMap::new();
    let mut room = Room::default();
    for item in spine {
        // 一章坏了接着读别的，全坏了才算打不开。
        let text = match package.text(&item.path, MAX_CHAPTER_BYTES) {
            Ok(text) => text,
            Err(error) => {
                eprintln!("chapter skipped: {error}");
                broken.push(error);
                continue;
            }
        };
        anchors.insert(item.path.clone(), (book.sections.len(), 0));
        book.sections.push(Section::default());
        let source = Source {
            text: &text,
            fb2: false,
            sheet: &sheet,
            room: &mut room,
        };
        markup::read(
            source,
            &item.path,
            &mut book.sections,
            &mut anchors,
            &mut |link| {
                let path = resolve(&item.path, link)?;
                let size = *sizes
                    .entry(path.clone())
                    .or_insert_with(|| package.measure(&path));
                size.map(|(width, height)| Picture {
                    name: path,
                    width,
                    height,
                })
            },
        );
    }
    room.check()?;
    if let (true, Some(error)) = (
        book.sections
            .iter()
            .all(|section| section.blocks.is_empty()),
        broken.pop(),
    ) {
        return Err(error);
    }
    book.outline = outline(&mut package, &opf, &items, &anchors);
    if book.cover.is_none() {
        // 没写封面时，开头那一节只有一张图的就是它。
        let first = book.sections.iter().flat_map(|part| &part.blocks).next();
        book.cover = first
            .filter(|block| block.kind == Kind::Image)
            .and_then(|block| Some(block.picture.as_ref()?.name.clone()));
    }
    book.finish()
}

/// 把书里的一个文件原样取出来。
pub fn file(path: &Path, name: &str) -> Result<Vec<u8>, String> {
    let file = disk::open(path).map_err(|error| format!("读不出文件（{error}）"))?;
    let mut book = ZipArchive::new(BufReader::new(file))
        .map_err(|error| format!("不是能识别的 EPUB 文件（{error}）"))?;
    let name = find(&book, name).ok_or("书里没有这个文件")?;
    read_entry(&mut book, &name, crate::MAX_FILE_BYTES)
}

/// 照名字找条目。有的书大小写写得不一致。
fn find(book: &ZipArchive<BufReader<DiskFile>>, name: &str) -> Option<String> {
    if book.index_for_name(name).is_some() {
        return Some(name.to_string());
    }
    let mut names = book.file_names().flatten();
    names
        .find(|other| other.eq_ignore_ascii_case(name))
        .map(Cow::into_owned)
}

fn read_entry(
    book: &mut ZipArchive<BufReader<DiskFile>>,
    name: &str,
    limit: u64,
) -> Result<Vec<u8>, String> {
    let entry = book
        .by_name(name)
        .map_err(|error| format!("书里缺少 {name}（{error}）"))?;
    let mut bytes = Vec::new();
    entry
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("读不出 {name}（{error}）"))?;
    if bytes.len() as u64 > limit {
        return Err(format!("{name} 太大"));
    }
    Ok(bytes)
}

impl Package {
    fn text(&mut self, name: &str, limit: u64) -> Result<String, String> {
        let name = find(&self.book, name).ok_or_else(|| format!("书里缺少 {name}"))?;
        let bytes = read_entry(&mut self.book, &name, limit.min(self.left))?;
        self.left -= bytes.len() as u64;
        Ok(xml::decode(&bytes))
    }

    fn xml(&mut self, name: &str) -> Result<String, String> {
        let text = self.text(name, MAX_XML_BYTES)?;
        xml::checked(&text)
    }

    /// 看加密清单：正文加了密的是版权保护，读不了。
    fn check_protection(&mut self) -> Result<(), String> {
        if self
            .book
            .index_for_name("META-INF/encryption.xml")
            .is_none()
        {
            return Ok(());
        }
        let text = self.xml("META-INF/encryption.xml")?;
        for data in xml::parse(&text)?
            .descendants()
            .filter(|node| node.tag_name().name() == "EncryptedData")
        {
            let find = |tag: &str, attribute: &str| {
                let mut nodes = data.descendants();
                let node = nodes.find(|node| node.tag_name().name() == tag);
                node.and_then(|node| node.attribute(attribute))
                    .unwrap_or("")
            };
            if !FONT_MANGLING.contains(&find("EncryptionMethod", "Algorithm")) {
                return Err("这本书有版权保护（DRM），只能用买书的软件打开".into());
            }
            self.mangled.insert(decoded(find("CipherReference", "URI")));
        }
        Ok(())
    }

    /// 能用的字体：没打乱，是 TrueType 或 OpenType，不太大。
    fn usable_font(&mut self, name: &str) -> bool {
        if self.mangled.contains(name) {
            return false;
        }
        let Some(name) = find(&self.book, name) else {
            return false;
        };
        let Ok(mut entry) = self.book.by_name(&name) else {
            return false;
        };
        let mut head = [0; 4];
        entry.size() <= crate::MAX_FONT_BYTES
            && entry.read_exact(&mut head).is_ok()
            && matches!(&head, [0, 1, 0, 0] | b"OTTO" | b"true" | b"ttcf")
    }

    fn measure(&mut self, name: &str) -> Option<(u32, u32)> {
        let name = find(&self.book, name)?;
        let entry = self.book.by_name(&name).ok()?;
        let mut head = Vec::new();
        entry.take(HEAD_BYTES as u64).read_to_end(&mut head).ok()?;
        measure(&head)
    }
}

/// 包文档里列着的文件，按编号。
fn items(opf: &Document, opf_path: &str) -> BTreeMap<String, Item> {
    let nodes = opf
        .descendants()
        .filter(|node| node.tag_name().name() == "item");
    nodes
        .filter_map(|node| {
            let item = Item {
                path: resolve(opf_path, node.attribute("href")?)?,
                media: node.attribute("media-type").unwrap_or("").to_lowercase(),
                properties: node.attribute("properties").unwrap_or("").to_string(),
            };
            Some((node.attribute("id")?.to_string(), item))
        })
        .collect()
}

/// 书里的相对链接换成包里的路径，井号后面的不要。指到网上的没有。
fn resolve(base: &str, link: &str) -> Option<String> {
    let link = link.split('#').next()?;
    if link.is_empty() || link.contains("://") || link.starts_with("data:") {
        return None;
    }
    let link = decoded(link);
    let mut parts = match link.starts_with('/') {
        true => Vec::new(),
        false => base.split('/').collect::<Vec<_>>(),
    };
    parts.pop();
    for part in link.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// 解开 `%E6%BD%AE` 这种写法。
fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut kept = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = bytes.get(at + 1..at + 3).filter(|_| bytes[at] == b'%');
        let byte = hex.and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        kept.push(byte.unwrap_or(bytes[at]));
        at += if byte.is_some() { 3 } else { 1 };
    }
    String::from_utf8(kept).unwrap_or_else(|_| text.to_string())
}

/// 封面图：EPUB 3 在清单里标着，EPUB 2 在 `meta` 里写着编号。
fn cover(opf: &Document, items: &BTreeMap<String, Item>) -> Option<String> {
    let marked = items
        .values()
        .find(|item| item.properties.split(' ').any(|word| word == "cover-image"));
    let named = || {
        let mut nodes = opf.descendants();
        let meta = nodes.find(|node| {
            node.tag_name().name() == "meta" && node.attribute("name") == Some("cover")
        })?;
        items.get(meta.attribute("content")?)
    };
    marked
        .or_else(named)
        .filter(|item| item.media.starts_with("image/"))
        .map(|item| item.path.clone())
}

/// 目录：EPUB 3 的导航文件，没有时用 EPUB 2 的 NCX。都没有时留空，由正文里的标题顶上。
fn outline(
    package: &mut Package,
    opf: &Document,
    items: &BTreeMap<String, Item>,
    anchors: &Anchors,
) -> Vec<Heading> {
    let nav = items
        .values()
        .find(|item| item.properties.split(' ').any(|word| word == "nav"));
    let ncx = || {
        let mut nodes = opf.descendants();
        let spine = nodes.find(|node| node.tag_name().name() == "spine");
        let named = spine.and_then(|spine| items.get(spine.attribute("toc")?));
        named.or_else(|| {
            items
                .values()
                .find(|item| item.media == "application/x-dtbncx+xml")
        })
    };
    for (item, is_nav) in [(nav, true), (ncx(), false)] {
        let Some(item) = item else { continue };
        let listed = package.xml(&item.path).and_then(|text| {
            let document = xml::parse(&text)?;
            let mut all = Vec::new();
            if is_nav {
                nav_list(&document, &item.path, anchors, &mut all);
            } else {
                ncx_points(&document, &item.path, anchors, &mut all);
            }
            Ok(all)
        });
        match listed {
            Ok(listed) if !listed.is_empty() => return listed,
            Ok(_) => {}
            Err(error) => eprintln!("table of contents skipped: {error}"),
        }
    }
    Vec::new()
}

/// 链接指着书里哪儿：先照锚点找，找不到时是那个文件的开头。
fn place(base: &str, link: &str, anchors: &Anchors) -> Option<crate::text::Place> {
    let path = resolve(base, link).unwrap_or_else(|| base.to_string());
    let anchor = link.split_once('#').map(|(_, anchor)| decoded(anchor));
    let exact = anchor.and_then(|anchor| anchors.get(&format!("{path}#{anchor}")));
    exact.or_else(|| anchors.get(&path)).copied()
}

fn nav_list(document: &Document, base: &str, anchors: &Anchors, all: &mut Vec<Heading>) {
    let navs = || {
        document
            .descendants()
            .filter(|node| node.tag_name().name() == "nav")
    };
    let kind = |node: &Node| {
        let mut attributes = node.attributes();
        attributes.any(|attribute| attribute.name() == "type" && attribute.value() == "toc")
    };
    let Some(nav) = navs().find(kind).or_else(|| navs().next()) else {
        return;
    };
    for link in nav
        .descendants()
        .filter(|node| node.tag_name().name() == "a")
    {
        let level = link
            .ancestors()
            .filter(|node| node.tag_name().name() == "ol")
            .count();
        let place = link
            .attribute("href")
            .and_then(|href| place(base, href, anchors));
        all.extend(place.map(|place| Heading {
            title: text_of(&link),
            level: level.clamp(1, 9) as u8,
            place,
        }));
    }
}

fn ncx_points(document: &Document, base: &str, anchors: &Anchors, all: &mut Vec<Heading>) {
    let points = document
        .descendants()
        .filter(|node| node.tag_name().name() == "navPoint");
    for point in points {
        let child = |name: &str| point.children().find(|node| node.tag_name().name() == name);
        let link = child("content").and_then(|node| node.attribute("src"));
        let level = point
            .ancestors()
            .filter(|node| node.tag_name().name() == "navPoint");
        let place = link.and_then(|link| place(base, link, anchors));
        all.extend(place.map(|place| {
            Heading {
                title: child("navLabel")
                    .map(|label| text_of(&label))
                    .unwrap_or_default(),
                level: level.count().clamp(1, 9) as u8,
                place,
            }
        }));
    }
}

/// 从包文档的 `metadata` 取资料。系列先认 EPUB 3 的 `belongs-to-collection`，再认 calibre 的写法。
fn info(opf: &Document) -> Info {
    let mut nodes = opf.descendants();
    let Some(metadata) = nodes.find(|node| node.tag_name().name() == "metadata") else {
        return Info::default();
    };
    let all = |name: &'static str| {
        metadata
            .descendants()
            .filter(move |node| node.tag_name().name() == name)
            .map(|node| (node, text_of(&node)))
            .filter(|(_, text)| !text.is_empty())
    };
    let first = |name| all(name).next().map(|(_, text)| text).unwrap_or_default();
    let property = |name: &str| {
        all("meta")
            .find(|(node, _)| node.attribute("property") == Some(name))
            .map(|(_, text)| text)
    };
    let named = |name: &str| {
        let mut nodes = metadata.descendants();
        let node = nodes.find(|node| node.attribute("name") == Some(name));
        node.and_then(|node| node.attribute("content"))
            .map(str::to_string)
    };
    // 译者、编者写着别的角色，不算作者；没写角色的都算。
    let role = |node: &Node| {
        let mut attributes = node.attributes();
        let own = attributes.find(|attribute| attribute.name() == "role");
        let own = own.map(|attribute| attribute.value().to_string());
        own.or_else(|| {
            let id = format!("#{}", node.attribute("id")?);
            let mut metas = all("meta");
            let refined = metas.find(|(meta, _)| {
                meta.attribute("refines") == Some(&id) && meta.attribute("property") == Some("role")
            });
            refined.map(|(_, text)| text)
        })
    };
    let creators = all("creator").collect::<Vec<_>>();
    let writers = creators
        .iter()
        .filter(|(node, _)| role(node).is_none_or(|role| role == "aut"))
        .map(|(_, text)| text.clone())
        .collect::<Vec<_>>();
    let authors = match writers.is_empty() {
        true => creators.into_iter().map(|(_, text)| text).collect(),
        false => writers,
    };
    let volume = property("group-position").or_else(|| named("calibre:series_index"));
    Info {
        title: first("title"),
        author: authors.join("、"),
        publisher: first("publisher"),
        language: first("language"),
        isbn: all("identifier")
            .find_map(|(_, text)| isbn(&text))
            .unwrap_or_default(),
        series: property("belongs-to-collection")
            .or_else(|| named("calibre:series"))
            .unwrap_or_default(),
        volume: volume.and_then(|text| text.trim().parse().ok()),
        published: first("date"),
        description: first("description"),
    }
}
