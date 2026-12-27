//! External asset import flows shared by the loopback API and repository state facade.

use super::*;

/// 浏览器扩展报上来的编号。
const BROWSER_CLIENT_ID: &str = "momobako.external-browser-client";

fn log_external_assets(action: &str, message: &str, context: serde_json::Value) {
    crate::app_log!(
        "warn",
        "repository.externalAssets",
        action,
        message,
        context
    );
}

/// 一次最多收几件。
pub(super) const MAX_EXTERNAL_ITEMS: usize = 100;
/// 下载放在服务目录的这个文件夹里，一次请求一个子文件夹。
const STAGING_DIR: &str = "external-imports";

/// 收不收由来请求的那一头说了算。
pub(crate) trait ExternalGate {
    /// 入库的凭据，留到入库结束。
    type Permit;
    /// 下载途中问的：还要不要接着下。
    fn wanted(&self) -> Result<(), ExternalRequestError>;
    /// 下载完问一次：拿到写锁、确认还能收才放行。
    fn admit(&self) -> Result<Self::Permit, ExternalRequestError>;
}

/// 清掉以前留下的下载：程序在下载途中被结束时没有机会删。只能在没有下载时调用。
pub(super) fn clear_external_staging(root: &Path) -> Result<(), String> {
    match fs::remove_dir_all(root.join(STAGING_DIR)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
        _ => Ok(()),
    }
}

