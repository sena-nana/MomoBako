//! 漫画取页插件：说出一本漫画有哪几页，把指名的几页写成文件；同步时从名字和 `ComicInfo.xml` 填作品、卷和话。
//!
//! 四种压缩包怎么读在 `container.rs`，哪些图是页在 `book.rs`，名字怎么认在 `names.rs`，信息文件在 `info.rs`。
//! 不解画面，那是宿主的事。

use std::path::Path;

use momobako_mutsuki_plugin_sdk::{
    candidates::{defaults_batch_with_entry, put_number, read_once, DefaultsEntry},
    export_mutsuki_momobako_plugin, PluginCallEnvelope,
};
use serde::Deserialize;
use serde_json::{Map, Value};

mod book;
mod container;
mod info;
mod names;
#[cfg(test)]
mod tests;

use container::Container;

/// 总是漫画的扩展名。
const COMICS: &[&str] = &["cbz", "cbr", "cb7", "cbt"];
/// 普通压缩包，名字写着卷或话、里面又几乎全是图片时才当漫画。
const ARCHIVES: &[&str] = &["zip", "rar", "7z", "tar"];

export_mutsuki_momobako_plugin!(
    "momobako.reader.comic",
    "0.1.0",
    protocols = ["metadata.defaults.batch", "book.list", "book.extract",],
    requires = [],
    permissions = ["readRepository", "readMetadata", "writeCandidates"],
    handle_call
);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListRequest {
    absolute_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExtractRequest {
    absolute_path: String,
    outputs: Vec<book::Output>,
}

pub fn handle_call(request: PluginCallEnvelope) -> Result<Value, String> {
    match request.method.as_str() {
        "metadata.defaults.batch" => defaults_batch_with_entry(request, wanted, |entry, path| {
            read_once(path, || fields(&entry.path, &entry.extension, path))
        }),
        "book.list" => {
            let request: ListRequest = parse(request.payload)?;
            book::list(Path::new(&request.absolute_path))
        }
        "book.extract" => {
            let request: ExtractRequest = parse(request.payload)?;
            book::extract(Path::new(&request.absolute_path), &request.outputs)
        }
        method => Err(format!("unsupported method: {method}")),
    }
}

fn parse<T: serde::de::DeserializeOwned>(payload: Value) -> Result<T, String> {
    serde_json::from_value(payload).map_err(|error| error.to_string())
}

/// 有页数就是读过了：每次同步都会把全部文件再交来一遍。普通压缩包先看名字，不像漫画的不打开。
fn wanted(entry: &DefaultsEntry) -> bool {
    let extension = entry.extension.to_lowercase();
    !entry.metadata.contains_key("pageCount")
        && (COMICS.contains(&extension.as_str())
            || ARCHIVES.contains(&extension.as_str()) && names::parse(&entry.path).marked)
}

fn fields(path: &str, extension: &str, file: &Path) -> Result<Map<String, Value>, String> {
    let container = Container::open(file)?;
    let pages = book::page_order(&container).len();
    if pages == 0 {
        return Err("里面没有图片".into());
    }
    if !COMICS.contains(&extension.to_lowercase().as_str()) {
        let others = container
            .items
            .iter()
            .filter(|item| !book::is_side_file(&item.name))
            .count();
        // 除了说明文件，九成以上是图片。
        if pages * 10 < others * 9 {
            return Ok(Map::new());
        }
    }
    let name = names::parse(path);
    let mut fields = match info::read(&container) {
        Some(info) => info.over(&name),
        None => info::named(&name),
    };
    put_number(&mut fields, "pageCount", Some(pages as u64));
    Ok(fields)
}
