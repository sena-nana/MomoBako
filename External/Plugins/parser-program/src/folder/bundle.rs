//! macOS 的 `.app`：看着是一个程序，其实是一个文件夹。

use super::look::{Listing, Look};
use super::{Found, Kind};
use crate::facts::{Facts, ANY, ARM64, BITS_64, MACOS, PORTABLE};
use crate::source::{u32_be, u32_le, Source};

/// `Info.plist` 里的一项文字。二进制写法的读不了，当作没写。
fn property(text: &str, wanted: &str) -> Option<String> {
    // 只要文件头的 DOCTYPE。自己定义实体的能让几百 KB 展开成几百 GB。
    if text.contains("<!ENTITY") {
        eprintln!("app bundle property list skipped: it declares entities");
        return None;
    }
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..roxmltree::ParsingOptions::default()
    };
    let document = roxmltree::Document::parse_with_options(text, options).ok()?;
    let mut nodes = document.descendants().filter(roxmltree::Node::is_element);
    nodes.find(|node| node.tag_name().name() == "key" && node.text() == Some(wanted))?;
    let value = nodes.next()?.text()?.trim().to_string();
    (!value.is_empty() && !value.starts_with("$(")).then_some(value)
}

pub fn detect(look: &Look, list: &Listing) -> Option<Found> {
    if !look.name().to_lowercase().ends_with(".app") || list.folder("Contents").is_none() {
        return None;
    }
    let info = look.text("Contents/Info.plist")?;
    let folder = look.folder("Contents/MacOS")?;
    let list = look.list(&folder)?;
    let named = property(&info, "CFBundleExecutable");
    let named = named.and_then(|name| list.file(&name).map(String::from));
    let program = named.or_else(|| list.files.first().cloned())?;
    let has = |path: &str| look.file(path).is_some() || look.folder(path).is_some();
    let engine = if has("Contents/Resources/Data/globalgamemanagers")
        || has("Contents/Resources/Data/data.unity3d")
    {
        Some("Unity")
    } else if has("Contents/Resources/autorun/renpy") {
        Some("Ren'Py")
    } else if has("Contents/Resources/game.ios") {
        Some("GameMaker")
    } else if has("Contents/Resources/app.nw/js/rmmz_core.js") {
        Some("RPG Maker MZ")
    } else {
        None
    };
    let kind = if engine.is_some() {
        Kind::Game
    } else {
        Kind::Software
    };
    Some(Found::new(
        kind,
        super::look::join(&folder, &program),
        engine,
    ))
}

/// 主文件在 `Contents/MacOS` 里时是 `.app` 的资料。
pub fn facts(look: &Look, lead: &str) -> Facts {
    let info = look.text("Contents/Info.plist").unwrap_or_default();
    let get = |name| property(&info, name);
    let least = get("LSMinimumSystemVersion");
    Facts {
        title: get("CFBundleDisplayName").or_else(|| get("CFBundleName")),
        version: get("CFBundleShortVersionString").or_else(|| get("CFBundleVersion")),
        platform: Some(MACOS),
        architecture: architecture(look, lead),
        installer: Some(PORTABLE),
        requirement: least.map(|version| format!("macOS {version} 或更高")),
        ..Facts::default()
    }
}

/// 图标文件。
pub fn icon(look: &Look) -> Option<image::RgbaImage> {
    let info = look.text("Contents/Info.plist")?;
    let name = property(&info, "CFBundleIconFile")?;
    let name = name.strip_suffix(".icns").unwrap_or(&name);
    let file = look.file(&format!("Contents/Resources/{name}.icns"))?;
    crate::picture::from_file(&look.path(&file))
}

pub fn is_inside(lead: &str) -> bool {
    lead.starts_with("Contents/")
}

fn architecture(look: &Look, lead: &str) -> Option<&'static str> {
    const INTEL: u32 = 0x0100_0007;
    const APPLE: u32 = 0x0100_000C;
    let head = Source::open(&look.path(lead))
        .and_then(|source| source.read_some(0, 8))
        .ok()?;
    if u32_be(&head, 0) == Some(0xCAFE_BABE) {
        return Some(ANY);
    }
    match (u32_le(&head, 0)?, u32_le(&head, 4)?) {
        (0xFEED_FACF, INTEL) => Some(BITS_64),
        (0xFEED_FACF, APPLE) => Some(ARM64),
        _ => None,
    }
}
