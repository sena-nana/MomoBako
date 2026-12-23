//! 元数据解析器共用的批处理：`metadata.candidates.batch` 的输入输出和逐个文件的错误隔离。

use std::{
    collections::{BTreeMap, HashSet},
    panic::{catch_unwind, AssertUnwindSafe},
    path::Path,
};

use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::PluginCallEnvelope;

/// 解析器动作的方法名，和清单 `contributes.parser.action` 一致。
pub const CANDIDATES_BATCH: &str = "metadata.candidates.batch";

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
}
