//! 清单 `contributes.exporter`：插件能写的导出格式。

use super::*;

/// 宿主自己写的格式，插件不能占用。
const HOST_FORMATS: &[&str] = &["png", "jpeg", "jpg", "webp", "bmp"];

/// 清单 `contributes.exporter` 的内容，扩展名已经规整成小写、不带点。
#[derive(Clone)]
pub(crate) struct ExporterContribution {
    pub(crate) action: String,
    /// 插件读得懂的源文件。
    pub(crate) extensions: Vec<String>,
    pub(crate) formats: Vec<ExportFormat>,
}

/// 一种导出格式。桌面端「存成」的菜单和后端的调用都从这里取。
#[derive(Debug, Clone, PartialEq)]
pub struct ExportFormat {
    pub plugin_id: String,
    pub id: String,
    pub label: String,
    pub extension: String,
    /// 问不问画质。
    pub quality: bool,
}

/// 读导出格式的声明。没有声明时为空；不合规则时说明为什么不用它。
pub(crate) fn exporter_of(
    manifest: &PluginManifest,
) -> Option<Result<ExporterContribution, String>> {
    let declared = manifest.contributes.get("exporter")?;
    let action = declared_text(declared, "action");
    let extensions = declared_extensions(declared, "extensions");
    let formats = read_formats(manifest, declared);
    let missing = action.is_empty()
        || extensions.is_empty()
        || formats.as_ref().is_ok_and(|formats| formats.is_empty());
    let checked = check_file_handler(
        manifest,
        "导出格式",
        missing.then_some("action、extensions 或 formats"),
    );
    Some(checked.and(formats).map(|formats| ExporterContribution {
        action,
        extensions,
        formats,
    }))
}

fn read_formats(
    manifest: &PluginManifest,
    declared: &serde_json::Value,
) -> Result<Vec<ExportFormat>, String> {
    let refused = |reason: String| {
        format!(
            "「{}」声明了导出格式，但{reason}，没有用它。",
            manifest.name
        )
    };
    let plain = |text: &str| {
        !text.is_empty()
            && text.len() <= 16
            && text
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    };
    let mut formats = Vec::<ExportFormat>::new();
    let listed = declared
        .get("formats")
        .and_then(|formats| formats.as_array());
    for one in listed.into_iter().flatten() {
        let format = ExportFormat {
            plugin_id: manifest.plugin_id.clone(),
            id: declared_text(one, "id"),
            label: declared_text(one, "label"),
            extension: declared_text(one, "extension")
                .trim_start_matches('.')
                .to_string(),
            quality: one.get("quality") == Some(&serde_json::Value::Bool(true)),
        };
        if !plain(&format.id) || !plain(&format.extension) || format.label.is_empty() {
            return Err(refused(format!(
                "格式「{}」的 id、label 或 extension 不合规则",
                format.id
            )));
        }
        if HOST_FORMATS.contains(&format.id.as_str()) {
            return Err(refused(format!("{} 由宿主自己写", format.id)));
        }
        if formats.iter().any(|known| known.id == format.id) {
            return Err(refused(format!("格式 {} 写了两次", format.id)));
        }
        formats.push(format);
    }
    Ok(formats)
}

/// 装着并且能用的插件给出的全部导出格式。
pub fn export_formats(manifests: &[PluginManifest]) -> Vec<ExportFormat> {
    manifests
        .iter()
        .filter(|manifest| manifest.enabled)
        .filter_map(|manifest| exporter_of(manifest)?.ok())
        .flat_map(|exporter| exporter.formats)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(exporter: serde_json::Value) -> Result<ExporterContribution, String> {
        let manifest = serde_json::from_value::<PluginManifest>(json!({
            "pluginId": "user.exporter", "name": "多几种格式", "version": "1", "kind": "service",
            "category": "service", "description": "", "capabilities": [], "enabled": true,
            "sdk": "backend", "entry": {}, "source": "user", "runtime": "process",
            "permissions": ["readRepository"], "requires": [], "optional": [],
            "contributes": { "exporter": exporter }, "compat": { "sdkVersion": "1" },
            "status": "ready",
        }))
        .unwrap();
        exporter_of(&manifest).unwrap()
    }

    #[test]
    fn formats_are_checked_before_they_are_offered() {
        let format = json!({ "id": "tiff", "label": "TIFF", "extension": ".tif" });
        let good = json!({ "action": "image.encode", "extensions": [".PNG"], "formats": [format] });
        let exporter = read(good.clone()).unwrap();
        assert_eq!(exporter.extensions, ["png"]);
        assert_eq!(exporter.formats[0].extension, "tif");
        assert!(!exporter.formats[0].quality);

        let broken = |formats: serde_json::Value| {
            let mut exporter = good.clone();
            exporter["formats"] = formats;
            read(exporter).err().unwrap()
        };
        assert!(broken(json!([])).contains("没有写"));
        assert!(broken(json!([format, format])).contains("两次"));
        let taken = json!([{ "id": "jpeg", "label": "JPEG", "extension": "jpg" }]);
        assert!(broken(taken).contains("宿主自己写"));
        let outside = json!([{ "id": "x", "label": "X", "extension": "../x" }]);
        assert!(broken(outside).contains("不合规则"));
    }
}
