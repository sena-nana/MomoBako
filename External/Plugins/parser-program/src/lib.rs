//! 软件、游戏和项目插件：认出安装包、程序、游戏机文件和整个文件夹，读出资料、图标和能打开的东西。
//!
//! 只读文件，不运行读到的任何程序，也不联网。单个文件在 `formats` 里按格式读，整个文件夹在 `folder` 里认，
//! 代码项目另在 `project` 里读。打开时交回的内容在 `open.rs`，缩略图在 `thumbnail.rs`。

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

use momobako_mutsuki_plugin_sdk::{
    candidates::{defaults_batch_with_entry, DefaultsEntry},
    export_mutsuki_momobako_plugin, PluginCallEnvelope,
};
use serde::Deserialize;
use serde_json::{Map, Value};

mod facts;
mod folder;
mod formats;
mod naming;
mod open;
mod picture;
mod project;
mod save;
mod source;
#[cfg(test)]
mod tests;
mod text;
mod thumbnail;

use folder::look::{mark, Mark};

export_mutsuki_momobako_plugin!(
    "momobako.parser.program",
    "0.1.0",
    protocols = ["metadata.defaults.batch", "work.open", "work.thumbnail"],
    requires = [],
    permissions = ["readRepository", "readMetadata", "writeCandidates"],
    handle_call
);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    absolute_path: PathBuf,
    /// 素材代表整个文件夹时才有。
    folder: Option<PathBuf>,
    output_path: Option<PathBuf>,
    max_edge: Option<u32>,
}

/// 处理宿主的一次调用。
pub fn handle_call(request: PluginCallEnvelope) -> Result<Value, String> {
    match request.method.as_str() {
        "metadata.defaults.batch" => defaults(request),
        _ => read(request),
    }
}

/// 读一件素材：打开它，或给它出缩略图。
fn read(request: PluginCallEnvelope) -> Result<Value, String> {
    let method = request.method;
    let request: Request =
        serde_json::from_value(request.payload).map_err(|error| error.to_string())?;
    let folder = request.folder.as_deref();
    let work = || match method.as_str() {
        "work.open" => open::open(&request.absolute_path, folder),
        "work.thumbnail" => {
            let output = request
                .output_path
                .as_deref()
                .ok_or("没有说缩略图写到哪里")?;
            let edge = request.max_edge.unwrap_or(512);
            thumbnail::draw(&request.absolute_path, folder, edge, output)
        }
        method => Err(format!("软件、游戏和项目插件没有这个方法：{method}")),
    };
    // 坏文件让解析中断时只算这一次没成，插件接着答下一个。
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| {
        eprintln!("{method} panicked on {}", request.absolute_path.display());
        Err("文件内容异常，解析中断".into())
    })
}

/// 一批文件的默认资料。先把已经写着的 `folderLevels` 都记下，再逐个认：同一批里后面的文件可能已经是主文件。
fn defaults(request: PluginCallEnvelope) -> Result<Value, String> {
    folder::new_batch();
    let entries = request.payload.get("entries").and_then(Value::as_array);
    for entry in entries.into_iter().flatten() {
        if let Some(path) = entry.get("absolutePath").and_then(Value::as_str) {
            let levels = entry
                .pointer("/metadata/folderLevels")
                .and_then(Value::as_i64)
                // 用户恢复成普通文件夹时宿主写成负数，和 0 一样不再合。
                .map(|levels| u64::try_from(levels).unwrap_or(0));
            folder::remember_levels(Path::new(path), levels);
        }
    }
    defaults_batch_with_entry(request, wanted, fields)
}

fn filename(entry: &DefaultsEntry) -> &str {
    entry.path.rsplit('/').next().unwrap_or(&entry.path)
}

/// 有 `folderLevels`（用户写的 0 也算）或者有了标题就是读过了。入库时种下的标题是文件名，那种不算。
fn wanted(entry: &DefaultsEntry) -> bool {
    let name = filename(entry);
    let title = entry.metadata.get("title").and_then(Value::as_str);
    let titled = title.map(str::trim).is_some_and(|title| {
        !title.is_empty() && title != name && title != folder::look::stem(name)
    });
    !entry.metadata.contains_key("folderLevels") && !titled
}

/// 一个文件要写的字段：整个文件夹的主文件写整件的，里面别的文件什么都不写，不在哪一件里的按单个文件读。
fn fields(entry: &DefaultsEntry, path: &Path) -> Result<Map<String, Value>, String> {
    if let Some((root, found)) = folder::work_of(&entry.path, path) {
        return Ok(folder::fields(&root, &found, path));
    }
    let name = filename(entry);
    let extension = folder::look::extension(name);
    // 标题正好和文件名一样时看不出读没读过，平台是每次都会写的。
    if !formats::known(&extension) || entry.metadata.contains_key("platform") {
        return Ok(Map::new());
    }
    single(path, &extension, folder::look::stem(name))
}

/// 读一个文件。没有结果的记住原因，文件没变时不再读：每次同步都会再问一遍。插件重启后会再试一次。
fn single(path: &Path, extension: &str, stem: &str) -> Result<Map<String, Value>, String> {
    static REFUSED: LazyLock<Mutex<HashMap<PathBuf, (Mark, String)>>> =
        LazyLock::new(Mutex::default);
    const MOST: usize = 50_000;
    let refused = || REFUSED.lock().unwrap_or_else(PoisonError::into_inner);
    let now = mark(path);
    if let Some((then, reason)) = refused().get(path) {
        if *then == now {
            return Err(reason.clone());
        }
    }
    let read = formats::read(path, extension, stem, false).map(|facts| facts.fields());
    // 被别的程序占着、没有权限这些过一会儿就好，不记。
    if let Some(reason) = read
        .as_ref()
        .err()
        .filter(|reason| !reason.starts_with(source::UNREADABLE))
    {
        let mut refused = refused();
        if refused.len() >= MOST {
            refused.clear();
        }
        refused.insert(path.to_path_buf(), (now, reason.clone()));
    }
    read
}
