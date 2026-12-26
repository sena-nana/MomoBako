//! 把包里有什么变成素材的元数据。

use std::collections::BTreeMap;

use momobako_mutsuki_plugin_sdk::candidates::{put_list, put_number, put_text};
use serde_json::{json, Map, Value};

use crate::container::{Container, Entry};
use crate::names::{extension, file_name, stem, system_file};
use crate::volumes::natural_order;

/// 能进拼图的图片。
const IMAGES: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "avif", "bmp"];
/// 拼图用几张。
const COLLAGE: usize = 4;
/// 装箱单写几行。
const PACKING_LINES: usize = 5;

/// 包里的东西怎么说：类型、量词加名字、扩展名。
const KINDS: &[(&str, &str, &[&str])] = &[
    (
        "图片",
        "张图",
        &[
            "jpg", "jpeg", "png", "webp", "gif", "avif", "bmp", "heic", "heif", "tif", "tiff",
            "psd", "svg", "tga", "exr", "hdr", "dds",
        ],
    ),
    (
        "3D 模型",
        "个模型",
        &[
            "glb", "gltf", "obj", "fbx", "stl", "3mf", "ply", "dae", "usd", "usda", "usdc", "usdz",
            "blend", "c4d", "max", "ma", "mb", "step", "stp", "vrm",
        ],
    ),
    (
        "视频",
        "段视频",
        &[
            "mp4", "mkv", "mov", "avi", "webm", "wmv", "flv", "ts", "m2ts", "m4v",
        ],
    ),
    (
        "音频",
        "段音频",
        &[
            "mp3", "flac", "wav", "m4a", "aac", "ogg", "opus", "ape", "wma", "aiff",
        ],
    ),
    ("字体", "款字体", &["ttf", "otf", "ttc", "woff", "woff2"]),
    (
        "书和文档",
        "份文档",
        &[
            "pdf", "epub", "mobi", "azw3", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md",
        ],
    ),
    (
        "压缩包",
        "个压缩包",
        &["zip", "7z", "rar", "tar", "gz", "bz2", "xz", "zst", "iso"],
    ),
    (
        "程序",
        "个程序",
        &["exe", "msi", "apk", "dmg", "app", "jar"],
    ),
];

/// 用户点「读取」时交回的候选，字段和清单 `contributes.parser.outputs` 一致。
///
/// 主条目：优先最外层的说明文件（readme、index），只有一个文件时就是它。
/// 封面：名字带 cover 或 folder 的图片优先，否则是按自然顺序的第一张图。都只找最小的一个，不把几十万个名字排一遍。
pub fn candidates(container: &Container) -> Map<String, Value> {
    let files = files(container);
    let mut fields = Map::new();
    put_text(&mut fields, "archiveFormat", &container.format());
    put_number(&mut fields, "entryCount", Some(files.len() as u64));
    let total = files.iter().fold(0_u64, |sum, file| {
        sum.saturating_add(file.size.unwrap_or(0))
    });
    put_number(&mut fields, "totalExpandedSize", Some(total));
    let depth = |name: &str| name.matches('/').count();
    let by_place = |left: &&&Entry, right: &&&Entry| {
        depth(&left.path)
            .cmp(&depth(&right.path))
            .then_with(|| natural_order(&left.path, &right.path))
    };
    let main = match &files[..] {
        [only] => Some(only),
        _ => files
            .iter()
            .filter(|file| ["readme", "index"].contains(&&*stem(&file.path)))
            .min_by(by_place),
    };
    if let Some(main) = main {
        put_path(&mut fields, "mainEntry", &main.path);
    }
    let cover = images(&files)
        .filter(|file| {
            ["cover", "folder"]
                .iter()
                .any(|word| stem(&file.path).contains(word))
        })
        .min_by(by_place)
        .or_else(|| images(&files).min_by(|left, right| natural_order(&left.path, &right.path)));
    if let Some(cover) = cover {
        put_path(&mut fields, "coverCandidate", &cover.path);
    }
    let mut extensions = files
        .iter()
        .map(|file| extension(&file.path))
        .collect::<Vec<_>>();
    extensions.sort();
    put_list(&mut fields, "containsExtensions", extensions);
    fields
}

