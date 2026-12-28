//! 压缩包插件：说出包里有什么，把指名的几个文件写到宿主定的地方；同步时填格式、文件数这些信息。
//!
//! 各种格式怎么读在 `container.rs`，分卷在 `volumes.rs`，大文件的后台任务在 `job.rs`，字段怎么算在 `fields.rs`。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use momobako_mutsuki_plugin_sdk::{
    candidates::{candidates_batch, defaults_batch_with_entry, read_once, DefaultsEntry, Unread},
    export_mutsuki_momobako_plugin, PluginCallEnvelope,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};

mod container;
mod directory;
mod fields;
mod iso;
mod job;
mod names;
mod rar;
mod split_zip;
mod stamp;
#[cfg(test)]
mod tests;
mod volumes;

use container::{Container, Refusal};
use job::Ticket;

/// 候选的来源名。同一来源再读一次会换掉上一次的候选。
const SOURCE: &str = "压缩包信息";
/// 一批里解压 `.tar.gz` 这类总共能用的时间。宿主等一次进程调用最多 30 秒，超时会让整批失败。
const INFLATE_BUDGET: Duration = Duration::from_secs(15);
/// 打开时最多列这么多个，再多宿主也显示不过来。
const MAX_LISTED: usize = 200_000;
/// 同步时读的扩展名。漫画用的 `.cbz` 这类归漫画插件。
const ARCHIVES: &[&str] = &[
    "zip", "7z", "rar", "tar", "tgz", "gz", "bz2", "xz", "zst", "iso",
];

export_mutsuki_momobako_plugin!(
    "momobako.parser.archive",
    "0.1.0",
    protocols = [
        "metadata.candidates.batch",
        "metadata.defaults.batch",
        "archive.list",
        "archive.extract",
        "archive.cancel",
    ],
    requires = [],
    permissions = ["readRepository", "readMetadata", "writeCandidates"],
    handle_call
);