/// 先把每一件下载到临时目录，再经 `gate` 放行一起入库。
///
/// 下载可能很久，写锁由 `gate` 在下载完以后才拿；它不放行时下载好的全部作废。
pub(super) fn add_external_assets<Gate: ExternalGate>(
    state: &RepositoryState,
    request_id: String,
    request: ExternalAddAssetRequest,
    gate: &Gate,
) -> ExternalAddAssetResponse {
    let total = request.items.len();
    let mut imported = Vec::new();
    let mut failed = Vec::new();

    let refused = match total {
        0 => Some(("invalidInput", "items cannot be empty".to_string())),
        total if total > MAX_EXTERNAL_ITEMS => Some((
            "tooManyItems",
            format!("at most {MAX_EXTERNAL_ITEMS} items per request"),
        )),
        _ => None,
    };
    if let Some((code, message)) = refused {
        log_external_assets(
            "importRejected",
            "外部资源导入请求被拒绝。",
            serde_json::json!({
                "requestId": request_id.as_str(),
                "repoId": request.repo_id.as_str(),
                "code": code,
                "message": message.as_str(),
                "total": total,
            }),
        );
        failed.push(external_failure(0, code, message, false, None));
        return external_add_asset_response(request_id, imported, failed, total);
    }

    let context = match external_asset_import_context(state, &request_id, &request) {
        Ok(context) => context,
        Err(error) => {
            log_external_assets(
                "contextCreateFailed",
                "外部资源导入上下文创建失败。",
                serde_json::json!({
                    "requestId": request_id.as_str(),
                    "repoId": request.repo_id.as_str(),
                    "code": error.code,
                    "message": error.message.as_str(),
                    "retryable": error.retryable,
                    "total": total,
                }),
            );
            failed.extend((0..total).map(|item_index| {
                external_failure(
                    item_index,
                    error.code,
                    error.message.clone(),
                    error.retryable,
                    None,
                )
            }));
            return external_add_asset_response(request_id, imported, failed, total);
        }
    };

    let mut staged_assets = Vec::<PlannedExternalAsset>::new();
    let mut planned_targets = HashSet::<String>::new();
    let wanted = || gate.wanted();
    let mut download = ExternalDownload::new(DownloadLimits::default(), &wanted);

    for (item_index, item) in request.items.iter().enumerate() {
        let staged = stage_external_asset_item(
            item_index,
            item,
            &context,
            &mut planned_targets,
            &mut download,
        );
        match staged {
            Ok(staged) => staged_assets.push(staged),
            Err(failure) => failed.push(failure),
        }
    }

    let permit = if staged_assets.is_empty() {
        None
    } else {
        match gate.admit() {
            Ok(permit) => Some(permit),
            Err(error) => {
                failed.extend(staged_assets.drain(..).map(|asset| {
                    external_failure(
                        asset.item_index,
                        error.code,
                        error.message.clone(),
                        error.retryable,
                        None,
                    )
                }));
                None
            }
        }
    };
    // 下载期间那个文件夹里可能多了同名的，只剔掉重名的几件，别的照收。
    staged_assets.retain(|asset| {
        let free = asset.name_is_free(&context);
        if !free {
            failed.push(asset.duplicate());
        }
        free
    });
    if permit.is_some() && !staged_assets.is_empty() {
        let source_paths = staged_assets
            .iter()
            .map(|asset| asset.source_path.clone())
            .collect::<Vec<_>>();
        let metadata_by_target_path = staged_assets
            .iter()
            .filter_map(|asset| {
                asset
                    .metadata
                    .as_ref()
                    .map(|metadata| (asset.target_path.clone(), metadata.clone()))
            })
            .collect::<BTreeMap<_, _>>();
        let import_result = import_external_files(
            state,
            &request,
            FileImportRequest {
                repo_id: request.repo_id.clone(),
                parent_path: Some(context.parent_path.clone()),
                source_paths,
                skip_existing: false,
            },
        );
        match import_result {
            Ok(()) => {
                if let Err(error) = apply_external_asset_metadata(
                    state,
                    &request.repo_id,
                    &metadata_by_target_path,
                    request.client.as_ref(),
                ) {
                    failed.extend(staged_assets.iter().map(|asset| {
                        external_failure(
                            asset.item_index,
                            "internalError",
                            error.clone(),
                            true,
                            None,
                        )
                    }));
                } else {
                    for asset in staged_assets {
                        imported.push(ExternalImportedAsset {
                            item_index: asset.item_index,
                            asset_id: Some(asset_id_for_path(&request.repo_id, &asset.target_path)),
                            path: asset.target_path,
                        });
                    }
                }
            }
            Err(error) => {
                let code = external_import_error_code(&error);
                failed.extend(staged_assets.iter().map(|asset| {
                    external_failure(asset.item_index, code, error.clone(), false, None)
                }));
            }
        }
    }

    drop(permit);

    if let Err(error) = fs::remove_dir_all(&context.staging_root) {
        log_external_assets(
            "stagingCleanupFailed",
            "外部资源导入临时目录清理失败。",
            serde_json::json!({
                "requestId": request_id.as_str(),
                "path": context.staging_root.to_string_lossy().to_string(),
                "error": error.to_string(),
            }),
        );
    }
    let response = external_add_asset_response(request_id, imported, failed, total);
    if response.status == "failed" || !response.failed.is_empty() {
        log_external_assets(
            "importCompletedWithFailures",
            "外部资源导入存在失败项。",
            serde_json::json!({
                "requestId": response.request_id.as_str(),
                "repoId": request.repo_id.as_str(),
                "status": response.status.as_str(),
                "total": response.summary.total,
                "imported": response.imported.len(),
                "failed": response.failed.len(),
            }),
        );
    } else {
        crate::app_log!(
            "info",
            "repository.externalAssets",
            "importCompleted",
            "外部资源导入完成。",
            serde_json::json!({
                "requestId": response.request_id.as_str(),
                "repoId": request.repo_id.as_str(),
                "total": response.summary.total,
                "imported": response.imported.len(),
            })
        );
    }
    response
}

/// 导入，整批登记成一件事，写明是谁收的、从哪个网站来。
fn import_external_files(
    state: &RepositoryState,
    request: &ExternalAddAssetRequest,
    files: FileImportRequest,
) -> Result<(), String> {
    let client = request.client.as_ref();
    let id = client.and_then(|client| client.id.as_deref());
    let name = client
        .and_then(|client| client.name.as_deref())
        .or(id)
        .unwrap_or("别的程序")
        .to_string();
    let (origin, who) = match id {
        Some(BROWSER_CLIENT_ID) => (Origin::extension(), "浏览器扩展".to_string()),
        _ => (Origin::app(&name), name),
    };
    let mut operation = Operation::begin(
        state,
        &request.repo_id,
        origin,
        OperationKind::Import,
        move |count| format!("{who}收进来 {count} 项"),
    )?;
    browser::import_into(&mut operation, files, &NeverCancelled)?;
    operation.finish(source_site(request)).map(|_| ())
}

