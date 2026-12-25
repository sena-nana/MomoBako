//! Parser 默认元数据批处理与来源字段安全投影。

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use super::*;
use crate::services::logging::write_log;
use crate::services::plugin_error::{ends_process, is_host_error, is_permission_denied};

/// 为全量或增量同步发现的文件构造安全批量输入并调用 Parser。
pub(super) fn metadata_defaults_for_files(
    service_root: &Path,
    files: &[DiscoveredFile],
    existing_metadata_by_path: &BTreeMap<String, BTreeMap<String, serde_json::Value>>,
    source_metadata_keys: &[String],
    cancellation: &dyn CancellationCheck,
) -> Result<BTreeMap<String, BTreeMap<String, serde_json::Value>>, String> {
    let entries = files
        .iter()
        .map(|file| MetadataDefaultsBatchEntry {
            path: file.relative_path.clone(),
            absolute_path: file
                .absolute_path
                .as_ref()
                .filter(|_| !file.is_virtual)
                .map(|path| path.to_string_lossy().into_owned()),
            name: file.filename.clone(),
            extension: file.extension.clone(),
            kind: "file".to_string(),
            provider_id: file.provider_id.clone(),
            provider_item_id: file.provider_item_id.clone(),
            source_metadata: project_source_metadata(
                file.source_payload.as_ref(),
                source_metadata_keys,
            ),
            metadata: existing_metadata_by_path.get(&file.relative_path).cloned(),
        })
        .collect::<Vec<_>>();
    metadata_defaults_for_entries(service_root, entries, cancellation)
}

/// 为分页来源条目计算默认元数据，输入只包含 Source 清单允许公开的来源字段。
pub(super) fn metadata_defaults_for_file_system_entries(
    service_root: &Path,
    entries: &[FileSystemEntry],
    existing_metadata_by_path: &BTreeMap<String, BTreeMap<String, serde_json::Value>>,
    source_metadata_keys: &[String],
) -> Result<BTreeMap<String, BTreeMap<String, serde_json::Value>>, String> {
    let entries = entries
        .iter()
        .map(|entry| MetadataDefaultsBatchEntry {
            path: entry.path.clone(),
            // 分页来源的条目都在线上，没有本地文件。
            absolute_path: None,
            name: entry.name.clone(),
            extension: entry.extension.clone().unwrap_or_default(),
            kind: match entry.kind {
                FileSystemEntryKind::Directory => "directory",
                FileSystemEntryKind::File => "file",
            }
            .to_string(),
            provider_id: entry.provider_id.clone(),
            provider_item_id: entry.provider_item_id.clone(),
            source_metadata: project_source_metadata(
                entry.source_payload.as_ref(),
                source_metadata_keys,
            ),
            metadata: existing_metadata_by_path.get(&entry.path).cloned(),
        })
        .collect::<Vec<_>>();
    metadata_defaults_for_entries(service_root, entries, &NeverCancelled)
}

/// 一次交给插件多少个文件。插件可能要逐个打开文件，整个库一次交过去会超过单次调用的时限。
const DEFAULTS_BATCH: usize = 64;

/// 十分钟里同一个插件最多被这么多个文件弄坏。每个要算两次失败（整批一次、单个一次），宿主在十分钟里
/// 第六次失败就不再重启它，打开文件和缩略图也跟着用不了，所以给它留余量。
const MAX_BROKEN_FILES: usize = 2;
const BROKEN_WINDOW: Duration = Duration::from_secs(600);

/// 让插件超时或崩溃的文件：插件、绝对路径、大小和修改时间，和什么时候弄坏的。文件没变时不再交给它，
/// 应用重启后再试一次。
type BrokenFile = (String, String, u64, Option<SystemTime>);
static BROKEN_FILES: LazyLock<Mutex<HashMap<BrokenFile, Instant>>> = LazyLock::new(Mutex::default);

