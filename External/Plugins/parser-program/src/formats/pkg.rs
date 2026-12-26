//! macOS 的 PKG：外面是 xar，目录是一份压缩的 XML，里面的 `Distribution` 或 `PackageInfo` 写着资料。

use std::path::Path;

use roxmltree::{Document, Node};

use crate::facts::{Facts, ANY, ARM64, BITS_64, MACOS};
use crate::source::{read_capped, u16_be, u64_be, Source};

const MAX_TABLE: u64 = 32 * 1024 * 1024;
const MAX_TEXT: u64 = 8 * 1024 * 1024;

fn child<'a>(node: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    node.children().find(|node| node.tag_name().name() == name)
}

fn stated<'a>(node: Node<'a, 'a>, name: &str) -> Option<&'a str> {
    child(node, name)?.text().map(str::trim)
}

/// 目录里叫 `name` 的那个文件的内容。
fn file(source: &Source, table: &Document, heap: u64, name: &str) -> Option<String> {
    let found = table
        .descendants()
        .find(|node| node.tag_name().name() == "file" && stated(*node, "name") == Some(name))?;
    let data = child(found, "data")?;
    let number = |name| stated(data, name)?.parse::<u64>().ok();
    let len = number("length")?.min(MAX_TEXT) as usize;
    let stored = source
        .read(heap.checked_add(number("offset")?)?, len)
        .ok()?;
    let style = child(data, "encoding").and_then(|node| node.attribute("style"));
    let plain = match style {
        Some("application/x-gzip") => {
            read_capped(flate2::read::ZlibDecoder::new(&stored[..]), MAX_TEXT).ok()?
        }
        _ => stored,
    };
    Some(crate::text::decode(&plain))
}

pub fn read(path: &Path) -> Result<Facts, String> {
    let bad = || "不是完整的安装包".to_string();
    let source = Source::open(path)?;
    let head = source.read_some(0, 28)?;
    if !head.starts_with(b"xar!") {
        return Err(bad());
    }
    let start = u64::from(u16_be(&head, 4).ok_or_else(bad)?);
    let size = u64_be(&head, 8)
        .filter(|size| *size <= MAX_TABLE)
        .ok_or_else(bad)?;
    let stored = source.read(start, size as usize)?;
    let table = read_capped(flate2::read::ZlibDecoder::new(&stored[..]), MAX_TABLE)?;
    let table = crate::text::decode(&table);
    let parse = |text| Document::parse(text).map_err(|error| format!("目录读不懂（{error}）"));
    let table = parse(&table)?;
    let mut facts = Facts {
        platform: Some(MACOS),
        installer: Some("PKG"),
        ..Facts::default()
    };
    let text = |name| file(&source, &table, start + size, name);
    if let Some(text) = text("Distribution") {
        distribution(parse(&text)?.root_element(), &mut facts);
    } else if let Some(text) = text("PackageInfo") {
        let info = parse(&text)?;
        facts.version = info.root_element().attribute("version").map(String::from);
    }
    Ok(facts)
}

fn distribution(root: Node, facts: &mut Facts) {
    let named = |name: &'static str| {
        let nodes = root.descendants();
        nodes.filter(move |node| node.tag_name().name() == name)
    };
    // 名字可能只写了要去翻译表里查的编号，全是大写加下划线，那种用文件名。
    let title = named("title").find_map(|node| node.text().map(str::trim));
    let coded = |title: &str| {
        title.chars().all(|c| c.is_ascii_uppercase() || c == '_') && title.contains('_')
            || title == "SU_TITLE"
    };
    facts.title = title
        .filter(|title| !title.is_empty() && !coded(title))
        .map(String::from);
    let version = |name| named(name).find_map(|node| node.attribute("version"));
    let version = version("product").or_else(|| version("pkg-ref"));
    facts.version = version.filter(|version| *version != "0").map(String::from);
    let least = named("os-version").find_map(|node| node.attribute("min"));
    facts.requirement = least.map(|version| format!("macOS {version} 或更高"));
    let hosts = named("options").find_map(|node| node.attribute("hostArchitectures"));
    facts.architecture =
        hosts.and_then(
            |hosts| match (hosts.contains("arm64"), hosts.contains("x86_64")) {
                (true, true) => Some(ANY),
                (true, false) => Some(ARM64),
                (false, true) => Some(BITS_64),
                _ => None,
            },
        );
}
