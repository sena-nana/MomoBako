//! 一条补全候选：从元数据、导入的 JSON 和插件交回的结果读出来，算出能写哪些字段。

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::backend::services::repository::{PluginManifest, writable_candidate_fields};

/// 候选对象自己的键，不算字段。
const ENVELOPE: &[&str] = &["source", "confidence", "fields", "metadata"];

/// 一条补全候选：来源、置信度和原始字段（保留 JSON 类型，应用时原样写回）。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Candidate {
    pub(super) source: String,
    pub(super) confidence: Option<String>,
    pub(super) fields: Map<String, Value>,
}

impl Candidate {
    /// 元数据里存的一条：只认对象，来源缺省是 provider，没有字段的不算。
    pub(super) fn read(value: &Value) -> Option<Self> {
        let Value::Object(object) = value else {
            return None;
        };
        let fields = candidate_fields(object);
        (!fields.is_empty()).then(|| Self {
            source: name(object.get("source")).unwrap_or_else(|| "provider".into()),
            confidence: name(object.get("confidence")),
            fields,
        })
    }

    /// 导入框里的 JSON：必须是有字段的对象，来源和置信度缺省是 manual。
    pub(super) fn imported(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("候选 JSON 为空".into());
        }
        let parsed: Value = serde_json::from_str(trimmed).map_err(|error| {
            eprintln!("Nana 候选 JSON 解析失败：{error}");
            "候选 JSON 格式不正确".to_string()
        })?;
        let Value::Object(object) = parsed else {
            return Err("候选 JSON 必须是对象".into());
        };
        let fields = candidate_fields(&object);
        if fields.is_empty() {
            return Err("候选 JSON 没有可读取字段".into());
        }
        Ok(Self {
            source: name(object.get("source")).unwrap_or_else(|| "manual".into()),
            confidence: Some(name(object.get("confidence")).unwrap_or_else(|| "manual".into())),
            fields,
        })
    }

    /// 插件抓回来的结果：`{ provider, id, sourceUrl, fetchedAt, candidate: { source, confidence, fields } }`，
    /// 没有 `candidate` 时整个结果就是候选。
    /// 来源缺省用结果里的 `provider`。没有字段时报错，不存一条空候选。
    pub(super) fn looked_up(payload: &Value) -> Result<Self, String> {
        let candidate = payload
            .get("candidate")
            .filter(|candidate| candidate.is_object())
            .unwrap_or(payload);
        let Value::Object(object) = candidate else {
            eprintln!("Nana 抓取结果不是对象：{payload}");
            return Err("抓取结果格式不正确".into());
        };
        let fields = candidate_fields(object);
        if fields.is_empty() {
            eprintln!("Nana 抓取结果没有字段：{payload}");
            return Err("抓取结果没有可读取字段".into());
        }
        let source = name(object.get("source"))
            .or_else(|| name(payload.get("provider")))
            .unwrap_or_else(|| "provider".into());
        Ok(Self {
            source,
            confidence: name(object.get("confidence")),
            fields,
        })
    }

    /// 存进 `providerCandidates` 的样子：来源、置信度（有时）和字段。
    pub(super) fn to_value(&self) -> Value {
        let mut object = Map::new();
        object.insert("source".into(), Value::String(self.source.clone()));
        if let Some(confidence) = &self.confidence {
            object.insert("confidence".into(), Value::String(confidence.clone()));
        }
        object.insert("fields".into(), Value::Object(self.fields.clone()));
        Value::Object(object)
    }

    /// 应用时写的字段和跳过的键。能写的是通用字段和启用的库类型插件声明过的字段，和后端采纳时认的一样；
    /// 没有内容的值（null、空白文字、空数组）既不写也不列：写进去只会把文件上已有的值清掉。
    pub(super) fn patch(
        &self,
        plugins: &[PluginManifest],
    ) -> (BTreeMap<String, Value>, Vec<String>) {
        let writable = writable_candidate_fields(plugins, self.fields.keys().map(String::as_str));
        let mut patch = BTreeMap::new();
        let mut skipped = Vec::new();
        for (key, value) in &self.fields {
            if !writable.contains(key.as_str()) {
                skipped.push(key.clone());
            } else if has_content(value) {
                patch.insert(key.clone(), value.clone());
            }
        }
        (patch, skipped)
    }
}

/// 候选的字段：在 `fields` 里，没有时在 `metadata` 里，都没有时就是候选对象本身；
/// 去掉候选自己的四个键。
fn candidate_fields(object: &Map<String, Value>) -> Map<String, Value> {
    let source = ["fields", "metadata"]
        .iter()
        .find_map(|key| object.get(*key).and_then(Value::as_object))
        .unwrap_or(object);
    source
        .iter()
        .filter(|(key, _)| !ENVELOPE.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

/// 来源名：去掉首尾空白的非空文字。
fn name(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn has_content(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(text) => !text.trim().is_empty(),
        Value::Array(items) => !items.is_empty(),
        _ => true,
    }
}

/// 元数据里已存的候选列表，原样保留：读 `providerCandidates`，没有时读旧键 `asmrProviderCandidates`。
pub(super) fn stored(metadata: &BTreeMap<String, Value>) -> Vec<Value> {
    let present = |key: &str| metadata.get(key).filter(|value| !value.is_null());
    match present("providerCandidates").or_else(|| present("asmrProviderCandidates")) {
        Some(Value::Array(items)) => items.clone(),
        Some(other) => {
            eprintln!("Nana 候选不是数组，追加时从空列表开始：{other}");
            Vec::new()
        }
        None => Vec::new(),
    }
}

/// 卡片上列出的候选：读得出、而且有要写的字段或跳过的键。卡片序号和「应用」按这份列表认。
pub(super) fn listed(
    metadata: &BTreeMap<String, Value>,
    plugins: &[PluginManifest],
) -> Vec<Candidate> {
    stored(metadata)
        .iter()
        .filter_map(Candidate::read)
        .filter(|candidate| {
            let (patch, skipped) = candidate.patch(plugins);
            !patch.is_empty() || !skipped.is_empty()
        })
        .collect()
}
