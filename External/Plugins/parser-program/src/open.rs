//! 打开一件时交回的内容：图片、封面、说明、文档、能启动的、存档、签名、语言和最近的提交。
//!
//! 只列出文件在哪，内容由宿主自己读。

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{json, Map, Value};

use crate::folder::look::{extension, join, stem, Listing, Look};
use crate::folder::{classify, programs, Found, Kind};
use crate::formats;
use crate::project::{git, language, readme};
use crate::save;

const MAX_PICTURES: usize = 24;
const MAX_DOCUMENTS: usize = 12;
const MAX_LAUNCH: usize = 12;
const MAX_COUNTED: usize = 10_000;
/// 宿主能显示的图片。
const PICTURES: [&str; 8] = ["png", "jpg", "jpeg", "webp", "gif", "bmp", "avif", "svg"];

/// 装截图的文件夹。
static SHOT_FOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:screen[ _-]?shots?|screens|previews?|截图|截圖|游戏截图|软件截图|预览|预览图|スクリーンショット|サンプル|sample ?images?)$")
        .expect("pattern")
});
/// 名字像截图的图。
static SHOT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)screen[ _-]?shot|截图|截圖|预览图|^(?:预览|preview|sample|ss|shot|スクショ)[ _-]?\d*$").expect("pattern")
});
static COVER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:cover|front|folder|封面|カバー|ジャケット|poster|海报|box[ _-]?art|capsule|library_600x900(?:_2x)?|header|library_hero|key[ _-]?visual|package)$")
        .expect("pattern")
});
/// 不像说明文件，但值得列出来的：名字、显示的标题。空的标题用文件名。
static DOCUMENTS: LazyLock<[(Regex, &str); 7]> = LazyLock::new(|| {
    [
        (r"(?i)manual|handbook|user[ _-]?guide|手册|說明書|説明書|说明书|使用说明|マニュアル|攻略|walkthrough", ""),
        (r"(?i)art[ _-]?book|设定集|設定集|设定资料|設定資料|画集|画册|原画", ""),
        (r"(?i)^(?:change[ _-]?log|changes|history|release[ _-]?notes|news|whats ?new)|更新日志|更新说明|更新履歴|更新记录", ""),
        (r"(?i)^(?:licen[cs]e|copying|unlicense)|^许可|^授权|eula", ""),
        (r"(?i)^(?:contributing|contributors|authors|credits|security|code_of_conduct|faq|roadmap|architecture)", ""),
        (r"(?i)汉化|漢化|必读|常见问题|安装方法|修改器|存档说明", ""),
        (r"(?i)read ?me|说明|説明|はじめに", ""),
    ]
    .map(|(text, title)| (Regex::new(text).expect("pattern"), title))
});
static DOCUMENT_FOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:docs?|documents?|documentation|manual|手册|文档|资料|特典|bonus|extras?|goodies|art[ _-]?book|设定集|設定集|画集|ost|sound ?tracks?|bgm|原声|原声带|原声音乐|サウンドトラック|patch(?:es)?|补丁|补丁包|汉化补丁|dlc|mods?|crack|存档|cheats?)$")
        .expect("pattern")
});
const DOCUMENT_KINDS: [&str; 18] = [
    "md", "markdown", "txt", "rst", "adoc", "pdf", "html", "htm", "doc", "docx", "rtf", "chm",
    "epub", "odt", "mht", "zip", "rar", "7z",
];

/// 认出这个文件夹；认不出时看主文件像什么，用户可能是自己说成一整件的。
pub fn found(look: &Look, lead: &Path) -> Found {
    if let Some(found) = classify(look) {
        return found;
    }
    let inner = lead.strip_prefix(&look.root).ok();
    let parts = inner.into_iter().flat_map(|path| path.iter());
    let parts: Vec<_> = parts.map(|part| part.to_string_lossy()).collect();
    let lead = parts.join("/");
    let runs = ["exe", "x86_64", "sh"].contains(&extension(&lead).as_str());
    let kind = if runs { Kind::Software } else { Kind::Project };
    Found::new(kind, lead, None)
}

pub fn open(file: &Path, folder: Option<&Path>) -> Result<Value, String> {
    match folder {
        Some(folder) => whole(file, folder),
        None => single(file),
    }
}

/// 单个文件：能打开的就是它自己。游戏机的文件要模拟器，交给系统。
fn single(file: &Path) -> Result<Value, String> {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let extension = extension(&name);
    let mut reply = empty();
    if !formats::known(&extension) {
        // 归了这几类、但不是程序的文件，比如单独一个 `.sln`。
        std::fs::metadata(file)
            .map_err(|error| format!("{}（{error}）", crate::source::UNREADABLE))?;
        return Ok(Value::Object(reply));
    }
    let facts = formats::read(file, &extension, stem(&name), false)?;
    reply.insert(
        "launch".into(),
        json!([{ "path": file, "label": launch_label(&name) }]),
    );
    put(&mut reply, "signer", facts.signer);
    put(&mut reply, "requirement", facts.requirement);
    Ok(Value::Object(reply))
}

