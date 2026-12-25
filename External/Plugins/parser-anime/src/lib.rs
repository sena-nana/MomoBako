//! 番剧文件名解析器：同步时从文件名和上层文件夹名填标题、季、集数、字幕组这些空字段。
//!
//! 只看名字，不打开文件。认字的规则在 `words.rs`，一个名字怎么拆在 `release.rs`，
//! 文件和文件夹怎么合起来、算不算番剧在 `path.rs`。

use std::collections::BTreeMap;

use momobako_mutsuki_plugin_sdk::{export_mutsuki_momobako_plugin, PluginCallEnvelope};
use serde::Deserialize;
use serde_json::{json, Map, Value};

mod path;
mod release;
#[cfg(test)]
mod tests;
mod words;

/// 会按番剧认的扩展名，和 `library-anime` 清单里的一致。
const EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "mov", "webm", "avi", "m4v", "wmv", "flv", "ts", "m2ts", "mpg", "mpeg",
];
/// 有这些字段之一就是解析过了：每次同步都会把全部文件再交来一遍，用户清空的字段不该又填回去。
const PARSED: &[&str] = &["fansubGroup", "episodeNumber", "libraryKind"];

export_mutsuki_momobako_plugin!(
    "momobako.parser.anime",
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
    extension: String,
    #[serde(default)]
    kind: String,
    /// 素材现有的元数据，新文件没有。
    #[serde(default)]
    metadata: Option<Map<String, Value>>,
}

fn handle_call(request: PluginCallEnvelope) -> Result<Value, String> {
    match request.method.as_str() {
        "metadata.defaults.batch" => defaults_batch(request.payload),
        method => Err(format!("unsupported method: {method}")),
    }
}

/// 一批文件各自要填的字段，不像番剧的不在里面。
fn defaults_batch(payload: Value) -> Result<Value, String> {
    let payload: Payload = serde_json::from_value(payload).map_err(|error| error.to_string())?;
    let defaults: BTreeMap<_, _> = payload
        .entries
        .into_iter()
        .filter(wanted)
        .filter_map(|entry| path::defaults(&entry.path).map(|fields| (entry.path, fields)))
        .collect();
    Ok(json!({ "defaultsByPath": defaults }))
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
