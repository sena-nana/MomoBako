//! 压缩包解析器：读压缩包的目录，交回格式、文件数、解压后大小、主条目、封面和扩展名。
//!
//! 不把内容写到磁盘。ZIP、7z、RAR 和 TAR 只读目录；`.tar.gz` 没有目录，要边解压边数，限定用时。

use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;
use std::time::{Duration, Instant};

use flate2::read::MultiGzDecoder;
use momobako_mutsuki_plugin_sdk::{
    candidates::{candidates_batch, put_list, put_number, put_text},
    export_mutsuki_momobako_plugin, PluginCallEnvelope,
};
use serde_json::{Map, Value};

/// 候选的来源名。同一来源再读一次会换掉上一次的候选。
const SOURCE: &str = "压缩包信息";
/// 一批里解压 `.tar.gz` 总共能用的时间。宿主等一次进程调用最多 30 秒，超时会让整批失败。
const INFLATE_BUDGET: Duration = Duration::from_secs(15);
const IMAGES: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "avif", "bmp"];

export_mutsuki_momobako_plugin!(
    "momobako.parser.archive",
    "0.1.0",
    protocols = ["metadata.candidates.batch"],
    requires = [],
    permissions = ["readRepository", "readMetadata", "writeCandidates"],
    handle_call
);

/// 压缩包里的一个文件。
struct Item {
    name: String,
    size: u64,
}

pub fn handle_call(request: PluginCallEnvelope) -> Result<Value, String> {
    let deadline = Instant::now() + INFLATE_BUDGET;
    candidates_batch(request, SOURCE, |path| read_fields(path, deadline))
}

/// 按文件头认格式，扩展名写错也读得出。
fn read_fields(path: &Path, deadline: Instant) -> Result<Map<String, Value>, String> {
    let mut head = Vec::new();
    File::open(path)
        .and_then(|file| file.take(8).read_to_end(&mut head))
        .map_err(|error| format!("读不出文件（{error}）"))?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase());
    let name = name.unwrap_or_default();
    let (format, items) = if head.starts_with(b"PK") {
        ("ZIP", zip_items(path))
    } else if head.starts_with(b"7z\xBC\xAF\x27\x1C") {
        ("7z", seven_items(path))
    } else if head.starts_with(b"Rar!\x1A\x07") {
        ("RAR", rar_items(path))
    } else if head.starts_with(&[0x1F, 0x8B]) {
        if !name.ends_with(".tar.gz") && !name.ends_with(".tgz") {
            // 单个文件的 gzip 没有目录，只报格式。
            let mut fields = Map::new();
            put_text(&mut fields, "archiveFormat", "GZIP");
            return Ok(fields);
        }
        ("TAR.GZ", tgz_items(path, deadline))
    } else if name.ends_with(".tar") {
        ("TAR", tar_items(path))
    } else {
        return Err("不是能识别的压缩包".into());
    };
    let items = items.map_err(|error| format!("读不出{format}目录（{error}）"))?;
    Ok(item_fields(format, &items))
}

fn zip_items(path: &Path) -> Result<Vec<Item>, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut archive =
        zip::ZipArchive::new(BufReader::new(file)).map_err(|error| error.to_string())?;
    let mut items = Vec::new();
    for index in 0..archive.len() {
        let entry = archive
            .by_index_raw(index)
            .map_err(|error| error.to_string())?;
        if !entry.is_dir() {
            items.push(Item {
                name: entry.name().to_string(),
                size: entry.size(),
            });
        }
    }
    Ok(items)
}

fn seven_items(path: &Path) -> Result<Vec<Item>, String> {
    let archive = sevenz_rust2::Archive::open(path).map_err(|error| error.to_string())?;
    let files = archive.files.iter().filter(|file| !file.is_directory());
    Ok(files
        .map(|file| Item {
            name: file.name().to_string(),
            size: file.size(),
        })
        .collect())
}

fn rar_items(path: &Path) -> Result<Vec<Item>, String> {
    let list = unrar::Archive::new(path)
        .open_for_listing()
        .map_err(|error| error.to_string())?;
    let mut items = Vec::new();
    for entry in list {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.is_file() {
            items.push(Item {
                name: entry.filename.to_string_lossy().into_owned(),
                size: entry.unpacked_size,
            });
        }
    }
    // 坏文件也会被库当成空包列出来，不报错。
    if items.is_empty() {
        return Err("没有读到任何文件，可能已损坏".into());
    }
    Ok(items)
}

fn tar_items(path: &Path) -> Result<Vec<Item>, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut archive = tar::Archive::new(BufReader::new(file));
    let entries = archive
        .entries_with_seek()
        .map_err(|error| error.to_string())?;
    collect_tar(entries)
}

