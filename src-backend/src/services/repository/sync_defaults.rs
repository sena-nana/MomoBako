//! Parser 默认元数据批处理与来源字段安全投影。

use super::*;
use crate::services::logging::write_log;
use crate::services::plugin_error::is_permission_denied;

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

/// 一次同步里同一个插件读坏这么多个文件，就不再问它。
const MAX_BROKEN_FILES: usize = 3;

/// 让插件超时或崩溃的文件：插件、绝对路径、大小和修改时间。文件没变时不再交给它，应用重启后再试一次。
type BrokenFiles = std::collections::HashSet<(String, String, u64, Option<std::time::SystemTime>)>;
static BROKEN_FILES: std::sync::LazyLock<std::sync::Mutex<BrokenFiles>> =
    std::sync::LazyLock::new(Default::default);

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
            let response = registry.call(&plugin_id, &action, payload);
            let answer = response.and_then(|response| {
                serde_json::from_value::<MetadataDefaultsBatchResponse>(response)
                    .map_err(|error| error.to_string())
            });
            answer.map_err(|error| {
                // 没有权限的插件只是不提供默认值，不能挡住同步；原因已由权限检查记进日志。
                let denied = is_permission_denied(&error);
                if !denied {
                    log_metadata_defaults_error(&plugin_id, &action, &error);
                }
                denied
            })
        };
        let entries = entries.iter();
        let entries = entries.filter(|entry| !is_broken_file(&plugin_id, entry));
        let entries = entries.collect::<Vec<_>>();
        for broken in ask_in_batches(&entries, ask, cancellation, &mut defaults_by_path)? {
            remember_broken_file(&plugin_id, broken);
        }
    }
    Ok(defaults_by_path)
}

/// 分批问一个插件，交回让它出错的文件。`ask` 出错时说是不是没有权限。
///
/// 算法：一批出错多半是里面某个文件让插件超时或崩溃，这一批改成一个一个问，其余文件照样拿到资料；
/// 单个也出错的就是那个文件。坏的多到 [`MAX_BROKEN_FILES`] 个时当成插件自己不行，剩下的等下次同步。
fn ask_in_batches<'a>(
    entries: &[&'a MetadataDefaultsBatchEntry],
    ask: impl Fn(&[&MetadataDefaultsBatchEntry]) -> Result<MetadataDefaultsBatchResponse, bool>,
    cancellation: &dyn CancellationCheck,
    defaults_by_path: &mut BTreeMap<String, BTreeMap<String, serde_json::Value>>,
) -> Result<Vec<&'a MetadataDefaultsBatchEntry>, String> {
    let mut broken = Vec::new();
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
    for batch in entries.chunks(DEFAULTS_BATCH) {
        cancellation.checkpoint()?;
        match ask(batch) {
            Ok(answer) => {
                merge(batch, answer);
                continue;
            }
            Err(true) => break,
            Err(false) => {}
        }
        for entry in batch {
            cancellation.checkpoint()?;
            match ask(&[*entry]) {
                Ok(answer) => merge(&[*entry], answer),
                Err(_) => broken.push(*entry),
            }
            if broken.len() >= MAX_BROKEN_FILES {
                return Ok(broken);
            }
        }
    }
    Ok(broken)
}

fn broken_file_key(
    plugin_id: &str,
    entry: &MetadataDefaultsBatchEntry,
) -> Option<(String, String, u64, Option<std::time::SystemTime>)> {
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
    let known = BROKEN_FILES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // 没有坏文件时不去看每个文件的大小和时间。
    !known.is_empty() && broken_file_key(plugin_id, entry).is_some_and(|key| known.contains(&key))
}

fn remember_broken_file(plugin_id: &str, entry: &MetadataDefaultsBatchEntry) {
    let reason = format!("读 {} 时出错，文件没变时不再读", entry.path);
    log_metadata_defaults_error(plugin_id, "metadata.defaults", &reason);
    if let Some(key) = broken_file_key(plugin_id, entry) {
        let mut known = BROKEN_FILES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        known.insert(key);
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

    /// 问 200 个文件，`bad` 里的让插件出错。交回拿到资料的个数、坏文件和问了几次。
    fn ask(bad: &[&str], denied: bool) -> (usize, Vec<String>, usize) {
        let entries = (0..200).map(entry).collect::<Vec<_>>();
        let entries = entries.iter().collect::<Vec<_>>();
        let asked = std::cell::Cell::new(0);
        let mut found = BTreeMap::new();
        let broken = ask_in_batches(
            &entries,
            |batch| {
                asked.set(asked.get() + 1);
                if denied || batch.iter().any(|entry| bad.contains(&entry.path.as_str())) {
                    return Err(denied);
                }
                let known = BTreeMap::from([("format".to_string(), serde_json::json!("GLB"))]);
                let answers = batch
                    .iter()
                    .map(|entry| (entry.path.clone(), known.clone()));
                Ok(MetadataDefaultsBatchResponse {
                    defaults_by_path: answers.collect(),
                })
            },
            &NeverCancelled,
            &mut found,
        );
        let broken = broken.expect("not cancelled").into_iter();
        let broken = broken.map(|entry| entry.path.clone()).collect();
        (found.len(), broken, asked.get())
    }

    #[test]
    fn one_broken_file_does_not_cost_the_others_their_metadata() {
        assert_eq!(ask(&[], false), (200, vec![], 4));
        let (found, broken, asked) = ask(&["70.glb"], false);
        assert_eq!((found, broken), (199, vec!["70.glb".to_string()]));
        assert_eq!(asked, 4 + 64);
        // 坏得太多时停下，前面的照样留着。
        let (found, broken, _) = ask(&["70.glb", "71.glb", "72.glb"], false);
        assert_eq!((found, broken.len()), (64 + 6, 3));
        assert_eq!(ask(&[], true), (0, vec![], 1));
    }
}
