//! 发布名解析器：同步时从番剧和影视的文件名、上层文件夹名填标题、年份、季、集数、字幕组这些空字段。
//!
//! 只看名字，不打开文件。先问是不是番剧，不是再按影视认，两边都不像的不碰。番剧在 `anime.rs`，
//! 括号写法怎么拆在 `release.rs`；影视在 `film.rs`，点号写法怎么拆在 `scene.rs`；共用的词在 `words.rs`。

use std::collections::BTreeMap;

use momobako_mutsuki_plugin_sdk::{export_mutsuki_momobako_plugin, PluginCallEnvelope};
use serde::Deserialize;
use serde_json::{json, Map, Value};

mod anime;
mod film;
#[cfg(test)]
mod film_tests;
mod release;
mod scene;
#[cfg(test)]
mod tests;
mod words;

/// 会认的扩展名，和 `library-anime` 清单里的一致。`ts` 和 TypeScript 源码同名，只按番剧认。
const EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "mov", "webm", "avi", "m4v", "wmv", "flv", "ts", "m2ts", "mpg", "mpeg",
];
/// 有这些字段之一就是解析过了：每次同步都会把全部文件再交来一遍，用户清空的字段不该又填回去。
const PARSED: &[&str] = &[
    "fansubGroup",
    "episodeNumber",
    "libraryKind",
    "seasonNumber",
    "year",
];

export_mutsuki_momobako_plugin!(
    "momobako.parser.release-name",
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
struct Entry {
    path: String,
    #[serde(default)]
    name: String,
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

/// 一批文件各自要填的字段，两边都不像的不在里面。只看路径，没有读不了的。
fn defaults_batch(payload: Value) -> Result<Value, String> {
    let payload: Payload = serde_json::from_value(payload).map_err(|error| error.to_string())?;
    let defaults: BTreeMap<_, _> = payload
        .entries
        .into_iter()
        .map(|mut entry| {
            // 要重新认的当成第一次见到。
            if entry.reread.is_some() {
                entry.metadata = None;
            }
            entry
        })
        .filter(wanted)
        .filter_map(|entry| fields(&entry).map(|fields| (entry.path, fields)))
        .collect();
    Ok(json!({ "defaultsByPath": defaults, "unreadPaths": [] }))
}

/// 番剧优先，它的规则更严。
fn fields(entry: &Entry) -> Option<Map<String, Value>> {
    if let Some(fields) = anime::defaults(&entry.path) {
        return Some(fields);
    }
    if entry.extension.eq_ignore_ascii_case("ts") {
        return None;
    }
    let fields = film::defaults(&entry.path)?;
    // 电影可能只有标题可填，没有别的字段说明解析过：标题已经不是文件名就是填过或用户改过。
    let titled = entry
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get("title")?.as_str())
        .is_some_and(|title| title != entry.name);
    (fields.contains_key("episodeNumber") || !titled).then_some(fields)
}

fn wanted(entry: &Entry) -> bool {
    let known = |key: &&str| {
        entry
            .metadata
            .as_ref()
            .is_some_and(|metadata| metadata.contains_key(*key))
    };
    entry.kind == "file"
        && EXTENSIONS.contains(&entry.extension.to_lowercase().as_str())
        && !PARSED.iter().any(|key| known(key))
}
