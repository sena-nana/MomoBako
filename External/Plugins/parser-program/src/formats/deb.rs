//! DEB：一个 `ar` 包，里面 `control.tar` 写着资料，`data.tar` 是要装的文件。

use std::collections::BTreeMap;
use std::io::{BufReader, Read};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::facts::{Facts, ANY, ARM, ARM64, BITS_32, BITS_64, LINUX};
use crate::source::{read_capped, xz, Source};

const MAX_CONTROL: u64 = 1024 * 1024;
const MAX_ICON: u64 = 8 * 1024 * 1024;
/// 找图标最多解开这么多数据、花这么久。
const MAX_SCANNED: u64 = 512 * 1024 * 1024;
const SCAN_TIME: Duration = Duration::from_secs(8);
const MAX_FILES: usize = 100_000;

/// 按扩展名解压。
fn unpacked<'a>(name: &str, reader: impl Read + 'a) -> Result<Box<dyn Read + 'a>, String> {
    let extension = name.rsplit('.').next().unwrap_or_default();
    Ok(match extension {
        "tar" => Box::new(reader),
        "gz" => Box::new(flate2::read::GzDecoder::new(reader)),
        "xz" => Box::new(xz(reader, true)?),
        "zst" => {
            let mut decoder =
                zstd::Decoder::new(reader).map_err(|error| format!("解不开（{error}）"))?;
            // 窗口太大的不解：窗口多大就要占多少内存。
            let limit = decoder.window_log_max(27);
            limit.map_err(|error| format!("解不开（{error}）"))?;
            Box::new(decoder)
        }
        _ => return Err(format!("里面的 {extension} 解不开")),
    })
}

/// 包里开头是 `prefix` 的那一份：名字、位置和大小。
fn member(source: &Source, prefix: &str) -> Result<(String, u64, u64), String> {
    if source.read_some(0, 8)? != b"!<arch>\n" {
        return Err("不是完整的安装包".into());
    }
    let mut at = 8;
    for _ in 0..16 {
        let head = source.read(at, 60)?;
        let field = |range: std::ops::Range<usize>| {
            String::from_utf8_lossy(&head[range])
                .trim()
                .trim_end_matches('/')
                .to_string()
        };
        let name = field(0..16);
        let size: u64 = field(48..58).parse().map_err(|_| "安装包不完整")?;
        if name.starts_with(prefix) {
            return Ok((name, at + 60, size));
        }
        at = (at + 60)
            .checked_add(size.next_multiple_of(2))
            .ok_or("安装包不完整")?;
    }
    Err(format!("安装包里没有 {prefix}"))
}

pub fn read(path: &Path, icon: bool) -> Result<Facts, String> {
    let source = Source::open(path)?;
    let (name, at, size) = member(&source, "control.tar")?;
    let stream = unpacked(&name, source.stream(at)?.take(size))?;
    let mut control = None;
    let mut files = tar::Archive::new(stream.take(MAX_CONTROL * 16));
    let entries = files
        .entries()
        .map_err(|error| format!("安装包不完整（{error}）"))?;
    for entry in entries.take(256) {
        let entry = entry.map_err(|error| format!("安装包不完整（{error}）"))?;
        if entry
            .path()
            .is_ok_and(|path| path.file_name() == Some("control".as_ref()))
        {
            control = Some(crate::text::decode(&read_capped(entry, MAX_CONTROL)?));
            break;
        }
    }
    let control = fields(&control.ok_or("安装包里没有说明")?);
    let get = |key: &str| control.get(key).cloned();
    Ok(Facts {
        title: get("Package"),
        vendor: get("Maintainer").map(|name| person(&name)),
        version: get("Version").map(|version| upstream(&version)),
        platform: Some(LINUX),
        architecture: get("Architecture").and_then(|name| architecture(&name)),
        installer: Some("DEB"),
        homepage: get("Homepage").filter(|url| url.starts_with("http")),
        icon: if icon { find_icon(&source) } else { None },
        ..Facts::default()
    })
}

/// 一行一项，缩进的行接着上一项，只留第一段的头一行。
fn fields(control: &str) -> BTreeMap<String, String> {
    let lines = control.lines().take_while(|line| !line.trim().is_empty());
    let lines = lines.filter(|line| !line.starts_with([' ', '\t']));
    let pairs = lines.filter_map(|line| line.split_once(':'));
    pairs
        .map(|(key, value)| (key.to_string(), value.trim().to_string()))
        .collect()
}

/// 只留名字，不留邮箱。
pub fn person(text: &str) -> String {
    let name = text.split('<').next().unwrap_or_default().trim();
    let name = name.trim_matches('"');
    if name.contains('@') {
        String::new()
    } else {
        name.into()
    }
}

/// 去掉发行版加的纪元和修订号：`1:2.3.4-1ubuntu2` 是 `2.3.4`。
fn upstream(version: &str) -> String {
    let version = version.split_once(':').map_or(version, |(_, rest)| rest);
    let version = version.rsplit_once('-').map_or(version, |(first, _)| first);
    version
        .split(['+', '~'])
        .next()
        .unwrap_or(version)
        .to_string()
}

/// Linux 的包写架构用的名字。
pub fn architecture(name: &str) -> Option<&'static str> {
    Some(match name {
        "amd64" | "x86_64" => BITS_64,
        "i386" | "i486" | "i586" | "i686" => BITS_32,
        "arm64" | "aarch64" => ARM64,
        "armhf" | "armel" | "armv7hl" | "armv7l" => ARM,
        "all" | "noarch" => ANY,
        _ => return None,
    })
}

/// 顺着要装的文件找图标，边解边丢，取 256 见方以内最大的一张。
fn find_icon(source: &Source) -> Option<image::RgbaImage> {
    let deadline = Instant::now() + SCAN_TIME;
    let (name, at, size) = member(source, "data.tar").ok()?;
    let stream = unpacked(&name, source.stream(at).ok()?.take(size)).ok()?;
    let mut files = tar::Archive::new(BufReader::new(stream.take(MAX_SCANNED)));
    let mut best: Option<(u32, Vec<u8>)> = None;
    // 照原样一条条看：超长文件名会整段读进内存，图标用不着那么长的名字。
    for entry in files.entries().ok()?.raw(true).take(MAX_FILES) {
        if Instant::now() > deadline {
            eprintln!("package icon search ran out of time");
            break;
        }
        // 没解完就到上限时这里是错误，已经找到的照用。
        let Ok(entry) = entry else { break };
        let Ok(path) = entry.path().map(|path| path.to_string_lossy().into_owned()) else {
            continue;
        };
        let Some(rank) = icon_rank(&path) else {
            continue;
        };
        if best.as_ref().is_none_or(|(known, _)| rank > *known) {
            if let Ok(bytes) = read_capped(entry, MAX_ICON) {
                best = Some((rank, bytes));
            }
        }
        if rank >= 256 {
            break;
        }
    }
    crate::picture::from_bytes(&best?.1)
}

/// 桌面图标放在固定的地方，路径里写着尺寸。
pub fn icon_rank(path: &str) -> Option<u32> {
    let path = path.trim_start_matches('.').trim_start_matches('/');
    let rest = path.strip_prefix("usr/share/")?;
    if !rest.ends_with(".png") {
        return None;
    }
    if rest.starts_with("pixmaps/") {
        return Some(33);
    }
    let size = rest.strip_prefix("icons/hicolor/")?;
    let (size, place) = size.split_once('/')?;
    let size: u32 = size.split_once('x')?.0.parse().ok()?;
    place.starts_with("apps/").then_some(size.min(256))
}
