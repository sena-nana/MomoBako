//! XMP 说明：Adobe 的软件把尺寸、字体、链接和小图写成 XML 放在文件里。

use std::path::Path;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use roxmltree::{Document as Xml, Node};

use crate::document::Font;
use crate::links::Wanted;
use crate::{fonts, scan};

const START: &[u8] = b"<x:xmpmeta";
const END: &[u8] = b"</x:xmpmeta>";
/// 一份说明最多这么大，InDesign 会把每页的小图都放进去。
const MAX_PACKET: u64 = 32 * 1024 * 1024;

/// 说明里用得着的东西。
#[derive(Debug, Default)]
pub struct Xmp {
    /// 小图（JPEG），InDesign 是一页一张。
    pub pictures: Vec<Vec<u8>>,
    pub fonts: Vec<Font>,
    pub links: Vec<Wanted>,
}

/// 文件里小图最多的那份说明；嵌进来的图也可能带着自己的说明。
pub fn find(path: &Path) -> Result<Xmp, String> {
    let mut best = Xmp::default();
    for at in scan::find(path, START)?.into_iter().take(32) {
        let bytes = scan::read(path, at, MAX_PACKET)?;
        let Some(end) = memchr::memmem::find(&bytes, END) else {
            continue;
        };
        match read(&bytes[..end + END.len()]) {
            Ok(found) => {
                let score = |xmp: &Xmp| (xmp.pictures.len(), xmp.fonts.len() + xmp.links.len());
                if score(&found) > score(&best) {
                    best = found;
                }
            }
            Err(error) => eprintln!("design XMP skipped: {error}"),
        }
    }
    Ok(best)
}

fn read(bytes: &[u8]) -> Result<Xmp, String> {
    let text = String::from_utf8_lossy(bytes);
    let xml = Xml::parse(&text).map_err(|error| error.to_string())?;
    let mut found = Xmp::default();
    for node in xml.descendants().filter(Node::is_element) {
        match node.tag_name().name() {
            "image" => {
                let packed = node.text().unwrap_or_default();
                let packed = packed.bytes().filter(|byte| !byte.is_ascii_whitespace());
                match STANDARD.decode(packed.collect::<Vec<_>>()) {
                    Ok(bytes) if bytes.starts_with(&[0xff, 0xd8]) => found.pictures.push(bytes),
                    Ok(_) => {}
                    Err(error) => eprintln!("design XMP thumbnail skipped: {error}"),
                }
            }
            "filePath" => {
                let path = node.text().unwrap_or_default().trim();
                if !path.is_empty() {
                    found.links.push(Wanted::new(path));
                }
            }
            _ => {}
        }
        // 字体的几项可以写成属性，也可以写成下一层。
        let field = |name: &str| {
            let attribute = node.attributes().find(|given| given.name() == name);
            let child = node.children().find(|child| child.has_tag_name_local(name));
            let text = attribute.map(|given| given.value());
            text.or_else(|| child?.text()).unwrap_or_default().trim()
        };
        let name = field("fontName");
        if !name.is_empty() {
            let font = fonts::with_family(name, field("fontFamily"), field("fontFace"));
            found.fonts.extend(font);
        }
    }
    Ok(found)
}

trait LocalName {
    fn has_tag_name_local(&self, name: &str) -> bool;
}

impl LocalName for Node<'_, '_> {
    /// 只比名字，不管前缀。
    fn has_tag_name_local(&self, name: &str) -> bool {
        self.is_element() && self.tag_name().name() == name
    }
}