/// 全都来自同一个网站时说出是哪个。
fn source_site(request: &ExternalAddAssetRequest) -> Option<String> {
    let mut hosts = request.items.iter().map(|item| {
        // 扩展会报是在哪个网页上看到的；图片自己的地址常常在别的域名上。
        let page = item
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.get("originReferrer"))
            .and_then(serde_json::Value::as_str)
            .and_then(url_host);
        page.or_else(|| url_host(item.url.as_deref()?))
    });
    let first = hosts.next()??;
    hosts
        .all(|host| host.as_deref() == Some(first.as_str()))
        .then(|| format!("来自 {first}"))
}

/// 网址里的域名，不带用户名、端口和开头的 `www.`。
fn url_host(url: &str) -> Option<String> {
    let (_, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?.split(':').next()?;
    let host = host.strip_prefix("www.").unwrap_or(host);
    (!host.is_empty()).then(|| host.to_lowercase())
}

fn external_asset_import_context(
    state: &RepositoryState,
    request_id: &str,
    request: &ExternalAddAssetRequest,
) -> Result<ExternalAssetImportContext, ExternalRequestError> {
    if let Err(error) = state.ensure_initialized() {
        return Err(ExternalRequestError {
            code: "notReady",
            message: error,
            retryable: true,
        });
    }

    let repo = state
        .load_repository_record(&request.repo_id)
        .map_err(|error| {
            let code = if error.contains("repository not found") {
                "repoNotFound"
            } else {
                "internalError"
            };
            ExternalRequestError {
                code,
                message: error,
                retryable: false,
            }
        })?;
    if repo.summary.status != "ready" {
        return Err(ExternalRequestError {
            code: "repoUnavailable",
            message: format!("repository is not ready: {}", repo.summary.status),
            retryable: true,
        });
    }
    if let Err(error) =
        ensure_repository_supports_local_write_access(&repo, "adding external assets")
    {
        return Err(ExternalRequestError {
            code: "unsupportedRepositoryBackend",
            message: error,
            retryable: false,
        });
    }

    let repo_root = PathBuf::from(&repo.summary.path);
    let parent_path = normalize_directory_path(request.parent_path.as_deref().unwrap_or_default())
        .map_err(|error| ExternalRequestError {
            code: "invalidTargetPath",
            message: error,
            retryable: false,
        })?;
    let target_dir = match resolve_repository_relative_path(&repo_root, &parent_path) {
        Ok(value) if value.exists() && value.is_dir() => value,
        Ok(_) => {
            return Err(ExternalRequestError {
                code: "invalidTargetPath",
                message: format!("directory not found: {parent_path}"),
                retryable: false,
            });
        }
        Err(error) => {
            return Err(ExternalRequestError {
                code: "invalidTargetPath",
                message: error,
                retryable: false,
            });
        }
    };

    if reaches_internal_dir(&repo_root, &target_dir) {
        return Err(ExternalRequestError {
            code: "invalidTargetPath",
            message: "internal repository directory is reserved".to_string(),
            retryable: false,
        });
    }

    let staging_root = state
        .root
        .join(STAGING_DIR)
        .join(sanitize_external_component(request_id));
    fs::create_dir_all(&staging_root)
        .map_err(io_error)
        .map_err(|error| ExternalRequestError {
            code: "internalError",
            message: error,
            retryable: true,
        })?;

    Ok(ExternalAssetImportContext {
        parent_path,
        target_dir,
        staging_root,
    })
}

fn apply_external_asset_metadata(
    state: &RepositoryState,
    repo_id: &str,
    metadata_by_path: &BTreeMap<String, BTreeMap<String, serde_json::Value>>,
    client: Option<&ExternalAddAssetClient>,
) -> Result<(), String> {
    if metadata_by_path.is_empty() {
        return Ok(());
    }
    let repo = state.load_repository_record(repo_id)?;
    let mut connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let tx = connection.transaction().map_err(db_error)?;
    let source = external_metadata_source(client);
    for (path, metadata) in metadata_by_path {
        let asset_id = tx
            .query_row(
                "SELECT asset_id FROM assets WHERE repo_id = ?1 AND path = ?2 AND status != 'deleted'",
                params![repo_id, path],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(db_error)?
            .ok_or_else(|| format!("imported asset not found: {path}"))?;
        update_metadata_for_asset_in_transaction(&tx, repo_id, &asset_id, metadata, &source)
            .map_err(db_error)?;
    }
    tx.commit().map_err(db_error)?;
    Ok(())
}