/// 依次合并可用 Parser 的返回值，并丢弃不属于本批次的路径。每批之间可以取消。
///
/// 默认值只是锦上添花：插件答不上来时记日志，文件照样入库。只有取消会往外抛。
fn metadata_defaults_for_entries(
    service_root: &Path,
    entries: Vec<MetadataDefaultsBatchEntry>,
    cancellation: &dyn CancellationCheck,
) -> Result<BTreeMap<String, BTreeMap<String, serde_json::Value>>, String> {
    if entries.is_empty() {
        return Ok(BTreeMap::new());
    }

    let registry = plugin_catalog(service_root);
    let mut defaults_by_path = BTreeMap::new();
    for (plugin_id, action) in registry.metadata_default_providers() {
        let ask = |batch: &[&MetadataDefaultsBatchEntry]| {
            let payload = serde_json::json!({ "entries": batch });
            // 上一个文件弄崩了插件时等它重新启动，不能算到下一个文件头上。
            let response = wait_out_backoff(|| registry.call(&plugin_id, &action, payload.clone()));
            let answer = response.and_then(|response| {
                serde_json::from_value::<MetadataDefaultsBatchResponse>(response)
                    .map_err(|error| error.to_string())
            });
            answer.inspect_err(|error| {
                // 没有权限的插件只是不提供默认值，不能挡住同步；原因已由权限检查记进日志。
                if !is_permission_denied(error) {
                    log_metadata_defaults_error(&plugin_id, &action, error);
                }
            })
        };
        let entries = entries.iter();
        let entries = entries.filter(|entry| !is_broken_file(&plugin_id, entry));
        let entries = entries.collect::<Vec<_>>();
        let left = MAX_BROKEN_FILES.saturating_sub(lately_broken(&plugin_id));
        if left == 0 {
            let reason = "刚连着被几个文件弄坏，这次同步先不问它";
            log_metadata_defaults_error(&plugin_id, &action, reason);
            continue;
        }
        let broken = |entry: &_| remember_broken_file(&plugin_id, entry);
        ask_in_batches(
            &entries,
            left,
            ask,
            broken,
            cancellation,
            &mut defaults_by_path,
        )?;
    }
    Ok(defaults_by_path)
}

