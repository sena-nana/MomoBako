//! 字体插件：打开字体文件、画样张，同步时把字体里写着的资料填进元数据。
//!
//! `source.rs` 打开文件、解开网页字体，`charset.rs` 读收了哪些字，`names.rs` 和 `license.rs` 读名字和授权。
//! 打开时交回的内容在 `report.rs`（字按 `blocks.rs` 归组，样张在 `sample.rs` 里选），缩略图在 `thumbnail.rs`
//! （一个字怎么画在 `glyph.rs` 和 `color.rs`）。字怎么排、怎么显示是宿主的事。

use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
};

use momobako_mutsuki_plugin_sdk::{
    candidates::{
        candidates_batch, defaults_batch_with_entry, put_list, put_number, put_text, read_once,
        DefaultsEntry,
    },
    export_mutsuki_momobako_plugin, PluginCallEnvelope,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use ttf_parser::name_id;

mod blocks;
mod charset;
mod color;
mod color_cost;
mod glyph;
mod license;
mod names;
mod rebuild;
mod report;
mod sample;
mod source;
#[cfg(test)]
mod tests;
mod thumbnail;

use charset::Charset;
use source::FontFile;

/// 候选的来源名。同一来源再读一次会换掉上一次的候选。
const SOURCE: &str = "字体信息";
const EXTENSIONS: [&str; 6] = ["ttf", "otf", "ttc", "otc", "woff", "woff2"];

export_mutsuki_momobako_plugin!(
    "momobako.parser.font",
    "0.1.0",
    protocols = [
        "metadata.candidates.batch",
        "metadata.defaults.batch",
        "font.open",
        "font.thumbnail",
    ],
    requires = [],
    permissions = ["readRepository", "readMetadata", "writeCandidates"],
    handle_call
);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    absolute_path: PathBuf,
    output_path: PathBuf,
    #[serde(default)]
    max_edge: u32,
}

/// 插件的全部方法。解析库遇到坏文件会 panic，画到上限时也用 panic 中断，都在这里变成普通错误。
pub fn handle_call(request: PluginCallEnvelope) -> Result<Value, String> {
    match request.method.as_str() {
        "metadata.candidates.batch" => candidates_batch(request, SOURCE, |path| fields(path, path)),
        "metadata.defaults.batch" => defaults_batch_with_entry(request, wanted, |entry, path| {
            read_once(path, || fields(Path::new(&entry.path), path))
        }),
        "font.open" | "font.thumbnail" => {
            let method = request.method;
            let request = serde_json::from_value::<Request>(request.payload)
                .map_err(|error| error.to_string())?;
            let run = || match method.as_str() {
                "font.open" => open(&request),
                _ => {
                    let file = FontFile::open(&request.absolute_path)?;
                    thumbnail::draw(&file, request.max_edge, &request.output_path)
                }
            };
            catch_unwind(AssertUnwindSafe(run)).unwrap_or_else(|_| {
                eprintln!("{method} panicked on {}", request.absolute_path.display());
                Err("字体文件内容异常，解析中断".into())
            })
        }
        method => Err(format!("unsupported method: {method}")),
    }
}

/// 读出每一款的内容；解压出来的和补了名字的另写一份给宿主。
fn open(request: &Request) -> Result<Value, String> {
    let file = FontFile::open(&request.absolute_path)?;
    let file = rebuild::with_names(file, &stem(&request.absolute_path));
    let report = report::read(&file)?;
    if file.unpacked() {
        std::fs::write(&request.output_path, &*file)
            .map_err(|error| format!("解开的字体写不出来（{error}）"))?;
    }
    serde_json::to_value(report).map_err(|error| error.to_string())
}

/// 有收字数就是读过了：每次同步都会把全部文件再交来一遍。
fn wanted(entry: &DefaultsEntry) -> bool {
    let extension = entry.extension.trim_start_matches('.').to_ascii_lowercase();
    !entry.metadata.contains_key("glyphCoverage") && EXTENSIONS.contains(&extension.as_str())
}

fn stem(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default();
    stem.to_string_lossy().into_owned()
}

/// 元数据字段，集合只读第一款。`named` 是资源库里的路径，字体里没写名字时用它的文件名。
fn fields(named: &Path, file: &Path) -> Result<Map<String, Value>, String> {
    let file = FontFile::open(file)?;
    let face = file.face(0)?;
    let mut fields = Map::new();
    let family = names::first_text(&face, &[name_id::TYPOGRAPHIC_FAMILY, name_id::FAMILY]);
    put_text(
        &mut fields,
        "family",
        &family.unwrap_or_else(|| stem(named)),
    );
    let texts = [
        ("style", names::style(&face)),
        ("foundry", names::text(&face, name_id::MANUFACTURER)),
        ("license", license::license(&face)),
        ("version", names::text(&face, name_id::VERSION)),
    ];
    for (key, value) in texts {
        let value = value.unwrap_or_default();
        let value = match key {
            "version" => names::version(&value),
            _ => &value,
        };
        put_text(&mut fields, key, value);
    }
    // 有的老字体把字重写成 1 到 9。
    let weight = match u64::from(face.weight().to_number()) {
        weight @ 1..=9 => weight * 100,
        weight => weight,
    };
    put_number(&mut fields, "weight", Some(weight));
    let charset = Charset::read(&face);
    // 没有字符映射的字体照样要写一个数，不然每次同步都会再读一遍。
    let covered = match u64::from(charset.len()) {
        0 => u64::from(face.number_of_glyphs()),
        count => count,
    };
    put_number(&mut fields, "glyphCoverage", Some(covered));
    put_list(&mut fields, "scripts", sample::scripts(&charset));
    if face.is_variable() {
        fields.insert("variable".into(), json!(true));
    }
    Ok(fields)
}