/// 同步时填的字段：候选那几个，加上有没有密码、各有几个什么、拼图用哪几张、装箱单。
pub fn defaults(container: &Container) -> Map<String, Value> {
    let files = files(container);
    let mut fields = candidates(container);
    fields.insert("hasPassword".into(), json!(container.encrypted()));

    let mut counts = BTreeMap::<usize, usize>::new();
    for file in &files {
        let extension = extension(&file.path);
        let kind = KINDS
            .iter()
            .position(|(_, _, known)| known.contains(&&*extension));
        *counts.entry(kind.unwrap_or(KINDS.len())).or_default() += 1;
    }
    let named = |kind: usize| {
        KINDS
            .get(kind)
            .map_or(("其他", "个别的"), |(kind, unit, _)| (kind, unit))
    };
    put_list(
        &mut fields,
        "contentKinds",
        counts.keys().map(|kind| named(*kind).0.to_string()),
    );
    let counted = counts
        .iter()
        .map(|(kind, count)| format!("{count} {}", named(*kind).1));
    put_list(&mut fields, "contents", counted);

    // 有加密的取不出图，不拼。
    if !container.encrypted() {
        put_list(&mut fields, "previewEntries", collage(&files));
    }
    let (names, details) = packing_list(&files)
        .into_iter()
        .unzip::<_, _, Vec<_>, Vec<_>>();
    if !names.is_empty() {
        // 两个列表一一对应，`put_list` 会去掉重复的，不能用。
        fields.insert("packingNames".into(), json!(names));
        fields.insert("packingDetails".into(), json!(details));
    }
    fields
}

/// 要密码、连文件名也看不到的包，只说得出格式和有密码。
pub fn locked(format: &str) -> Map<String, Value> {
    let mut fields = Map::new();
    put_text(&mut fields, "archiveFormat", format);
    fields.insert("hasPassword".into(), json!(true));
    fields
}

fn files(container: &Container) -> Vec<&Entry> {
    let entries = container.entries.iter();
    entries
        .filter(|entry| !entry.directory && !entry.path.is_empty() && !system_file(&entry.path))
        .collect()
}

fn images<'a, 'b>(files: &'b [&'a Entry]) -> impl Iterator<Item = &'b &'a Entry> {
    files
        .iter()
        .filter(|file| IMAGES.contains(&&*extension(&file.path)))
}

/// 拼图用的几张：封面在最前，其余从全部图片里均匀地挑，比开头连着的几张更能看出包里有什么。
fn collage(files: &[&Entry]) -> Vec<String> {
    let mut paths = images(files)
        .map(|file| file.path.as_str())
        .collect::<Vec<_>>();
    paths.sort_by(|left, right| natural_order(left, right));
    let cover = paths.iter().position(|path| {
        let stem = stem(path);
        stem.contains("cover") || stem.contains("folder")
    });
    let cover = paths.get(cover.unwrap_or(0)).copied();
    let step = (paths.len() / COLLAGE).max(1);
    let spread = paths
        .iter()
        .step_by(step)
        .copied()
        .filter(|path| Some(*path) != cover);
    cover
        .into_iter()
        .chain(spread)
        .take(COLLAGE)
        .filter(|path| !path.contains(char::REPLACEMENT_CHARACTER))
        .map(str::to_string)
        .collect()
}

/// 最外层有哪几样：文件夹写有几个文件，文件写多大。全都装在一个文件夹里时看它里面。
fn packing_list(files: &[&Entry]) -> Vec<(String, String)> {
    let mut inside = 0;
    if let Some(first) = files.first() {
        while let Some(end) = first.path[inside..].find('/') {
            let prefix = &first.path[..inside + end + 1];
            if !files.iter().all(|file| file.path.starts_with(prefix)) {
                break;
            }
            inside += end + 1;
        }
    }
    let mut top = BTreeMap::<&str, (bool, u64)>::new();
    for file in files {
        match file.path[inside..].split_once('/') {
            Some((folder, _)) => top.entry(folder).or_insert((true, 0)).1 += 1,
            None => {
                top.insert(&file.path[inside..], (false, file.size.unwrap_or(0)));
            }
        }
    }
    let mut top = top.into_iter().collect::<Vec<_>>();
    top.sort_by(|(left, (left_folder, _)), (right, (right_folder, _))| {
        right_folder
            .cmp(left_folder)
            .then_with(|| natural_order(left, right))
    });
    top.into_iter()
        .take(PACKING_LINES)
        .map(|(name, (folder, count))| {
            let detail = match (folder, count) {
                (true, count) => format!("{count} 个"),
                (false, 0) => String::new(),
                (false, size) => size_text(size),
            };
            (file_name(name).to_string(), detail)
        })
        .collect()
}

fn size_text(size: u64) -> String {
    let mut value = size as f64;
    let mut unit = "B";
    for next in ["KB", "MB", "GB", "TB"] {
        if value < 1024.0 {
            break;
        }
        (value, unit) = (value / 1024.0, next);
    }
    if value >= 10.0 || unit == "B" {
        format!("{value:.0} {unit}")
    } else {
        format!("{value:.1} {unit}")
    }
}

/// 写包里的一个路径，一个字也不改。认不出原文的不写。
fn put_path(fields: &mut Map<String, Value>, key: &str, name: &str) {
    if !name.contains(char::REPLACEMENT_CHARACTER) {
        fields.insert(key.to_string(), Value::from(name));
    }
}
