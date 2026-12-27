//! 预览 PDF 生成、运行时状态与自检、预览缓存清理、转换器选择与仓库缓存目录。

use std::time::Instant;

use super::*;

pub(super) fn ensure_preview_pdf(
    runtime: &RuntimeContext,
    payload: EnsurePreviewPdfPayload,
) -> Result<serde_json::Value, String> {
    let source = resolve_preview_source_path(runtime, &payload)?;
    office_convert_helper::paths::check_source(&source.path, &source.root)?;
    let source_path = &source.path;
    let extension = payload.extension.trim().to_ascii_lowercase();
    let source_metadata = fs::metadata(source_path).map_err(io_error)?;
    let source_size_bytes = payload
        .source_size_bytes
        .filter(|value| *value >= 0)
        .unwrap_or(source_metadata.len() as i64);
    let source_modified_at = payload
        .source_modified_at
        .clone()
        .or_else(|| {
            source_metadata
                .modified()
                .ok()
                .and_then(|value| system_time_to_rfc3339(value).ok())
        })
        .unwrap_or_default();
    let family = office_family_from_extension(&extension)
        .ok_or_else(|| format!("unsupported office extension: {extension}"))?;
    let mut converter = select_converter(runtime, family)?;
    let cache_dir = checked_cache_dir(&source.root, true)?.ok_or("预览缓存目录没有建出来")?;
    let key_with = |converter: &SelectedConverter| {
        preview_cache_key(
            &payload.repo_id,
            &payload.entry_path,
            source_path,
            source_size_bytes,
            &source_modified_at,
            &extension,
            converter.cache_key_label(),
            converter.version.as_deref().unwrap_or_default(),
        )
    };
    let mut cache_key = key_with(&converter);
    let mut pdf_path = cache_dir.join(format!("{cache_key}.pdf"));
    let mut cached = is_cached_pdf(&pdf_path);
    if !cached {
        let started = Instant::now();
        match convert_office_to_pdf(runtime, &converter, &source, &pdf_path, CONVERT_LIMIT) {
            Err(OfficeFailure::InUse) => {
                converter = instead_of_open_office(runtime, family)?;
                cache_key = key_with(&converter);
                pdf_path = cache_dir.join(format!("{cache_key}.pdf"));
                cached = is_cached_pdf(&pdf_path);
                if !cached {
                    // 宿主只等这么久，前面试过的时间要扣掉。
                    let left = CONVERT_LIMIT.saturating_sub(started.elapsed());
                    convert_office_to_pdf(runtime, &converter, &source, &pdf_path, left)
                        .map_err(|failure| failure.explain(family))?;
                }
            }
            done => done.map_err(|failure| failure.explain(family))?,
        }
    }
    let metadata = fs::symlink_metadata(&pdf_path).map_err(io_error)?;
    if !metadata.is_file() {
        return Err(format!("预览 PDF 不是普通文件：{}", pdf_path.display()));
    }
    let modified_at = metadata
        .modified()
        .ok()
        .map(system_time_to_rfc3339)
        .transpose()
        .map_err(time_error)?;
    Ok(serde_json::json!({
        "pdfPath": pdf_path.to_string_lossy().to_string(),
        "cached": cached,
        "converter": converter.result_label(),
        "cacheKey": cache_key,
        "mediaType": "application/pdf",
        "sizeBytes": metadata.len() as i64,
        "modifiedAt": modified_at
    }))
}

/// 用户正开着这种 Office 时改用谁：只有现成的 LibreOffice，没有就说清楚，不让人等着下载。
pub(super) fn instead_of_open_office(
    runtime: &RuntimeContext,
    family: OfficeFamily,
) -> Result<SelectedConverter, String> {
    select_ready_libreoffice(runtime, family).map_err(|error| {
        let why = OfficeFailure::InUse.explain(family);
        format!("{why}也可以装上 LibreOffice，那样不用关（{error}）")
    })
}

/// 找到要转换的文档：宿主给了路径就用它，否则按资源库里的相对路径找。
pub(super) fn resolve_preview_source_path(
    runtime: &RuntimeContext,
    payload: &EnsurePreviewPdfPayload,
) -> Result<SourceFile, String> {
    let root = repository_root_for_id(runtime, &payload.repo_id)?;
    if let Some(source_path) = payload
        .source_path
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return Ok(SourceFile {
            path: PathBuf::from(source_path),
            root,
        });
    }
    let normalized_entry_path = normalize_repository_entry_path(&payload.entry_path)?;
    Ok(SourceFile {
        path: root.join(normalized_entry_path),
        root,
    })
}

