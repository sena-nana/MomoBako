//! 调用 Microsoft Office 或 LibreOffice 转换，以及辅助进程的状态和关闭。

use std::sync::atomic::AtomicBool;

use office_convert_helper::{paths, run};

use super::*;

/// 一次转换的总时限。宿主等插件 30 秒，要在那之前自己停下并说明原因。
const CONVERT_LIMIT: Duration = Duration::from_secs(26);

pub(super) fn convert_with_microsoft_office(
    converter: &SelectedConverter,
    source_path: &Path,
    pdf_path: &Path,
) -> Result<(), String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (converter, source_path, pdf_path);
        return Err("Microsoft Office 转换仅支持 Windows。".to_string());
    }
    #[cfg(target_os = "windows")]
    {
        let helper_dir = pdf_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let script_path = helper_dir.join("office-convert.ps1");
        fs::write(&script_path, microsoft_office_script(converter.family)).map_err(io_error)?;
        let output = run_command(
            with_no_window(
                Command::new("powershell.exe")
                    .arg("-NoProfile")
                    .arg("-NonInteractive")
                    .arg("-ExecutionPolicy")
                    .arg("Bypass")
                    .arg("-File")
                    .arg(&script_path)
                    .arg(source_path)
                    .arg(pdf_path),
            ),
            "convert office document with Microsoft Office",
        )?;
        if !output.status.success() || !pdf_path.is_file() {
            return Err(format!(
                "Microsoft Office 转换失败：{}",
                command_output_message(&output)
            ));
        }
        Ok(())
    }
}

/// 用 LibreOffice 转换：结果先写进插件自己的目录，再放到 `pdf_path`。
///
/// 有自带的辅助进程就交给它，后台常驻一个 LibreOffice；没有就直接用命令行转一次。
pub(super) fn convert_with_libreoffice(
    runtime: &RuntimeContext,
    converter: &SelectedConverter,
    source: &SourceFile,
    pdf_path: &Path,
) -> Result<(), String> {
    fs::create_dir_all(libreoffice_helper_dir(runtime)).map_err(io_error)?;
    let output_dir = office_temp_dir(runtime).join(format!(
        "pdf-{}",
        preview_cache_temp_key(&source.path, pdf_path)
    ));
    let clean = || {
        remove_dir_all_with_warning(
            runtime,
            &output_dir,
            "conversionTempCleanupFailed",
            "Office 转换临时目录清理失败。",
        );
    };
    clean();
    fs::create_dir_all(&output_dir).map_err(io_error)?;
    let record = |phase: &str, mode: Option<&str>, error: Option<String>| {
        write_libreoffice_conversion_status(runtime, &source.path, pdf_path, phase, mode, error)
    };
    record("running", None, None)?;
    let result = run_libreoffice(runtime, &converter.executable_path, source, &output_dir)
        .and_then(|mode| {
            let generated = output_dir.join(paths::pdf_name(&source.path)?);
            if !generated.is_file() {
                return Err(format!("未找到输出文件 {}", generated.display()));
            }
            fs::copy(&generated, pdf_path).map_err(io_error)?;
            Ok(mode)
        });
    clean();
    match result {
        Ok(mode) => record("completed", mode.as_deref(), None),
        Err(error) => {
            record("failed", None, Some(error.clone()))?;
            Err(format!("LibreOffice 转换失败：{error}"))
        }
    }
}

fn run_libreoffice(
    runtime: &RuntimeContext,
    executable_path: &Path,
    source: &SourceFile,
    output_dir: &Path,
) -> Result<Option<String>, String> {
    if let Some(helper_binary) = bundled_helper_path(runtime) {
        let (pid, mode) = helper_convert(
            runtime,
            &helper_binary,
            executable_path,
            source,
            output_dir,
            CONVERT_LIMIT,
        )?;
        write_libreoffice_status(runtime, Some(pid), executable_path, true, None)?;
        return Ok(mode);
    }
    paths::check_output(output_dir, &office_temp_dir(runtime), &source.path)?;
    run::run_limited(
        &mut run::cli_convert(
            executable_path,
            &libreoffice_helper_dir(runtime).join("profile"),
            &source.path,
            output_dir,
        ),
        CONVERT_LIMIT,
        &AtomicBool::new(false),
        "LibreOffice 转换",
    )?;
    write_libreoffice_status(runtime, None, executable_path, false, None)?;
    Ok(None)
}

pub(super) fn current_libreoffice_daemon_status(
    runtime: &RuntimeContext,
) -> Result<serde_json::Value, String> {
    let mut status = read_helper_status(&libreoffice_helper_dir(runtime).join("status.json"));
    let helper = helper_runtime_status(runtime);
    let health = helper.health.as_ref();
    let live = serde_json::json!({
        "running": helper.busy || helper.pid.is_some(),
        "busy": helper.busy,
        "pid": helper.pid,
        "healthy": helper.busy || health.is_some_and(|health| health.ok),
        "helperType": helper_type_label(runtime),
        "control": { "health": "stdio", "convert": "stdio", "shutdown": "plugin-call" },
        "sofficeReady": health.map(|health| health.soffice_pid.is_some()),
        "sofficePid": health.and_then(|health| health.soffice_pid),
        "unoAvailable": health.map(|health| health.uno_available),
        "pythonValid": health.map(|health| health.python_valid),
        "pythonPath": health.and_then(|health| health.python_path.as_ref()),
    });
    if let (Some(status), serde_json::Value::Object(live)) = (status.as_object_mut(), live) {
        status.extend(live);
        if !helper.busy && helper.pid.is_none() {
            // 没有转换时不留辅助进程，这不是故障；上次转换失败的原因要留着。
            status
                .entry("error")
                .and_modify(|error| {
                    if error.is_null() {
                        *error = "LibreOffice 守护进程未运行。".into();
                    }
                })
                .or_insert_with(|| "LibreOffice 守护进程未运行。".into());
        }
    }
    Ok(status)
}

pub(super) fn shutdown_libreoffice_daemon(
    runtime: &RuntimeContext,
) -> Result<serde_json::Value, String> {
    let Some(pid) = helper_shutdown(runtime) else {
        return Ok(serde_json::json!({
            "stopped": false,
            "reason": "daemon-not-running"
        }));
    };
    Ok(serde_json::json!({
        "stopped": true,
        "pid": pid
    }))
}

/// 转换走哪种方式：自带的辅助进程，或者每次起一个 LibreOffice。
pub(super) fn helper_type_label(runtime: &RuntimeContext) -> &'static str {
    if bundled_helper_path(runtime).is_some() {
        "native-stdio"
    } else {
        "cli"
    }
}

pub(super) fn bundled_helper_path(runtime: &RuntimeContext) -> Option<PathBuf> {
    let runtime_dir = runtime.plugin_runtime_dir.as_path();
    if runtime_dir.as_os_str().is_empty() {
        return None;
    }
    let file_name = if cfg!(target_os = "windows") {
        "office-convert-helper.exe"
    } else {
        "office-convert-helper"
    };
    let candidate = runtime_dir.join(file_name);
    if candidate.is_file() {
        return Some(candidate);
    }
    None
}
