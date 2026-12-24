//! 整理模板里字段的两种写法：清单和后端用字段 key（`{artist}`），界面显示和接受中文名（`{艺术家}`）。
//!
//! 日期归到年或月写成 `{拍摄时间:年}`，对应 `{shotAt:year}`；冒号全角半角都行。

use std::collections::HashMap;

use serde_json::Value;

use crate::backend::services::repository::PluginManifest;
use crate::shell::field_labels::field_label;
use crate::shell::library_kind::match_extensions;

/// 不是元数据、模板里也能用的字段。
const BUILT_IN: &[(&str, &str)] = &[("name", "文件名"), ("extension", "扩展名")];
/// 日期归到年或月。
const BUCKETS: &[(&str, &str)] = &[("year", "年"), ("month", "月")];

/// 库类型插件清单里声明的一个整理模板。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) struct OrganizeTemplate {
    /// 下拉框的值：库类型加模板 id。
    pub value: String,
    pub label: String,
    /// 用字段 key 写的模板。
    pub template: String,
}

/// 中文名怎么找回字段 key。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct FieldNames {
    by_label: HashMap<String, String>,
}

impl FieldNames {
    /// `keys` 里靠前的优先：有几个字段叫同一个名字（作者既是 `author` 也是 `creator`）时，
    /// 用正在整理的这种资源库自己的那一个。
    pub(super) fn new<'a>(keys: impl IntoIterator<Item = &'a str>) -> Self {
        let mut by_label = BUILT_IN
            .iter()
            .map(|(key, label)| (label.to_string(), key.to_string()))
            .collect::<HashMap<_, _>>();
        by_label.insert("原名".into(), "name".into());
        for key in keys {
            let label = field_label(key);
            if label != key {
                by_label
                    .entry(label.to_string())
                    .or_insert_with(|| key.to_string());
            }
        }
        Self { by_label }
    }

    /// 一个字段显示成什么。中文名认不回同一个 key 时照写 key，免得显示和实际用的不是一个。
    pub(super) fn label(&self, field: &str) -> String {
        let (key, bucket) = split(field);
        let label = BUILT_IN
            .iter()
            .find(|(name, _)| *name == key)
            .map_or_else(|| field_label(key), |(_, label)| label);
        let shown = if self.by_label.get(label).is_some_and(|found| found == key) {
            label
        } else {
            key
        };
        match bucket {
            Some(bucket) => format!("{shown}:{}", translate(BUCKETS, bucket, false)),
            None => shown.to_string(),
        }
    }

    fn key(&self, field: &str) -> Result<String, String> {
        let (name, bucket) = split(field);
        let key = match self.by_label.get(name) {
            Some(key) => key.as_str(),
            // 直接写 key 也认，第三方插件的字段没有中文名。
            None if name.is_ascii() => name,
            None => return Err(format!("没有叫“{name}”的字段")),
        };
        match bucket.map(|bucket| translate(BUCKETS, bucket, true)) {
            None => Ok(key.to_string()),
            Some(bucket) if BUCKETS.iter().any(|(id, _)| *id == bucket) => {
                Ok(format!("{key}:{bucket}"))
            }
            Some(bucket) => Err(format!("日期只能按年或月，不认识“{bucket}”")),
        }
    }

    /// 清单里的模板写成给用户看的样子。
    pub(super) fn display(&self, template: &str) -> String {
        replace_fields(template, |field| Ok(self.label(field))).unwrap_or_else(|_| template.into())
    }

    /// 用户写的模板换回字段 key。花括号没配对的原样交给后端，由它说明。
    pub(super) fn parse(&self, pattern: &str) -> Result<String, String> {
        replace_fields(pattern, |field| self.key(field))
    }
}

/// 拆出冒号后面的归并方式。
fn split(field: &str) -> (&str, Option<&str>) {
    match field.split_once([':', '：']) {
        Some((key, bucket)) => (key.trim(), Some(bucket.trim())),
        None => (field.trim(), None),
    }
}

/// 在一张（key，中文）表里换写法，找不到的原样返回。
fn translate<'a>(table: &'a [(&str, &str)], text: &'a str, to_key: bool) -> &'a str {
    table
        .iter()
        .find(|(key, label)| if to_key { *label == text } else { *key == text })
        .map_or(text, |(key, label)| if to_key { key } else { label })
}

/// 把每一处 `{…}` 里的文字换掉，其余照抄。空的花括号留给后端报错。
fn replace_fields(
    text: &str,
    replace: impl Fn(&str) -> Result<String, String>,
) -> Result<String, String> {
    let mut built = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}').map(|close| open + close) else {
            break;
        };
        let field = rest[open + 1..close].trim();
        built.push_str(&rest[..=open]);
        if !field.is_empty() {
            built.push_str(&replace(field)?);
        }
        built.push('}');
        rest = &rest[close + 1..];
    }
    built.push_str(rest);
    Ok(built)
}

