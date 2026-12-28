//! 取用的设置：每种扩展名平时用什么打开，导出时上次选的格式、大小、去处和名字。
//!
//! 写坏的那一条跳过并记日志，不连累别的设置。

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::backend::services::repository::TakeNaming;

/// 一种文件平时用的软件。没有记的就是系统默认的。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsualApp {
    /// 见 `open_with.rs` 的编号。
    pub id: String,
    pub name: String,
}

/// 上次导出时怎么选的。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportChoices {
    /// 没有时照原来的格式。
    pub format: Option<String>,
    /// 格式是哪个插件的，宿主自己的没有。
    pub plugin_id: Option<String>,
    pub max_edge: Option<u32>,
    pub quality: u8,
    /// 放到哪个文件夹，或者写成哪个压缩包。还没选过时没有。
    pub place: Option<String>,
    /// `place` 是压缩包。
    pub archive: bool,
    pub naming: TakeNaming,
    /// 带不带标签和备注这些信息。
    pub metadata: bool,
}

impl Default for ExportChoices {
    fn default() -> Self {
        Self {
            format: None,
            plugin_id: None,
            max_edge: None,
            quality: 85,
            place: None,
            archive: false,
            naming: TakeNaming::Original,
            metadata: false,
        }
    }
}

impl ExportChoices {
    pub(super) fn json(&self) -> Value {
        json!({
            "format": self.format,
            "pluginId": self.plugin_id,
            "maxEdge": self.max_edge,
            "quality": self.quality,
            "place": self.place,
            "archive": self.archive,
            "naming": naming_text(self.naming),
            "metadata": self.metadata,
        })
    }

    pub(super) fn read(value: &Value) -> Self {
        let defaults = Self::default();
        let text = |key: &str| {
            let text = value.get(key).and_then(Value::as_str);
            text.filter(|text| !text.is_empty()).map(str::to_string)
        };
        let number = |key: &str| value.get(key).and_then(Value::as_u64);
        let flag = |key: &str| value.get(key).and_then(Value::as_bool) == Some(true);
        let quality = number("quality").and_then(|quality| u8::try_from(quality).ok());
        Self {
            format: text("format"),
            plugin_id: text("pluginId"),
            max_edge: number("maxEdge")
                .and_then(|edge| u32::try_from(edge).ok())
                .filter(|edge| *edge > 0),
            quality: quality
                .filter(|quality| (1..=100).contains(quality))
                .unwrap_or(defaults.quality),
            place: text("place"),
            archive: flag("archive"),
            naming: match text("naming").as_deref() {
                Some("numbered") => TakeNaming::Numbered,
                Some("numberedOriginal") => TakeNaming::NumberedOriginal,
                _ => TakeNaming::Original,
            },
            metadata: flag("metadata"),
        }
    }
}

fn naming_text(naming: TakeNaming) -> &'static str {
    match naming {
        TakeNaming::Original => "original",
        TakeNaming::Numbered => "numbered",
        TakeNaming::NumberedOriginal => "numberedOriginal",
    }
}

pub(super) fn apps_json(apps: &BTreeMap<String, UsualApp>) -> Value {
    let entries = apps
        .iter()
        .map(|(extension, app)| (extension.clone(), json!({"id": app.id, "name": app.name})));
    Value::Object(entries.collect())
}

pub(super) fn read_apps(value: &Value) -> BTreeMap<String, UsualApp> {
    let Some(entries) = value.as_object() else {
        eprintln!("Nana 应用设置里的 openWith 不是对象，按没记过算");
        return BTreeMap::new();
    };
    let read = |(extension, app): (&String, &Value)| {
        let text = |key: &str| {
            let text = app.get(key).and_then(Value::as_str);
            text.filter(|text| !text.is_empty()).map(str::to_string)
        };
        let Some((id, name)) = text("id").zip(text("name")) else {
            eprintln!("Nana 应用设置里 {extension} 用什么打开读不懂，跳过");
            return None;
        };
        Some((extension.clone(), UsualApp { id, name }))
    };
    entries.iter().filter_map(read).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_and_apps_round_trip() {
        let choices = ExportChoices {
            format: Some("tiff".into()),
            plugin_id: Some("decoder-image".into()),
            max_edge: Some(2000),
            quality: 60,
            place: Some("D:\\交付.zip".into()),
            archive: true,
            naming: TakeNaming::NumberedOriginal,
            metadata: true,
        };
        assert_eq!(ExportChoices::read(&choices.json()), choices);
        let app = UsualApp {
            id: "handler:C:\\ps.exe".into(),
            name: "Photoshop".into(),
        };
        let apps = BTreeMap::from([("png".to_string(), app)]);
        assert_eq!(read_apps(&apps_json(&apps)), apps);
    }

    /// 写坏的数字和条目退回默认，别的照读。
    #[test]
    fn broken_entries_fall_back() {
        let read = ExportChoices::read(&json!({"quality": 900, "maxEdge": -1, "archive": true}));
        assert_eq!(
            (read.quality, read.max_edge, read.archive),
            (85, None, true)
        );
        let apps = read_apps(&json!({"png": 7, "jpg": {"id": "default", "name": "画图"}}));
        assert_eq!(apps.len(), 1);
        assert!(read_apps(&json!([])).is_empty());
    }
}
