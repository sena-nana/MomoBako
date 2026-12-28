//! MSIX 和 APPX：ZIP 里的 `AppxManifest.xml` 写着名字、版本、架构和图标。

use std::borrow::Cow;
use std::path::Path;

use momobako_mutsuki_plugin_sdk::disk::{self, DiskFile};
use roxmltree::{Document, Node};
use zip::ZipArchive;

use super::signature;
use crate::facts::{Facts, ANY, ARM, ARM64, BITS_32, BITS_64, WINDOWS};
use crate::source::{read_capped, Source};

const MAX_MANIFEST: u64 = 4 * 1024 * 1024;
const MAX_PICTURE: u64 = 16 * 1024 * 1024;
/// 目录太大的 ZIP 光读目录就要占很多内存。
const MAX_ENTRIES: usize = 300_000;

pub type Zip = ZipArchive<DiskFile>;

pub fn open_zip(path: &Path) -> Result<Zip, String> {
    Source::open(path)?;
    let file =
        disk::open(path).map_err(|error| format!("{}（{error}）", crate::source::UNREADABLE))?;
    let zip = ZipArchive::new(file).map_err(|error| format!("不是完整的安装包（{error}）"))?;
    if zip.len() > MAX_ENTRIES {
        return Err("里面的文件太多".into());
    }
    Ok(zip)
}

/// 包里的一个文件，超过 `most` 的不要。
pub fn entry(zip: &mut Zip, name: &str, most: u64) -> Option<Vec<u8>> {
    let file = zip.by_name(name).ok()?;
    match read_capped(file, most) {
        Ok(bytes) => Some(bytes),
        Err(error) => {
            eprintln!("package entry not read: {error}");
            None
        }
    }
}

fn named<'a>(node: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    node.descendants()
        .find(|node| node.tag_name().name() == name)
}

/// 写着 `ms-resource:` 的要去另一份资源表查，那份表的格式没有公开，当作没写。
fn stated(node: Option<Node>) -> Option<String> {
    let text = node?.text()?.trim();
    (!text.is_empty() && !text.starts_with("ms-resource")).then(|| text.to_string())
}

pub fn read(path: &Path, icon: bool) -> Result<Facts, String> {
    let mut zip = open_zip(path)?;
    let manifest = ["AppxManifest.xml", "AppxMetadata/AppxBundleManifest.xml"];
    let manifest = manifest
        .into_iter()
        .find_map(|name| entry(&mut zip, name, MAX_MANIFEST));
    let manifest = crate::text::decode(&manifest.ok_or("安装包里没有清单")?);
    let document = Document::parse(&manifest).map_err(|error| format!("清单读不懂（{error}）"))?;
    let root = document.root_element();
    let identity = named(root, "Identity").ok_or("清单里没有写是什么软件")?;
    let properties = named(root, "Properties");
    let property = |name| properties.and_then(|node| named(node, name));
    let least = named(root, "TargetDeviceFamily").and_then(|node| node.attribute("MinVersion"));
    let logo = named(root, "VisualElements")
        .and_then(|node| node.attribute("Square150x150Logo"))
        .map(String::from)
        .or_else(|| stated(property("Logo")));
    let signed = entry(&mut zip, "AppxSignature.p7x", MAX_MANIFEST);
    // 前四个字节是微软自己加的记号。
    let signature = signed.and_then(|bytes| signature::read(bytes.get(4..)?));
    let publisher = || publisher(identity.attribute("Publisher")?);
    Ok(Facts {
        title: stated(property("DisplayName")).or_else(|| {
            // 包名写成 `公司.软件`，后一段当名字。
            let name = identity.attribute("Name")?;
            name.rsplit('.').next().map(String::from)
        }),
        vendor: stated(property("PublisherDisplayName")).or_else(publisher),
        version: identity.attribute("Version").map(String::from),
        platform: Some(WINDOWS),
        architecture: match identity.attribute("ProcessorArchitecture") {
            Some("x64") => Some(BITS_64),
            Some("x86") => Some(BITS_32),
            Some("arm64") => Some(ARM64),
            Some("arm") => Some(ARM),
            Some("neutral") => Some(ANY),
            _ => None,
        },
        installer: Some("MSIX"),
        requirement: least.and_then(requirement),
        released: signature
            .as_ref()
            .and_then(|signature| signature.at.clone()),
        signer: signature.map(|signature| signature.name),
        icon: logo
            .filter(|_| icon)
            .and_then(|logo| picture(&mut zip, &logo)),
        ..Facts::default()
    })
}

/// 发布者写成证书的主体：`CN=名字, O=公司`。
fn publisher(text: &str) -> Option<String> {
    let mut parts = text
        .split(',')
        .filter_map(|part| part.trim().split_once('='));
    let (_, name) = parts.find(|(key, _)| *key == "CN")?;
    // 商店发的证书主体是一串编号。
    let coded = name.len() == 36 && name.matches('-').count() == 4;
    (!coded).then(|| name.trim_matches('"').to_string())
}

fn requirement(least: &str) -> Option<String> {
    let build: u32 = least.split('.').nth(2)?.parse().ok()?;
    if build >= 22_000 {
        return Some("Windows 11 或更高".into());
    }
    let releases = [
        (19_041, "2004"),
        (18_362, "1903"),
        (17_763, "1809"),
        (17_134, "1803"),
        (16_299, "1709"),
        (15_063, "1703"),
        (14_393, "1607"),
    ];
    let release = releases.iter().find(|(first, _)| build >= *first);
    Some(match release {
        Some((_, name)) => format!("Windows 10 {name} 或更高"),
        None => "Windows 10 或更高".into(),
    })
}

/// 清单里写 `Assets\Logo.png`，包里放的是 `Assets/Logo.scale-200.png` 几张，取最大的。
fn picture(zip: &mut Zip, logo: &str) -> Option<image::RgbaImage> {
    let logo = logo.replace('\\', "/").to_ascii_lowercase();
    let (stem, extension) = logo.rsplit_once('.')?;
    let names: Vec<String> = zip
        .file_names()
        .flatten()
        .filter(|name| {
            let name = name.to_ascii_lowercase();
            let rest = name
                .strip_prefix(stem)
                .and_then(|rest| rest.strip_suffix(extension));
            rest.is_some_and(|rest| rest.starts_with('.') && !rest.contains("contrast"))
        })
        .map(Cow::into_owned)
        .collect();
    let sized = names.into_iter().filter_map(|name| {
        let size = zip.by_name(&name).ok()?.size();
        (size <= MAX_PICTURE).then_some((size, name))
    });
    let (_, name) = sized.max()?;
    crate::picture::from_bytes(&entry(zip, &name, MAX_PICTURE)?)
}