pub(super) fn normalize_repository_entry_path(path: &str) -> Result<PathBuf, String> {
    let normalized = path.trim().replace('\\', "/");
    let normalized = normalized.trim_matches('/');
    if normalized.is_empty() {
        return Err("entryPath is required".to_string());
    }
    let mut resolved = PathBuf::new();
    for segment in normalized.split('/') {
        let segment = segment.trim();
        check_path_part(segment, cfg!(windows))
            .map_err(|_| format!("invalid entryPath: {path}"))?;
        resolved.push(segment);
    }
    Ok(resolved)
}

pub(super) fn get_runtime_status(
    runtime: &RuntimeContext,
) -> Result<RuntimeStatusResponse, String> {
    let microsoft_office = detect_microsoft_office();
    let libreoffice_system = detect_system_libreoffice();
    let libreoffice_bundle = detect_bundled_libreoffice(runtime);
    let daemon_status = current_libreoffice_daemon_status(runtime)?;
    Ok(RuntimeStatusResponse {
        converter_mode: runtime.config.converter_mode.as_str().to_string(),
        microsoft_office,
        libreoffice_system,
        libreoffice_bundle,
        daemon: daemon_status,
        auto_download_libre_office: runtime.config.auto_download_libreoffice,
        bundled_download_url: DEFAULT_LIBREOFFICE_DOWNLOAD_URL.to_string(),
    })
}

pub(super) fn run_runtime_self_check(
    runtime: &RuntimeContext,
) -> Result<serde_json::Value, String> {
    let helper_dir = libreoffice_helper_dir(runtime);
    fs::create_dir_all(&helper_dir).map_err(io_error)?;
    let sample_dir = helper_dir.join("self-check");
    if sample_dir.is_dir() {
        remove_dir_all_with_warning(
            runtime,
            &sample_dir,
            "runtimeSelfCheckCleanupFailed",
            "Office 转换自检目录清理失败。",
        );
    }
    fs::create_dir_all(&sample_dir).map_err(io_error)?;
    let source_path = sample_dir.join("self-check.docx");
    let pdf_path = sample_dir.join("self-check.pdf");
    write_minimal_docx(&source_path)?;
    let converter = select_converter(runtime, OfficeFamily::Word)?;
    let source = SourceFile {
        path: source_path.clone(),
        root: sample_dir.clone(),
    };
    let started_at = OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .map_err(time_error)?;
    let result = match converter.kind {
        ConverterKind::MicrosoftOffice => {
            convert_with_microsoft_office(runtime, &converter, &source_path, &pdf_path)
                .map(|_| None)
                .map_err(|failure| failure.explain(converter.family))
        }
        ConverterKind::LibreOfficeSystem | ConverterKind::LibreOfficeBundled => {
            convert_with_libreoffice(runtime, &converter, &source, &pdf_path, CONVERT_LIMIT)
                .map(|_| latest_conversion_mode(runtime))
        }
    };
    let completed_at = OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .map_err(time_error)?;
    let duration_ms = (OffsetDateTime::now_utc()
        - OffsetDateTime::parse(&started_at, &Rfc3339).map_err(time_error)?)
    .whole_milliseconds();
    let pdf_size_bytes = fs::metadata(&pdf_path).ok().map(|value| value.len() as i64);
    let (ok, error, conversion_mode) = match result {
        Ok(mode) => (pdf_path.is_file(), None, mode),
        Err(error) => (false, Some(error), None),
    };
    write_runtime_self_check_status(
        runtime,
        serde_json::json!({
            "startedAt": started_at,
            "completedAt": completed_at,
            "durationMs": duration_ms,
            "ok": ok,
            "converter": converter.result_label(),
            "converterPath": converter.executable_path.to_string_lossy().to_string(),
            "converterVersion": converter.version.clone(),
            "conversionMode": conversion_mode,
            "samplePath": source_path.to_string_lossy().to_string(),
            "pdfPath": if ok { Some(pdf_path.to_string_lossy().to_string()) } else { None::<String> },
            "pdfSizeBytes": pdf_size_bytes,
            "error": error,
        }),
    )?;
    Ok(serde_json::json!({
        "ok": ok,
        "converter": converter.result_label(),
        "converterPath": converter.executable_path.to_string_lossy().to_string(),
        "converterVersion": converter.version.clone(),
        "conversionMode": conversion_mode,
        "samplePath": source_path.to_string_lossy().to_string(),
        "pdfPath": if ok { Some(pdf_path.to_string_lossy().to_string()) } else { None::<String> },
        "pdfSizeBytes": pdf_size_bytes,
        "durationMs": duration_ms,
        "error": error,
    }))
}