fn empty() -> Map<String, Value> {
    let lists = ["pictures", "documents", "launch", "languages"];
    lists
        .into_iter()
        .map(|key| (key.to_string(), json!([])))
        .collect()
}

fn put(reply: &mut Map<String, Value>, key: &str, value: Option<impl serde::Serialize>) {
    if let Some(value) = value {
        reply.insert(key.into(), json!(value));
    }
}

fn whole(file: &Path, folder: &Path) -> Result<Value, String> {
    if !folder.is_dir() {
        return Err("文件夹打不开".into());
    }
    let look = Look::new(folder);
    let list = look.list("").ok_or("文件夹打不开")?;
    let found = found(&look, file);
    let project = found.kind == Kind::Project;
    let mut reply = empty();
    let readme = readme::best(&list).map(String::from);
    let page = readme
        .as_deref()
        .and_then(|name| look.text(name))
        .unwrap_or_default();
    let cover = cover(&look, &list);
    let pictures = pictures(&look, &list, &page, project, cover.as_deref());
    let paths = |names: Vec<String>| {
        names
            .iter()
            .map(|name| json!(look.path(name)))
            .collect::<Vec<_>>()
    };
    reply.insert("pictures".into(), Value::Array(paths(pictures)));
    put(&mut reply, "cover", cover.map(|name| look.path(&name)));
    put(
        &mut reply,
        "documents",
        Some(documents(&look, &list, readme.as_deref())),
    );
    if let Some(name) = &readme {
        let marked = ["md", "markdown"].contains(&extension(name).as_str());
        let format = if marked { "markdown" } else { "text" };
        reply.insert(
            "readme".into(),
            json!({ "path": look.path(name), "format": format }),
        );
    }
    if project {
        let scan = language::scan(folder);
        reply.insert("languages".into(), json!(scan.languages));
        put(&mut reply, "commit", git::latest(folder));
        if !scan.skipped.is_empty() {
            let mut names: Vec<String> = Vec::new();
            for (name, _) in &scan.skipped {
                if !names.contains(name) && names.len() < 20 {
                    names.push(name.clone());
                }
            }
            let weight = language::weigh(scan.skipped.into_iter().map(|(_, path)| path));
            reply.insert(
                "skipped".into(),
                json!({
                    "names": names,
                    "bytes": weight.bytes,
                    "files": weight.files,
                    "listedBytes": weight.listed_bytes,
                    "listedFiles": weight.listed_files,
                }),
            );
        }
        return Ok(Value::Object(reply));
    }
    reply.insert("launch".into(), json!(launch(&look, &list, &found)));
    put(
        &mut reply,
        "save",
        save::place(&look, &found, &save::Homes::of_user()),
    );
    let facts = match extension(&found.lead).as_str() {
        "exe" => crate::folder::software_facts(&look.path(&found.lead)),
        _ if crate::folder::bundle::is_inside(&found.lead) => {
            crate::folder::bundle::facts(&look, &found.lead)
        }
        _ => Default::default(),
    };
    put(&mut reply, "signer", facts.signer);
    put(&mut reply, "requirement", facts.requirement);
    Ok(Value::Object(reply))
}

fn is_picture(name: &str) -> bool {
    PICTURES.contains(&extension(name).as_str())
}

/// 最外面的封面；没有时看装截图和特典的文件夹。
pub fn cover(look: &Look, list: &Listing) -> Option<String> {
    let find = |folder: &str, list: &Listing| {
        let covers = list
            .files
            .iter()
            .filter(|name| is_picture(name) && extension(name) != "svg");
        let mut ranked: Vec<_> = covers
            .filter(|name| COVER.is_match(stem(name)))
            .map(|name| {
                let own = stem(name).to_lowercase();
                // 竖的封面在前，横幅在后。
                let order = [
                    "cover",
                    "封面",
                    "library_600x900",
                    "library_600x900_2x",
                    "poster",
                    "folder",
                    "front",
                    "boxart",
                    "header",
                ];
                (
                    order
                        .iter()
                        .position(|word| *word == own)
                        .unwrap_or(order.len()),
                    name,
                )
            })
            .collect();
        ranked.sort();
        ranked.first().map(|(_, name)| join(folder, name))
    };
    find("", list).or_else(|| {
        let folders = list.folders.iter().filter(|name| {
            SHOT_FOLDER.is_match(name) || name.to_lowercase() == "artwork" || *name == "封面"
        });
        folders
            .take(5)
            .find_map(|name| find(name, &*look.list(name)?))
    })
}

