//! 导出格式插件的调用：宿主写不了的格式，交给声明了 `contributes.exporter` 的进程插件。
//!
//! 源文件和结果都只给路径，结果写在取用的暂存目录里，由 `repository/take/` 定名字和清理。

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use super::active_host;
use super::file_call::{call_for_file, FileFailure};
use super::work_folder::path_text;
use crate::services::repository::{exporter_of, ExporterContribution, NativePluginSpec};

/// 插件写的结果最多这么大。
const MAX_OUTPUT: u64 = 1024 * 1024 * 1024;

/// 一代插件里能写导出格式的，按插件编号查。
#[derive(Default)]
pub(super) struct ExporterTable(BTreeMap<String, Arc<ExporterContribution>>);

impl ExporterTable {
    pub(super) fn new(specs: &[NativePluginSpec]) -> Self {
        let mut exporters = BTreeMap::new();
        for spec in specs {
            let plugin_id = &spec.manifest.plugin_id;
            match exporter_of(&spec.manifest) {
                None => {}
                Some(Ok(exporter)) => {
                    exporters.insert(plugin_id.clone(), Arc::new(exporter));
                }
                Some(Err(reason)) => crate::app_log!(
                    "warn",
                    "plugin",
                    "exporterIgnored",
                    "导出格式插件的声明不合规则，没有用它。",
                    serde_json::json!({ "pluginId": plugin_id, "reason": reason })
                ),
            }
        }
        Self(exporters)
    }
}

/// 这个插件的导出格式声明；没装或没启用时是错误。
pub(crate) fn plugin_exporter(plugin_id: &str) -> Result<Arc<ExporterContribution>, String> {
    let exporters = active_host()?.readers().exporters();
    let exporter = exporters.0.get(plugin_id).cloned();
    exporter.ok_or_else(|| format!("写这种格式的插件没有启用：{plugin_id}"))
}

/// 让插件把一个文件写成它的格式，写到 `output`。
pub(crate) fn write_with_plugin(
    plugin_id: &str,
    exporter: &ExporterContribution,
    format: &str,
    source: &Path,
    quality: Option<u8>,
    output: &Path,
) -> Result<(), String> {
    let call = || -> Result<(), FileFailure> {
        let mut payload = serde_json::json!({
            "absolutePath": path_text(source)?,
            "format": format,
            "outputPath": path_text(output)?,
        });
        if let Some(quality) = quality {
            payload["quality"] = quality.into();
        }
        call_for_file(plugin_id, &exporter.action, payload, 0).map(drop)
    };
    call().map_err(FileFailure::into_reason)?;
    let size = fs::metadata(output)
        .map_err(|_| "插件没有写出文件".to_string())?
        .len();
    match size {
        0 => Err("插件写的文件是空的".to_string()),
        size if size > MAX_OUTPUT => Err(format!("插件写的文件太大：{size} 字节")),
        _ => Ok(()),
    }
}