fn tgz_items(path: &Path, deadline: Instant) -> Result<Vec<Item>, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let reader = Deadline {
        inner: MultiGzDecoder::new(BufReader::new(file)),
        deadline,
    };
    let mut archive = tar::Archive::new(reader);
    let entries = archive.entries().map_err(|error| error.to_string())?;
    collect_tar(entries)
}

fn collect_tar<R: Read>(entries: tar::Entries<'_, R>) -> Result<Vec<Item>, String> {
    let mut items = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.header().entry_type().is_file() {
            items.push(Item {
                name: String::from_utf8_lossy(&entry.path_bytes()).into_owned(),
                size: entry.size(),
            });
        }
    }
    Ok(items)
}

/// 到点就报错的读取器，免得一个特别大的压缩包拖垮整批。
struct Deadline<R> {
    inner: R,
    deadline: Instant,
}

impl<R: Read> Read for Deadline<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if Instant::now() >= self.deadline {
            return Err(io::Error::other("压缩包太大，没有在限定时间内读完"));
        }
        self.inner.read(buffer)
    }
}

/// 目录里的文件变成字段。系统自动生成的文件不算。
///
/// 主条目：优先最外层的说明文件（readme、index），只有一个文件时就是它。
/// 封面：名字带 cover 或 folder 的图片优先，否则是按自然顺序的第一张图。
fn item_fields(format: &str, items: &[Item]) -> Map<String, Value> {
    let mut names = items
        .iter()
        .map(|item| (item.name.replace('\\', "/"), item.size))
        .filter(|(name, _)| !system_file(name))
        .collect::<Vec<_>>();
    names.sort_by(|(left, _), (right, _)| natural_key(left).cmp(&natural_key(right)));

    let mut fields = Map::new();
    put_text(&mut fields, "archiveFormat", format);
    put_number(&mut fields, "entryCount", Some(names.len() as u64));
    let total = names
        .iter()
        .fold(0_u64, |sum, (_, size)| sum.saturating_add(*size));
    put_number(&mut fields, "totalExpandedSize", Some(total));

    let depth = |name: &str| name.matches('/').count();
    let main = match &names[..] {
        [(only, _)] => Some(only),
        _ => names
            .iter()
            .map(|(name, _)| name)
            .filter(|name| ["readme", "index"].contains(&&*stem(name)))
            .min_by_key(|name| depth(name)),
    };
    if let Some(main) = main {
        put_text(&mut fields, "mainEntry", main);
    }
    let images = || {
        let names = names.iter().map(|(name, _)| name);
        names.filter(|name| IMAGES.contains(&&*extension(name)))
    };
    let cover = images()
        .filter(|name| {
            ["cover", "folder"]
                .iter()
                .any(|word| stem(name).contains(word))
        })
        .min_by_key(|name| depth(name))
        .or_else(|| images().next());
    if let Some(cover) = cover {
        put_text(&mut fields, "coverCandidate", cover);
    }
    let mut extensions = names
        .iter()
        .map(|(name, _)| extension(name))
        .collect::<Vec<_>>();
    extensions.sort();
    put_list(&mut fields, "containsExtensions", extensions);
    fields
}

fn system_file(name: &str) -> bool {
    let file = name.rsplit('/').next().unwrap_or(name);
    name.starts_with("__MACOSX/") || matches!(file, ".DS_Store" | "Thumbs.db" | "desktop.ini")
}

/// 不带目录和扩展名的小写文件名。
fn stem(name: &str) -> String {
    let file = name.rsplit('/').next().unwrap_or(name);
    file.rsplit_once('.')
        .map_or(file, |(stem, _)| stem)
        .to_lowercase()
}

fn extension(name: &str) -> String {
    let file = name.rsplit('/').next().unwrap_or(name);
    match file.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => extension.to_lowercase(),
        _ => String::new(),
    }
}

/// 自然顺序的排序键：数字按大小比，`page2` 排在 `page10` 前面。
fn natural_key(name: &str) -> Vec<(u8, u128, char)> {
    let mut key = Vec::new();
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        let Some(digit) = c.to_digit(10) else {
            key.extend(c.to_lowercase().map(|c| (1, 0, c)));
            continue;
        };
        let mut number = u128::from(digit);
        while let Some(digit) = chars.peek().and_then(|c| c.to_digit(10)) {
            number = number.saturating_mul(10).saturating_add(u128::from(digit));
            chars.next();
        }
        key.push((0, number, '0'));
    }
    key
}

#[cfg(test)]
mod tests;
