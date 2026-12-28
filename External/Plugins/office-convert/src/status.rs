//! LibreOffice 状态、最近一次转换和自检结果，写在辅助进程目录的 `status.json`。

use super::*;

pub(super) fn read_helper_status(path: &Path) -> serde_json::Value {
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| {
            serde_json::json!({
                "running": false,
                "pid": null
            })
        })
}

pub(super) fn write_libreoffice_status(
    runtime: &RuntimeContext,
    pid: Option<u32>,
    executable_path: &Path,
    running: bool,
    error: Option<String>,
) -> Result<(), String> {
    let status_path = libreoffice_helper_dir(runtime).join("status.json");
    let mut payload = read_helper_status(&status_path);
    let updated_at = OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .map_err(time_error)?;
    if let Some(object) = payload.as_object_mut() {
        object.insert("running".to_string(), serde_json::Value::Bool(running));
        object.insert(
            "pid".to_string(),
            pid.map(serde_json::Value::from)
                .unwrap_or(serde_json::Value::Null),
        );
        object.insert(
            "path".to_string(),
            serde_json::Value::String(executable_path.to_string_lossy().to_string()),
        );
        object.insert(
            "updatedAt".to_string(),
            serde_json::Value::String(updated_at),
        );
        object.insert(
            "error".to_string(),
            error
                .map(serde_json::Value::String)
                .unwrap_or(serde_json::Value::Null),
        );
    }
    fs::write(
        status_path,
        serde_json::to_string_pretty(&payload).map_err(|error| error.to_string())?,
    )
    .map_err(io_error)
}

pub(super) fn write_libreoffice_conversion_status(
    runtime: &RuntimeContext,
    source_path: &Path,
    pdf_path: &Path,
    phase: &str,
    conversion_mode: Option<&str>,
    error: Option<String>,
) -> Result<(), String> {
    let status_path = libreoffice_helper_dir(runtime).join("status.json");
    let mut status = read_helper_status(&status_path);
    let updated_at = OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .map_err(time_error)?;
    let last_convert = serde_json::json!({
        "phase": phase,
        "sourcePath": source_path.to_string_lossy().to_string(),
        "pdfPath": pdf_path.to_string_lossy().to_string(),
        "updatedAt": updated_at,
        "conversionMode": conversion_mode,
        "error": error,
    });
    let phase_error = last_convert
        .get("error")
        .cloned()
        .unwrap_or_else(|| serde_json::Value::String("LibreOffice 转换失败。".to_string()));
    if let Some(object) = status.as_object_mut() {
        object.insert("lastConvert".to_string(), last_convert);
        if phase == "failed" {
            object.insert("error".to_string(), phase_error);
        } else if phase == "completed" {
            object.insert("error".to_string(), serde_json::Value::Null);
        }
    }
    fs::write(
        status_path,
        serde_json::to_string_pretty(&status).map_err(|error| error.to_string())?,
    )
    .map_err(io_error)
}

pub(super) fn latest_conversion_mode(runtime: &RuntimeContext) -> Option<String> {
    read_helper_status(&libreoffice_helper_dir(runtime).join("status.json"))
        .get("lastConvert")
        .and_then(|value| value.get("conversionMode"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

pub(super) fn write_runtime_self_check_status(
    runtime: &RuntimeContext,
    payload: serde_json::Value,
) -> Result<(), String> {
    let status_path = libreoffice_helper_dir(runtime).join("status.json");
    let mut status = read_helper_status(&status_path);
    if let Some(object) = status.as_object_mut() {
        object.insert("lastSelfCheck".to_string(), payload);
    }
    fs::write(
        status_path,
        serde_json::to_string_pretty(&status).map_err(|error| error.to_string())?,
    )
    .map_err(io_error)
}
