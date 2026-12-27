//! 元数据解析器共用的批处理：`metadata.candidates.batch`（用户点「读取」时交回候选）和
//! `metadata.defaults.batch`（同步时填空字段）的输入输出，以及逐个文件的错误隔离。

use std::{
    collections::{BTreeMap, HashSet},
    panic::{catch_unwind, AssertUnwindSafe},
    path::Path,
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::PluginCallEnvelope;

/// 解析器动作的方法名，和清单 `contributes.parser.action` 一致。
pub const CANDIDATES_BATCH: &str = "metadata.candidates.batch";

/// 同步时补默认元数据的方法名，和清单 `contributes.metadataDefaults.action` 一致。
pub const DEFAULTS_BATCH: &str = "metadata.defaults.batch";

#[derive(Debug, Deserialize)]
struct BatchPayload {
    entries: Vec<BatchEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BatchEntry {
    path: String,
    absolute_path: String,
}

/// 逐个文件调 `read`，按路径交回候选。
///
/// 读不出来的文件只记它自己的错误；第三方解码库遇到坏文件 panic 也一样，不影响同一批的其他文件。
/// 没有字段的文件既不算候选也不算错误。`source` 是候选的来源名，同一来源再读一次会换掉上一次的候选。
pub fn candidates_batch(
    request: PluginCallEnvelope,
    source: &str,
    read: impl Fn(&Path) -> Result<Map<String, Value>, String>,
) -> Result<Value, String> {
    if request.method != CANDIDATES_BATCH {
        return Err(format!("unsupported method: {}", request.method));
    }
    let payload: BatchPayload =
        serde_json::from_value(request.payload).map_err(|error| error.to_string())?;
    let mut candidates = BTreeMap::new();
    let mut errors = BTreeMap::new();
    for entry in payload.entries {
        let file = Path::new(&entry.absolute_path);
        let fields = catch_unwind(AssertUnwindSafe(|| read(file))).unwrap_or_else(|_| {
            eprintln!("metadata parser panicked on {}", entry.path);
            Err("文件内容异常，解析中断".to_string())
        });
        match fields {
            Ok(fields) if fields.is_empty() => {}
            Ok(fields) => {
                candidates.insert(
                    entry.path,
                    json!({ "source": source, "confidence": "文件内", "fields": fields }),
                );
            }
            Err(error) => {
                errors.insert(entry.path, error);
            }
        }
    }
    Ok(json!({ "candidatesByPath": candidates, "errorsByPath": errors }))
}

/// 一批最多读这么久。宿主单次调用限 30 秒，超时的话整批都白读，下次又停在同一批；先交回读完的，
/// 剩下的下次同步再读。
const DEFAULTS_BUDGET: Duration = Duration::from_secs(20);

#[derive(Debug, Deserialize)]
struct DefaultsPayload {
    entries: Vec<DefaultsEntry>,
}

/// 同步时交来的一个文件。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefaultsEntry {
    pub path: String,
    /// 在线条目没有本地文件。
    pub absolute_path: Option<String>,
    #[serde(default)]
    pub extension: String,
    /// 素材现有的元数据。
    #[serde(default)]
    pub metadata: Map<String, Value>,
}

/// 逐个文件调 `read`，按路径交回默认值；宿主只填素材上还空着的字段。
///
/// 每次同步都会把全部文件再交来一遍，`wanted` 说这个文件还要不要读：不认得的扩展名和已经读过的
/// 不打开，否则每次同步都要把整个库读一遍。读不出来或 panic 的文件只记日志，不影响别的文件和这次同步。
///
/// 读过但什么字段都没有的也交回一个空的：文件内容变了时，宿主靠它知道以前的字段没有了；不在答复里的
/// 算没读到，旧值留着，下次再问。
pub fn defaults_batch(
    request: PluginCallEnvelope,
    wanted: impl Fn(&DefaultsEntry) -> bool,
    read: impl Fn(&Path) -> Result<Map<String, Value>, String>,
) -> Result<Value, String> {
    defaults_batch_with_entry(request, wanted, |_, path| read(path))
}

/// 和 [`defaults_batch`] 一样，`read` 还要看资源库里的路径或扩展名时用它。
pub fn defaults_batch_with_entry(
    request: PluginCallEnvelope,
    wanted: impl Fn(&DefaultsEntry) -> bool,
    read: impl Fn(&DefaultsEntry, &Path) -> Result<Map<String, Value>, String>,
) -> Result<Value, String> {
    defaults_within(DEFAULTS_BUDGET, request, wanted, read)
}

fn defaults_within(
    budget: Duration,
    request: PluginCallEnvelope,
    wanted: impl Fn(&DefaultsEntry) -> bool,
    read: impl Fn(&DefaultsEntry, &Path) -> Result<Map<String, Value>, String>,
) -> Result<Value, String> {
    let started = Instant::now();
    if request.method != DEFAULTS_BATCH {
        return Err(format!("unsupported method: {}", request.method));
    }
    let payload: DefaultsPayload =
        serde_json::from_value(request.payload).map_err(|error| error.to_string())?;
    let mut defaults = BTreeMap::new();
    for entry in payload.entries.into_iter().filter(|entry| wanted(entry)) {
        let Some(file) = entry.absolute_path.as_deref().map(Path::new) else {
            continue;
        };
        if started.elapsed() >= budget {
            eprintln!("metadata defaults ran out of time, the rest waits for the next sync");
            break;
        }
        let fields = catch_unwind(AssertUnwindSafe(|| read(&entry, file)))
            .unwrap_or_else(|_| Err("文件内容异常，解析中断".to_string()));
        match fields {
            Ok(fields) => {
                defaults.insert(entry.path, fields);
            }
            Err(error) => eprintln!("metadata defaults skipped {}: {error}", entry.path),
        }
    }
    Ok(json!({ "defaultsByPath": defaults }))
}

/// 写一个文字字段：去掉首尾的空白和 NUL，中间的照原样，空的不写。
pub fn put_text(fields: &mut Map<String, Value>, key: &str, value: &str) {
    let value = value.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if !value.is_empty() {
        fields.insert(key.to_string(), json!(value));
    }
}

/// 写一个数字字段，0 当作没有。
pub fn put_number(fields: &mut Map<String, Value>, key: &str, value: Option<u64>) {
    if let Some(value) = value.filter(|value| *value > 0) {
        fields.insert(key.to_string(), json!(value));
    }
}

/// 一个列表字段最多留这么多项。正常文件远到不了，防的是有意造出来的文件。
const MAX_LIST: usize = 64;

/// 写一个文字列表字段，去掉重复的，只留前 [`MAX_LIST`] 项，空列表不写。
pub fn put_list(
    fields: &mut Map<String, Value>,
    key: &str,
    values: impl IntoIterator<Item = String>,
) {
    let mut seen = HashSet::new();
    let list = values
        .into_iter()
        .filter(|value| !value.is_empty() && seen.insert(value.clone()))
        .take(MAX_LIST)
        .collect::<Vec<_>>();
    if !list.is_empty() {
        fields.insert(key.to_string(), json!(list));
    }
}

/// 测试用：对 `(路径, 文件)` 跑一次批处理请求。
pub fn batch_request<'a>(
    entries: impl IntoIterator<Item = (&'a str, &'a Path)>,
) -> PluginCallEnvelope {
    let entries = entries
        .into_iter()
        .map(|(path, file)| json!({ "path": path, "absolutePath": file }))
        .collect::<Vec<_>>();
    PluginCallEnvelope {
        method: CANDIDATES_BATCH.into(),
        payload: json!({ "entries": entries }),
        runtime: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 读失败和 panic 都只算自己那个文件的错误；没有字段的文件两边都不出现。
    #[test]
    fn a_bad_file_does_not_stop_the_batch() {
        let names = ["good", "bad", "panic", "empty"];
        let request = batch_request(names.iter().map(|name| (*name, Path::new(*name))));
        let answer = candidates_batch(request, "测试", |path| match path.to_str() {
            Some("good") => {
                let mut fields = Map::new();
                put_text(&mut fields, "title", " 第一　行\0 ");
                put_text(&mut fields, "blank", "  ");
                put_number(&mut fields, "zero", Some(0));
                put_list(&mut fields, "list", ["a", "", "a"].map(String::from));
                Ok(fields)
            }
            Some("bad") => Err("坏文件".into()),
            Some("panic") => panic!("解码库崩了"),
            _ => Ok(Map::new()),
        })
        .expect("整批有结果");
        assert_eq!(
            answer["candidatesByPath"],
            json!({ "good": {
                "source": "测试", "confidence": "文件内",
                "fields": { "title": "第一　行", "list": ["a"] }
            } })
        );
        assert_eq!(answer["errorsByPath"]["bad"], "坏文件");
        assert!(answer["errorsByPath"]["panic"].is_string());
        assert_eq!(answer["errorsByPath"].as_object().map(Map::len), Some(2));
    }

    /// 不要的文件不打开，在线条目跳过，坏文件不影响别的。读过却没有字段的交回空的，和没读到分得开。
    #[test]
    fn defaults_read_only_the_wanted_files() {
        let mut request = batch_request(std::iter::empty());
        request.method = DEFAULTS_BATCH.into();
        request.payload = json!({ "entries": [
            { "path": "new", "absolutePath": "new", "extension": "jpg" },
            { "path": "read", "absolutePath": "read", "metadata": { "width": 1 } },
            { "path": "online", "absolutePath": null },
            { "path": "panic", "absolutePath": "panic" },
            { "path": "bad", "absolutePath": "bad" },
            { "path": "empty", "absolutePath": "empty" },
        ] });
        let answer = defaults_batch(
            request,
            |entry| !entry.metadata.contains_key("width"),
            |path| match path.to_str() {
                Some("new") => Ok(Map::from_iter([("width".to_string(), json!(2))])),
                Some("panic") => panic!("解码库崩了"),
                Some("bad") => Err("坏文件".into()),
                Some("empty") => Ok(Map::new()),
                other => panic!("不该打开 {other:?}"),
            },
        );
        assert_eq!(
            answer.expect("整批有结果"),
            json!({ "defaultsByPath": { "new": { "width": 2 }, "empty": {} } })
        );
    }

    /// 时间用完时交回已经读完的，不再打开后面的。
    #[test]
    fn defaults_hand_back_what_was_read_in_time() {
        let mut request = batch_request(["a", "b"].map(|name| (name, Path::new(name))));
        request.method = DEFAULTS_BATCH.into();
        let answer = defaults_within(
            Duration::from_millis(20),
            request,
            |_| true,
            |_, _| {
                std::thread::sleep(Duration::from_millis(30));
                Ok(Map::from_iter([("width".to_string(), json!(1))]))
            },
        );
        assert_eq!(
            answer.expect("有结果"),
            json!({ "defaultsByPath": { "a": { "width": 1 } } })
        );
    }
}
