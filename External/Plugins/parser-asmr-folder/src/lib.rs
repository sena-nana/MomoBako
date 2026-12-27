//! 同人音声目录解析器：同步时按文件夹名里的 RJ 号认出作品，填作品编号、标题、社团、声优和歌词状态。
//!
//! 只认真的装着声音或画面的作品：RJ 号也用在游戏和画集上，所以要看一眼作品文件夹里有什么（`work.rs`）。
//! 文件夹名怎么拆在 `name.rs`。

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use momobako_mutsuki_plugin_sdk::{export_mutsuki_momobako_plugin, PluginCallEnvelope};
use serde::Deserialize;
use serde_json::{json, Map, Value};

mod name;
#[cfg(test)]
mod tests;
mod work;

/// 有作品编号就是认过了：每次同步都会把全部文件再交来一遍，用户清空的字段不该又填回去。
const PARSED: &str = "workId";

export_mutsuki_momobako_plugin!(
    "momobako.parser.asmr-folder",
    "0.1.0",
    protocols = ["metadata.defaults.batch"],
    requires = [],
    permissions = ["readRepository", "readMetadata", "writeCandidates"],
    handle_call
);

#[derive(Debug, Deserialize)]
struct Payload {
    entries: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    path: String,
    /// 只有存在本地的文件才有。
    #[serde(default)]
    absolute_path: Option<PathBuf>,
    #[serde(default)]
    extension: String,
    #[serde(default)]
    kind: String,
    /// 素材现有的元数据，新文件没有。
    #[serde(default)]
    metadata: Option<Map<String, Value>>,
    /// 内容变了、要重新认的文件才有。
    #[serde(default)]
    reread: Option<Map<String, Value>>,
}

fn handle_call(request: PluginCallEnvelope) -> Result<Value, String> {
    match request.method.as_str() {
        "metadata.defaults.batch" => defaults_batch(request.payload),
        method => Err(format!("unsupported method: {method}")),
    }
}

/// 一批文件各自要填的字段，不在作品里的不出现；只看文件夹里的名字，没有读不了的。同一个作品文件夹一批里只看一次。
fn defaults_batch(payload: Value) -> Result<Value, String> {
    let payload: Payload = serde_json::from_value(payload).map_err(|error| error.to_string())?;
    let mut works = HashMap::new();
    let defaults: BTreeMap<_, _> = payload
        .entries
        .into_iter()
        .filter(|entry| entry.kind == "file")
        .map(|mut entry| {
            // 要重新认的当成第一次见到。
            if entry.reread.is_some() {
                entry.metadata = None;
            }
            entry
        })
        .filter_map(|entry| fields(&entry, &mut works).map(|fields| (entry.path, fields)))
        .collect();
    Ok(json!({ "defaultsByPath": defaults, "unreadPaths": [] }))
}

/// 一个文件要填的字段。认过的只再看有没有新放进来的歌词。
fn fields(entry: &Entry, works: &mut HashMap<PathBuf, bool>) -> Option<Map<String, Value>> {
    let role = work::Role::of(&entry.extension)?;
    let mut fields = Map::new();
    if role == work::Role::Track && entry.absolute_path.as_deref().is_some_and(has_lyrics) {
        fields.insert("lyricStatus".into(), json!("local"));
    }
    let known = |key: &str| {
        let metadata = entry.metadata.as_ref();
        metadata.is_some_and(|metadata| metadata.contains_key(key))
    };
    if known(PARSED) {
        // 以前的版本只给一部分格式写了是音轨还是附件，筛「有歌词」要用，一起补上。
        if !known("asmrEntryKind") && !fields.is_empty() {
            fields.insert("asmrEntryKind".into(), json!(role.id()));
        }
        return (!fields.is_empty() && !known("lyricStatus")).then_some(fields);
    }
    let parts: Vec<&str> = entry
        .path
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    let (at, code) = parts
        .iter()
        .enumerate()
        .find_map(|(at, part)| Some((at, name::work_code(part)?)))?;
    let below = parts.len() - 1 - at;
    if !holds_a_work(entry, role, below, works) {
        return None;
    }
    // RJ 号写在文件自己的名字上时，扩展名不算作品标题。
    let named = if below == 0 {
        stem(parts[at])
    } else {
        parts[at]
    };
    let work = name::read(named, &code);
    let track = stem(parts[parts.len() - 1]);
    let url = format!("https://www.dlsite.com/maniax/work/=/product_id/{code}.html");
    let mut put = |key: &str, value: Value| {
        fields.insert(key.into(), value);
    };
    put("libraryKind", json!("asmr"));
    put("asmrEntryKind", json!(role.id()));
    put("workId", json!(code));
    put("rjCode", json!(code));
    put("workRoot", json!(parts[..=at].join("/")));
    put("workTitle", json!(work.title));
    if let Some(circle) = work.circle {
        put("circle", json!(circle));
    }
    if !work.voices.is_empty() {
        put("voiceActors", json!(work.voices));
    }
    put("trackPath", json!(entry.path));
    put("trackTitle", json!(track));
    put("sourceUrl", json!(url));
    Some(fields)
}

/// 这个文件所在的是不是音声作品。只有单个文件时看它自己；不在本地的看不了文件夹，按名字算。
fn holds_a_work(
    entry: &Entry,
    role: work::Role,
    below: usize,
    works: &mut HashMap<PathBuf, bool>,
) -> bool {
    if below == 0 {
        return role == work::Role::Track;
    }
    let root = entry
        .absolute_path
        .as_deref()
        .and_then(|path| path.ancestors().nth(below));
    let Some(root) = root else {
        return true;
    };
    *works
        .entry(root.to_path_buf())
        .or_insert_with(|| work::is_audio_work(root))
}

/// 旁边有没有播放页会读的歌词：`01.lrc` 或 `01.mp3.lrc` 这两种名字。和宿主的 `inspect_lyrics` 认的一样。
fn has_lyrics(track: &Path) -> bool {
    work::LYRICS.iter().any(|extension| {
        let mut whole = track.as_os_str().to_os_string();
        whole.push(format!(".{extension}"));
        track.with_extension(extension).is_file() || Path::new(&whole).is_file()
    })
}

fn stem(filename: &str) -> &str {
    filename.rsplit_once('.').map_or(filename, |(stem, _)| stem)
}