pub(super) fn detect_microsoft_office() -> ConverterStatus {
    #[cfg(test)]
    if let Some(status) = test_support::test_detect_microsoft_office() {
        return status;
    }
    for family in [
        OfficeFamily::Word,
        OfficeFamily::Spreadsheet,
        OfficeFamily::Presentation,
    ] {
        let status = detect_microsoft_office_for_family(family);
        if status.available {
            return status;
        }
    }
    ConverterStatus {
        available: false,
        path: None,
        version: None,
        reason: Some("未探测到系统 Microsoft Office 安装。".to_string()),
    }
}

pub(super) fn clear_preview_cache(
    runtime: &RuntimeContext,
    payload: ClearPreviewCachePayload,
) -> Result<serde_json::Value, String> {
    let repo_root = repository_root_for_id(runtime, &payload.repo_id)?;
    let removed = match checked_cache_dir(&repo_root, false)? {
        Some(cache_dir) => remove_files_recursively(runtime, &cache_dir)?,
        None => 0,
    };
    Ok(serde_json::json!({
        "repoId": payload.repo_id,
        "removed": removed
    }))
}

/// 按策略选择真实可执行的转换器。
pub(super) fn select_converter(
    runtime: &RuntimeContext,
    family: OfficeFamily,
) -> Result<SelectedConverter, String> {
    match runtime.config.converter_mode {
        ConverterMode::MicrosoftOffice => select_microsoft_office(family),
        ConverterMode::LibreOffice => select_libreoffice(runtime, family),
        ConverterMode::Auto => {
            if let Ok(converter) = select_microsoft_office(family) {
                return Ok(converter);
            }
            select_libreoffice(runtime, family)
        }
    }
}

pub(super) fn preview_cache_key(
    repo_id: &str,
    entry_path: &str,
    source_path: &Path,
    source_size_bytes: i64,
    source_modified_at: &str,
    extension: &str,
    converter: &str,
    converter_version: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(repo_id.as_bytes());
    hasher.update(b"\n");
    hasher.update(entry_path.as_bytes());
    hasher.update(b"\n");
    hasher.update(source_path.to_string_lossy().as_bytes());
    hasher.update(b"\n");
    hasher.update(source_size_bytes.to_string().as_bytes());
    hasher.update(b"\n");
    hasher.update(source_modified_at.as_bytes());
    hasher.update(b"\n");
    hasher.update(extension.as_bytes());
    hasher.update(b"\n");
    hasher.update(converter.as_bytes());
    hasher.update(b"\n");
    hasher.update(converter_version.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// 调用真实转换器生成 PDF。`limit` 是 LibreOffice 的时限，Microsoft Office 有自己的。
pub(super) fn convert_office_to_pdf(
    runtime: &RuntimeContext,
    converter: &SelectedConverter,
    source: &SourceFile,
    pdf_path: &Path,
    limit: Duration,
) -> Result<(), OfficeFailure> {
    refuse_protected(&source.path)?;
    match converter.kind {
        ConverterKind::MicrosoftOffice => {
            convert_with_microsoft_office(runtime, converter, &source.path, pdf_path)
        }
        ConverterKind::LibreOfficeSystem | ConverterKind::LibreOfficeBundled => Ok(
            convert_with_libreoffice(runtime, converter, source, pdf_path, limit)?,
        ),
    }
}

pub(super) fn repository_root_for_id(
    runtime: &RuntimeContext,
    repo_id: &str,
) -> Result<PathBuf, String> {
    let registry_path = runtime.service_root_dir.join(REGISTRY_FILE_NAME);
    let connection = Connection::open(&registry_path).map_err(|error| {
        format!(
            "failed to open repository registry {}: {error}",
            registry_path.display()
        )
    })?;
    let path = connection
        .query_row(
            "SELECT path FROM repositories WHERE repo_id = ?1 LIMIT 1",
            [repo_id],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("repository not found: {repo_id}"))?;
    Ok(PathBuf::from(path))
}

pub(super) fn repository_cache_dir(repo_root: &Path) -> PathBuf {
    repo_root
        .join(REPO_META_DIR)
        .join("cache")
        .join(OFFICE_CACHE_NAMESPACE)
}