/// 启用的库类型插件，它们的 `contributes.libraryKind`。
fn kinds(plugins: &[PluginManifest]) -> impl Iterator<Item = &Value> {
    plugins
        .iter()
        .filter(|plugin| plugin.enabled)
        .filter_map(|plugin| plugin.contributes.get("libraryKind"))
}

fn strings<'a>(kind: &'a Value, list: &str) -> impl Iterator<Item = &'a str> + use<'a> {
    kind.get(list)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn templates_of(kind: &Value) -> Vec<OrganizeTemplate> {
    let kind_id = kind.get("id").and_then(Value::as_str).unwrap_or_default();
    kind.get("organizeTemplates")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let text = |key: &str| item.get(key).and_then(Value::as_str);
            let template = (|| {
                Some(OrganizeTemplate {
                    value: format!("{kind_id}/{}", text("id")?),
                    label: text("label")?.to_string(),
                    template: text("template")?.to_string(),
                })
            })();
            if template.is_none() {
                eprintln!("Nana 库类型 {kind_id} 的整理模板缺少 id、label 或 template：{item}");
            }
            template
        })
        .collect()
}

/// 选中的文件里，一个文件的扩展名和它有值的字段。
pub(super) struct FileFacts<'a> {
    pub extension: Option<&'a str>,
    pub fields: Vec<&'a str>,
}

/// 能用的模板和字段名，最像选中文件的那种资源库排在最前。
///
/// 按扩展名认：哪一种类型认得的文件最多就用哪一种，一样多时看它声明的字段有几个有值，再一样取插件列表里靠前的。
pub(super) fn templates_for(
    plugins: &[PluginManifest],
    files: &[FileFacts<'_>],
) -> (Vec<OrganizeTemplate>, FieldNames) {
    let mut ranked = kinds(plugins)
        .map(|kind| {
            let extensions = match_extensions(kind);
            let fields = strings(kind, "fields").collect::<Vec<_>>();
            let known = files
                .iter()
                .filter(|file| {
                    file.extension.is_some_and(|extension| {
                        extensions
                            .iter()
                            .any(|item| item.eq_ignore_ascii_case(extension))
                    })
                })
                .count();
            let filled = files
                .iter()
                .flat_map(|file| file.fields.iter())
                .filter(|field| fields.contains(field))
                .count();
            ((known, filled), kind)
        })
        .collect::<Vec<_>>();
    ranked.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    let templates = ranked
        .iter()
        .flat_map(|(_, kind)| templates_of(kind))
        .collect();
    // 有模板的类型才说得上「正在整理的这种资源库」，它的字段先占中文名。
    let (with, without): (Vec<_>, Vec<_>) = ranked
        .iter()
        .map(|(_, kind)| *kind)
        .partition(|kind| kind.get("organizeTemplates").is_some());
    let names = FieldNames::new(
        with.into_iter()
            .chain(without)
            .flat_map(|kind| strings(kind, "fields"))
            .chain(files.iter().flat_map(|file| file.fields.iter().copied())),
    );
    (templates, names)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 中文名和 key 能来回换，日期归并、重名字段、第三方字段和认不出的名字都对。
    #[test]
    fn labels_and_keys_round_trip() {
        let names = FieldNames::new(["artist", "author", "shotAt", "creator"]);
        let keys = "照片/{artist}/{shotAt:year}/{author} {creator} {name}";
        let shown = names.display(keys);
        assert_eq!(
            shown,
            "照片/{艺术家}/{拍摄时间:年}/{作者} {creator} {文件名}"
        );
        assert_eq!(names.parse(&shown).as_deref(), Ok(keys));
        assert_eq!(
            names
                .parse("{ 拍摄时间：月 }/{原名}/{vendorKey}")
                .as_deref(),
            Ok("{shotAt:month}/{name}/{vendorKey}")
        );
        assert_eq!(names.parse("{歌手}"), Err("没有叫“歌手”的字段".to_string()));
        assert!(names.parse("{拍摄时间:日}").is_err());
        assert_eq!(names.parse("a{艺术家").as_deref(), Ok("a{艺术家"));
    }

    /// 内置清单里的模板都能换成中文显示，再原样换回来。
    #[test]
    fn bundled_templates_show_chinese_names() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../External/Plugins");
        let mut seen = 0;
        for kind in ["audio", "image", "video", "ebook", "manga"] {
            let path = root.join(format!("library-{kind}/manifest.json"));
            let text = std::fs::read_to_string(path).expect("清单");
            let manifest: Value = serde_json::from_str(&text).expect("清单 JSON");
            let kind = &manifest["contributes"]["libraryKind"];
            let names = FieldNames::new(strings(kind, "fields"));
            for template in templates_of(kind) {
                let shown = names.display(&template.template);
                let fields = shown
                    .split('{')
                    .skip(1)
                    .filter_map(|part| part.split('}').next());
                for field in fields {
                    assert!(!field.is_ascii(), "{shown} 里的 {field} 没有中文名");
                }
                assert_eq!(names.parse(&shown), Ok(template.template));
                seen += 1;
            }
        }
        assert!(seen >= 5);
    }
}