/// 分批问一个插件，让它超时或崩溃的文件一查出来就交给 `broken`，中途取消也不会白查。
///
/// 算法：一批出错多半是里面某个文件的事，这一批改成一个一个问，其余文件照样拿到资料；单个也出错的就是
/// 那个文件，出错满 `most` 个时停下，剩下的等下次同步。宿主自己拒绝的（没有权限、已经放弃重启、正在重载）
/// 和文件无关，直接停。
fn ask_in_batches(
    entries: &[&MetadataDefaultsBatchEntry],
    most: usize,
    ask: impl Fn(&[&MetadataDefaultsBatchEntry]) -> Result<MetadataDefaultsBatchResponse, String>,
    broken: impl Fn(&MetadataDefaultsBatchEntry),
    cancellation: &dyn CancellationCheck,
    defaults_by_path: &mut BTreeMap<String, BTreeMap<String, serde_json::Value>>,
) -> Result<(), String> {
    let refused = |error: &str| is_host_error(error) && !ends_process(error);
    let mut merge = |batch: &[&MetadataDefaultsBatchEntry],
                     mut answer: MetadataDefaultsBatchResponse| {
        for entry in batch {
            if let Some(defaults) = answer.defaults_by_path.remove(&entry.path) {
                defaults_by_path
                    .entry(entry.path.clone())
                    .or_default()
                    .extend(defaults);
            }
        }
    };
    let mut failed = 0;
    for batch in entries.chunks(DEFAULTS_BATCH) {
        cancellation.checkpoint()?;
        match ask(batch) {
            Ok(answer) => {
                merge(batch, answer);
                continue;
            }
            Err(error) if refused(&error) => return Ok(()),
            Err(_) => {}
        }
        for entry in batch {
            cancellation.checkpoint()?;
            let error = match ask(&[*entry]) {
                Ok(answer) => {
                    merge(&[*entry], answer);
                    continue;
                }
                Err(error) => error,
            };
            if refused(&error) {
                return Ok(());
            }
            if ends_process(&error) {
                broken(entry);
            }
            failed += 1;
            if failed >= most {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// 这个插件最近被几个文件弄坏过。
fn lately_broken(plugin_id: &str) -> usize {
    let known = broken_files();
    let recent = known
        .iter()
        .filter(|(key, at)| key.0 == plugin_id && at.elapsed() < BROKEN_WINDOW);
    recent.count()
}

fn broken_files() -> MutexGuard<'static, HashMap<BrokenFile, Instant>> {
    BROKEN_FILES.lock().unwrap_or_else(PoisonError::into_inner)
}

fn broken_file_key(plugin_id: &str, entry: &MetadataDefaultsBatchEntry) -> Option<BrokenFile> {
    let path = entry.absolute_path.clone()?;
    let info = fs::metadata(&path).ok()?;
    Some((
        plugin_id.to_string(),
        path,
        info.len(),
        info.modified().ok(),
    ))
}

fn is_broken_file(plugin_id: &str, entry: &MetadataDefaultsBatchEntry) -> bool {
    let known = broken_files();
    // 没有坏文件时不去看每个文件的大小和时间。
    !known.is_empty()
        && broken_file_key(plugin_id, entry).is_some_and(|key| known.contains_key(&key))
}

fn remember_broken_file(plugin_id: &str, entry: &MetadataDefaultsBatchEntry) {
    let reason = format!("读 {} 时插件超时或崩溃，文件没变时不再读", entry.path);
    log_metadata_defaults_error(plugin_id, "metadata.defaults", &reason);
    if let Some(key) = broken_file_key(plugin_id, entry) {
        broken_files().insert(key, Instant::now());
    }
}

/// 按 Source 清单声明的键投影来源元数据，避免认证信息进入 Parser 调用。
pub(super) fn project_source_metadata(
    source_payload: Option<&serde_json::Value>,
    source_metadata_keys: &[String],
) -> Option<BTreeMap<String, serde_json::Value>> {
    let source_payload = source_payload?.as_object()?;
    let projected = source_metadata_keys
        .iter()
        .filter_map(|key| {
            source_payload
                .get(key)
                .cloned()
                .map(|value| (key.clone(), value))
        })
        .collect::<BTreeMap<_, _>>();
    (!projected.is_empty()).then_some(projected)
}

fn log_metadata_defaults_error(plugin_id: &str, action: &str, error: &str) {
    let _ = write_log(SystemLogWriteRequest {
        level: "error".to_string(),
        category: "plugin.metadata-defaults".to_string(),
        action: "batchFailed".to_string(),
        message: "Parser 没有给出默认元数据，这次同步跳过它。".to_string(),
        context: Some(serde_json::json!({
            "pluginId": plugin_id,
            "method": action,
            "error": error,
        })),
        repo_id: None,
        plugin_id: Some(plugin_id.to_string()),
        source_kind: Some("backend-plugin".to_string()),
        source_label: Some(plugin_id.to_string()),
        location: Some(SystemLogLocationInput {
            module_path: Some(module_path!().to_string()),
            file: Some(file!().to_string()),
            line: Some(line!()),
        }),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::plugin_error::{
        PluginCallError, PERMISSION_DENIED, PROCESS_EXITED, PROCESS_UNAVAILABLE,
    };

    fn entry(at: usize) -> MetadataDefaultsBatchEntry {
        MetadataDefaultsBatchEntry {
            path: format!("{at}.glb"),
            absolute_path: None,
            name: String::new(),
            extension: "glb".into(),
            kind: "file".into(),
            provider_id: None,
            provider_item_id: None,
            source_metadata: None,
            metadata: None,
        }
    }

    /// 问 200 个文件，`bad` 里的让插件出 `error`。交回拿到资料的个数、坏文件和问了几次。
    fn ask(bad: &[&str], error: &str) -> (usize, Vec<String>, usize) {
        let entries = (0..200).map(entry).collect::<Vec<_>>();
        let entries = entries.iter().collect::<Vec<_>>();
        let asked = std::cell::Cell::new(0);
        let broken = std::cell::RefCell::new(Vec::new());
        let mut found = BTreeMap::new();
        ask_in_batches(
            &entries,
            2,
            |batch| {
                asked.set(asked.get() + 1);
                if batch.iter().any(|entry| bad.contains(&entry.path.as_str())) {
                    return Err(error.to_string());
                }
                let known = BTreeMap::from([("format".to_string(), serde_json::json!("GLB"))]);
                let answers = batch
                    .iter()
                    .map(|entry| (entry.path.clone(), known.clone()));
                Ok(MetadataDefaultsBatchResponse {
                    defaults_by_path: answers.collect(),
                })
            },
            |entry| broken.borrow_mut().push(entry.path.clone()),
            &NeverCancelled,
            &mut found,
        )
        .expect("not cancelled");
        (found.len(), broken.into_inner(), asked.get())
    }

    #[test]
    fn one_broken_file_does_not_cost_the_others_their_metadata() {
        let crashed = PluginCallError::new(PROCESS_EXITED, "退出").to_string();
        assert_eq!(ask(&[], &crashed), (200, vec![], 4));
        let one = vec!["70.glb".to_string()];
        assert_eq!(ask(&["70.glb"], &crashed), (199, one, 4 + 64));
        // 坏得太多时停下，前面的照样留着。
        let (found, broken, _) = ask(&["70.glb", "71.glb", "72.glb"], &crashed);
        assert_eq!((found, broken.len()), (64 + 6, 2));
        // 插件自己说读不了的不算弄坏它；宿主拒绝的和文件无关，直接停。
        assert_eq!(ask(&["70.glb"], "读不了"), (199, vec![], 4 + 64));
        for code in [PROCESS_UNAVAILABLE, PERMISSION_DENIED] {
            let refused = PluginCallError::new(code, "不行").to_string();
            assert_eq!(ask(&["70.glb"], &refused), (64, vec![], 2));
        }
    }
}