/// 列出包里有什么。同一个 `job_id` 反复来问，直到不再交回 `pending`。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListRequest {
    job_id: String,
    absolute_path: PathBuf,
    password: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExtractRequest {
    job_id: String,
    absolute_path: PathBuf,
    password: Option<String>,
    outputs: Vec<Output>,
    /// 写出来的总共不超过这么多字节。
    max_bytes: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Output {
    index: usize,
    output_path: PathBuf,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CancelRequest {
    job_id: String,
}

pub fn handle_call(request: PluginCallEnvelope) -> Result<Value, String> {
    match request.method.as_str() {
        "metadata.defaults.batch" => {
            let deadline = Instant::now() + INFLATE_BUDGET;
            defaults_batch_with_entry(small_first(request), wanted, |_, path| {
                read_once(path, || default_fields(path, deadline))
            })
        }
        "archive.list" => {
            let request: ListRequest = parse(request.payload)?;
            let id = request.job_id.clone();
            job::run(&id, move |ticket| list(&request, ticket))
        }
        "archive.extract" => {
            let request: ExtractRequest = parse(request.payload)?;
            let id = request.job_id.clone();
            job::run(&id, move |ticket| extract(&request, ticket))
        }
        "archive.cancel" => {
            let request: CancelRequest = parse(request.payload)?;
            job::cancel(&request.job_id);
            Ok(json!({}))
        }
        _ => {
            let deadline = Instant::now() + INFLATE_BUDGET;
            candidates_batch(small_first(request), SOURCE, |path| {
                candidate_fields(path, deadline)
            })
        }
    }
}

fn parse<T: serde::de::DeserializeOwned>(payload: Value) -> Result<T, String> {
    serde_json::from_value(payload).map_err(|error| error.to_string())
}

/// 小文件先读：解压 `.tar.gz` 的时间是整批共用的，一个大包排在前面会把它用光，连累后面的小包。
fn small_first(mut request: PluginCallEnvelope) -> PluginCallEnvelope {
    if let Some(entries) = request.payload["entries"].as_array_mut() {
        entries.sort_by_cached_key(|entry| {
            let path = entry["absolutePath"].as_str().unwrap_or_default();
            std::fs::metadata(path).map_or(0, |file| file.len())
        });
    }
    request
}

fn list(request: &ListRequest, ticket: &Ticket) -> Result<Value, String> {
    let password = request.password.as_deref();
    let container = match Container::open(&request.absolute_path, password, ticket) {
        Ok(container) => container,
        Err(Refusal::Failed(reason)) => return Err(reason),
        Err(Refusal::Password {
            wrong,
            names_hidden,
        }) => {
            return Ok(json!({
                "needPassword": true, "wrongPassword": wrong, "namesHidden": names_hidden,
            }))
        }
    };
    let entries = container
        .entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| !entry.path.is_empty() && !names::system_file(&entry.path))
        .map(|(index, entry)| {
            json!({
                "index": index,
                "path": entry.path,
                "directory": entry.directory,
                "size": entry.size,
                "modifiedAt": entry.modified,
            })
        })
        .collect::<Vec<_>>();
    if entries.len() > MAX_LISTED {
        return Err("里面的文件太多".into());
    }
    Ok(json!({
        "format": container.format(),
        "solid": container.solid,
        "entries": entries,
    }))
}

fn extract(request: &ExtractRequest, ticket: &Ticket) -> Result<Value, String> {
    let password = request.password.as_deref();
    let opened = Container::open(&request.absolute_path, password, ticket);
    let container = opened.map_err(|refusal| match refusal {
        Refusal::Failed(reason) => reason,
        Refusal::Password { .. } => "密码不对".into(),
    })?;
    let outputs = request.outputs.iter();
    let outputs = outputs
        .map(|output| (output.index, output.output_path.clone()))
        .collect::<BTreeMap<_, _>>();
    let results = container.extract(&outputs, request.max_bytes, ticket);
    ticket.check()?;
    let files = results
        .into_iter()
        .map(|(index, result)| json!({ "index": index, "error": result.err() }));
    Ok(json!({ "files": files.collect::<Vec<_>>() }))
}

/// 已经填过的不再打开：每次同步都会把全部文件再交来一遍。分卷里不是第一卷的只要卷号；缺卷的第一卷每次都
/// 试一下，补齐以后才读得到。
fn wanted(entry: &DefaultsEntry) -> bool {
    let name = names::file_name(&entry.path);
    let listed = ARCHIVES.contains(&entry.extension.to_lowercase().as_str());
    let has = |key: &str| entry.metadata.contains_key(key);
    match volumes::volume_name(name) {
        Some(volume) if volume.number > 1 => !has("splitNumber"),
        Some(_) => !has("contentKinds") && !has("hasPassword"),
        None => listed && !has("contentKinds") && !has("hasPassword"),
    }
}

/// 一个文件的默认信息。分卷的都写上是哪一套的第几卷，读得出目录时第一卷再写上里面有什么。
fn default_fields(path: &Path, deadline: Instant) -> Result<Map<String, Value>, Unread> {
    let set = volumes::volumes_of(path);
    let mut fields = Map::new();
    let mut first = true;
    if let Some(set) = &set {
        fields.insert("splitSet".into(), json!(set.set));
        // 说不准是第几卷的先不写，写错了以后不会再改；旁边补齐时宿主会再问。
        let number = set.number_of(path);
        if let Some(number) = number {
            fields.insert("splitNumber".into(), json!(number));
        }
        first = number == Some(1);
    }
    if !first {
        return Ok(fields);
    }
    match Container::open(path, None, &Ticket::until(deadline)) {
        Ok(container) => fields.extend(fields::defaults(&container)),
        Err(Refusal::Password { names_hidden, .. }) if names_hidden => {
            fields.extend(fields::locked(container::format_label(path)));
        }
        // 文件名没加密的，里面有什么还是说得出来。
        Err(Refusal::Password { .. }) => {
            let container = Container::peek(path, &Ticket::until(deadline)).map_err(unread)?;
            fields.extend(fields::defaults(&container));
        }
        // 也可能是分卷里的一个，别的卷还没放进来；当成坏的会记住，补齐了也不再读。
        Err(Refusal::Failed(reason))
            if (set.is_some() || volumes::may_be_one(path)) && reason != job::OUT_OF_TIME =>
        {
            eprintln!("{} 的目录读不出来：{reason}", path.display());
        }
        Err(Refusal::Failed(reason)) => return Err(unread(reason)),
    }
    Ok(fields)
}

/// 这一批的时间用完了的下次再读，别的是包坏了。
fn unread(reason: String) -> Unread {
    match reason.as_str() {
        job::OUT_OF_TIME => Unread::Later(reason),
        _ => Unread::Broken(reason),
    }
}

fn candidate_fields(path: &Path, deadline: Instant) -> Result<Map<String, Value>, String> {
    Container::peek(path, &Ticket::until(deadline)).map(|container| fields::candidates(&container))
}