/// 截图：专门的文件夹、名字像截图的、说明里引用的。游戏自己的素材不算，所以只看外面两层里说得明白的地方。
fn pictures(
    look: &Look,
    list: &Listing,
    page: &str,
    project: bool,
    cover: Option<&str>,
) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut add = |name: String| {
        if found.len() < MAX_PICTURES && Some(name.as_str()) != cover && !found.contains(&name) {
            found.push(name);
        }
    };
    // 说明里引用的多半是作者挑过的。`..` 走出文件夹的不要。
    for path in readme::pictures(page) {
        if is_picture(&path) && !path.split('/').any(|part| part == "..") {
            let path = path
                .split('/')
                .filter(|part| *part != ".")
                .collect::<Vec<_>>()
                .join("/");
            if let Some(path) = look.file(&path) {
                add(path);
            }
        }
    }
    let shots = |folder: &str| {
        let list = look.list(folder);
        let names = list
            .iter()
            .flat_map(|list| &list.files)
            .filter(|name| is_picture(name));
        names.map(|name| join(folder, name)).collect::<Vec<_>>()
    };
    for name in list
        .folders
        .iter()
        .filter(|name| SHOT_FOLDER.is_match(name))
    {
        shots(name).into_iter().for_each(&mut add);
    }
    for name in list
        .files
        .iter()
        .filter(|name| is_picture(name) && SHOT.is_match(stem(name)))
    {
        add(name.clone());
    }
    // 项目的截图常放在 docs、assets、.github 里再下一层。
    let outer: &[&str] = if project {
        &["docs", "doc", "assets", ".github", "media", "public"]
    } else {
        &["docs", "doc"]
    };
    for outer in outer {
        let Some(outer) = look.folder(outer) else {
            continue;
        };
        let inner = look.list(&outer).unwrap_or_default();
        for name in inner
            .folders
            .iter()
            .filter(|name| SHOT_FOLDER.is_match(name))
        {
            shots(&join(&outer, name)).into_iter().for_each(&mut add);
        }
        for name in inner
            .files
            .iter()
            .filter(|name| is_picture(name) && SHOT.is_match(stem(name)))
        {
            add(join(&outer, name));
        }
    }
    found
}

/// 值得单独打开看的文件和文件夹。
fn documents(look: &Look, list: &Listing, readme: Option<&str>) -> Vec<Value> {
    let mut found: Vec<(usize, Value)> = Vec::new();
    for name in list
        .files
        .iter()
        .filter(|name| Some(name.as_str()) != readme)
    {
        let kind = extension(name);
        let own = stem(name);
        if !DOCUMENT_KINDS.contains(&kind.as_str()) && name.contains('.') {
            continue;
        }
        let packed = ["zip", "rar", "7z"].contains(&kind.as_str());
        let rank = if packed {
            // 压缩包只有补丁、存档、原声这些才算资料。
            Regex::is_match(&PACKED, own).then_some(5)
        } else {
            DOCUMENTS
                .iter()
                .position(|(word, _)| word.is_match(own))
                .or_else(|| ["pdf", "chm", "epub"].contains(&kind.as_str()).then_some(1))
        };
        if let Some(rank) = rank {
            found.push((rank, json!({ "title": name, "path": look.path(name) })));
        }
    }
    for name in list
        .folders
        .iter()
        .filter(|name| DOCUMENT_FOLDER.is_match(name))
    {
        let count = count(look, name, 0);
        if count > 0 {
            found.push((
                3,
                json!({ "title": name, "path": look.path(name), "count": count }),
            ));
        }
    }
    // 同类的保持按名字的先后。
    found.sort_by_key(|(rank, _)| *rank);
    found
        .into_iter()
        .take(MAX_DOCUMENTS)
        .map(|(_, value)| value)
        .collect()
}

static PACKED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)patch|补丁|汉化|漢化|存档|save|ost|sound ?track|原声|dlc|特典|bonus")
        .expect("pattern")
});

fn count(look: &Look, folder: &str, depth: usize) -> usize {
    let Some(list) = look.list(folder).filter(|_| depth < 8) else {
        return 0;
    };
    let mut all = list.files.len();
    for name in &list.folders {
        if all >= MAX_COUNTED {
            break;
        }
        all += count(look, &join(folder, name), depth + 1);
    }
    all.min(MAX_COUNTED)
}

/// 能启动的，主文件在前，其余按像不像主程序排。
fn launch(look: &Look, list: &Listing, found: &Found) -> Vec<Value> {
    let mut names = Vec::new();
    if ["exe", "x86_64", "x86", "arm64", "sh", "html"].contains(&extension(&found.lead).as_str())
        || crate::folder::bundle::is_inside(&found.lead)
    {
        names.push(found.lead.clone());
    }
    let mut others = programs::windows(list);
    others.extend(programs::linux(list));
    names.extend(programs::ranked(look, "", &others));
    let scripts = list
        .files
        .iter()
        .filter(|name| extension(name) == "sh" && found.kind == Kind::Game);
    names.extend(scripts.cloned());
    let mut seen = std::collections::HashSet::new();
    names
        .into_iter()
        .filter(|name| seen.insert(name.clone()))
        .take(MAX_LAUNCH)
        .map(|name| json!({ "path": look.path(&name), "label": launch_label(&name) }))
        .collect()
}

fn launch_label(name: &str) -> String {
    let name = name.rsplit('/').next().unwrap_or(name);
    let own = stem(name).to_lowercase();
    let setting = ["config", "setting", "setup", "设置", "設定"]
        .iter()
        .any(|word| own.contains(word));
    if setting && extension(name) == "exe" && programs::minor(name) && !own.contains("setup") {
        return format!("设置（{name}）");
    }
    name.to_string()
}
