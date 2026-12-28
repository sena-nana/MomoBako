//! 安卓安装包：名字、版本、最低系统和图标在二进制清单和资源表里。

use std::path::Path;

use super::arsc::{Choice, Table};
use super::axml::{self, Tag, Value};
use super::msix::{entry, open_zip, Zip};
use super::signature;
use crate::facts::{Facts, ANDROID, ANY, ARM, ARM64, BITS_32, BITS_64};

const MAX_MANIFEST: u64 = 16 * 1024 * 1024;
const MAX_TABLE: u64 = 64 * 1024 * 1024;
const MAX_PICTURE: u64 = 16 * 1024 * 1024;

// 属性在系统里的编号。
const LABEL: u32 = 0x0101_0001;
const ICON: u32 = 0x0101_0002;
const DRAWABLE: u32 = 0x0101_0199;
const MIN_SDK: u32 = 0x0101_020C;
const VERSION_NAME: u32 = 0x0101_021C;

pub fn read(path: &Path, icon: bool) -> Result<Facts, String> {
    let mut zip = open_zip(path)?;
    let manifest =
        entry(&mut zip, "AndroidManifest.xml", MAX_MANIFEST).ok_or("安装包里没有清单")?;
    let tags = axml::tags(&manifest)?;
    let resources = entry(&mut zip, "resources.arsc", MAX_TABLE).unwrap_or_default();
    let table = Table::read(&resources);
    let tag = |name: &str| tags.iter().find(|tag| tag.name == name);
    let root = tag("manifest").ok_or("清单里没有写是什么应用")?;
    let application = tag("application");
    let text = |tag: Option<&Tag>, id, name: &str| match tag?.get(id, name)? {
        Value::Text(text) => Some(text.clone()),
        Value::Reference(id) => label(table.as_ref()?.choices(*id)),
        Value::Number(number) => Some(number.to_string()),
    };
    let package = text(Some(root), 0, "package");
    let least = match tag("uses-sdk").and_then(|tag| tag.get(MIN_SDK, "minSdkVersion")) {
        Some(Value::Number(level)) => release(*level).map(|name| format!("Android {name} 或更高")),
        _ => None,
    };
    let picture = application.and_then(|tag| tag.get(ICON, "icon"));
    let picture = picture.filter(|_| icon).cloned();
    let title = text(application, LABEL, "label");
    let version = text(Some(root), VERSION_NAME, "versionName");
    let signer = signer(&mut zip);
    Ok(Facts {
        title: title.or(package),
        version,
        platform: Some(ANDROID),
        architecture: architecture(&zip),
        installer: Some("APK"),
        requirement: least,
        released: signer.as_ref().and_then(|signature| signature.at.clone()),
        signer: signer.map(|signature| signature.name),
        icon: picture.and_then(|icon| draw(&mut zip, table.as_ref(), icon)),
        ..Facts::default()
    })
}

/// 应用叫什么。同一个应用的各个版本要得到同一个名字，次序固定：没写语言的，中文，英文，别的。
fn label(choices: Vec<Choice>) -> Option<String> {
    let rank = |choice: &Choice| match (choice.language.as_str(), choice.region.as_str()) {
        ("zh", "CN" | "") => 0,
        ("", _) => 1,
        ("zh", _) => 2,
        ("en", _) => 3,
        _ => 4,
    };
    let texts = choices.into_iter().filter_map(|choice| {
        let rank = rank(&choice);
        match choice.value {
            Value::Text(text) if !text.trim().is_empty() => Some((rank, text)),
            _ => None,
        }
    });
    texts.min_by_key(|(rank, _)| *rank).map(|(_, text)| text)
}

/// 装着哪几种机器的本机代码。没有本机代码的哪种都能用。
fn architecture(zip: &Zip) -> Option<&'static str> {
    let names: Vec<_> = zip.file_names().flatten().collect();
    let mut found: Vec<&str> = names
        .iter()
        .filter_map(|name| {
            name.strip_prefix("lib/")?
                .split_once('/')
                .map(|(kind, _)| kind)
        })
        .collect();
    found.sort_unstable();
    found.dedup();
    Some(match found[..] {
        ["arm64-v8a"] => ARM64,
        ["armeabi"] | ["armeabi-v7a"] => ARM,
        ["x86"] => BITS_32,
        ["x86_64"] => BITS_64,
        _ => ANY,
    })
}

fn signer(zip: &mut Zip) -> Option<signature::Signature> {
    let name = zip.file_names().flatten().find(|name| {
        name.starts_with("META-INF/")
            && [".RSA", ".DSA", ".EC"]
                .iter()
                .any(|end| name.ends_with(end))
    })?;
    let name = name.into_owned();
    signature::read(&entry(zip, &name, MAX_MANIFEST)?)
}

/// 图标有好几种密度，取最清楚的点阵图。自适应图标是一份说前景和背景的 XML，画前景那张。
fn draw(zip: &mut Zip, table: Option<&Table>, icon: Value) -> Option<image::RgbaImage> {
    let direct = match icon {
        Value::Text(path) => vec![path],
        Value::Reference(id) => pictures(table?, id),
        Value::Number(_) => return None,
    };
    let raster = |path: &&String| {
        [".png", ".webp", ".jpg"]
            .iter()
            .any(|end| path.ends_with(end))
    };
    if let Some(path) = direct.iter().find(raster) {
        return crate::picture::from_bytes(&entry(zip, path, MAX_PICTURE)?);
    }
    let layers = axml::tags(&entry(zip, direct.first()?, MAX_MANIFEST)?).ok()?;
    let front = layers.iter().find(|tag| tag.name == "foreground")?;
    let Value::Reference(id) = front.get(DRAWABLE, "drawable")? else {
        return None;
    };
    let layers = pictures(table?, *id);
    let path = layers.iter().find(raster)?;
    let picture = crate::picture::from_bytes(&entry(zip, path, MAX_PICTURE)?)?;
    // 前景四周各留了六分之一给系统裁剪。
    let (width, height) = picture.dimensions();
    let (left, top) = (width / 6, height / 6);
    let middle = image::imageops::crop_imm(&picture, left, top, width - left * 2, height - top * 2);
    Some(middle.to_image())
}

/// 一个图片编号对应的各个路径，最清楚的在前。写着 65534 的是「哪种密度都行」，多半是 XML。
fn pictures(table: &Table, id: u32) -> Vec<String> {
    let mut choices = table.choices(id);
    choices.sort_by_key(|choice| std::cmp::Reverse(choice.density));
    let paths = choices.into_iter().filter_map(|choice| match choice.value {
        Value::Text(path) => Some(path),
        _ => None,
    });
    paths.collect()
}

/// 接口级别对应的安卓版本。
fn release(level: u32) -> Option<&'static str> {
    Some(match level {
        14 | 15 => "4.0",
        16 => "4.1",
        17 => "4.2",
        18 => "4.3",
        19 | 20 => "4.4",
        21 => "5.0",
        22 => "5.1",
        23 => "6",
        24 => "7.0",
        25 => "7.1",
        26 => "8.0",
        27 => "8.1",
        28 => "9",
        29 => "10",
        30 => "11",
        31 | 32 => "12",
        33 => "13",
        34 => "14",
        35 => "15",
        36 => "16",
        _ => return None,
    })
}
