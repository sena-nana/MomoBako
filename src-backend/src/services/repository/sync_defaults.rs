//! Parser 默认元数据批处理与来源字段安全投影。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use super::*;
use crate::services::logging::write_log;
use crate::services::plugin_error::{ends_process, is_host_error, is_permission_denied};

/// 插件给的一项默认值，和给它的插件。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct FilledField {
    pub(super) value: serde_json::Value,
    pub(super) by: String,
}

/// 几个插件合起来给一个文件的默认值。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct FileDefaults {
    pub(super) fields: BTreeMap<String, FilledField>,
    /// 读过它的插件。要重读的文件上，读过却什么字段都没有的也算。
    pub(super) answered: BTreeSet<String>,
    /// 读出一部分、下次还要再读一遍的插件：给了的先填上，没给的旧值留着。
    pub(super) partial: BTreeSet<String>,
    /// 要重读却没说读没读过的插件：旧值留着，也不再问。
    pub(super) silent: BTreeSet<String>,
    /// 不用再问的插件：读过了，或者说不出它是什么；说了下次再读的不算。
    pub(super) settled: BTreeSet<String>,
}

impl FileDefaults {
    /// 并入一个插件的答复，同一个字段后问的说了算。
    pub(super) fn add(&mut self, by: &str, defaults: BTreeMap<String, serde_json::Value>) {
        self.answered.insert(by.to_string());
        self.fill(by, defaults);
    }

    /// 并入一个插件读出的一部分，它下次还要再读。
    pub(super) fn add_part(&mut self, by: &str, defaults: BTreeMap<String, serde_json::Value>) {
        self.partial.insert(by.to_string());
        self.fill(by, defaults);
    }

    fn fill(&mut self, by: &str, defaults: BTreeMap<String, serde_json::Value>) {
        self.fields.extend(defaults.into_iter().map(|(key, value)| {
            let by = by.to_string();
            (key, FilledField { value, by })
        }));
    }
}

/// 为全量或增量同步发现的文件构造安全批量输入并调用 Parser。要重读的文件（`plan`）当成第一次见到来问。
/// 每个文件带着不用再问的插件。
pub(super) fn metadata_defaults_for_files(
    service_root: &Path,
    files: &[(&DiscoveredFile, Option<&BTreeSet<String>>)],
    existing_metadata_by_path: &BTreeMap<String, BTreeMap<String, serde_json::Value>>,
    source_metadata_keys: &[String],
    plan: &RereadPlan,
    cancellation: &dyn CancellationCheck,
) -> Result<BTreeMap<String, FileDefaults>, String> {
    let entries = files
        .iter()
        .map(|(file, settled)| MetadataDefaultsBatchEntry {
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
            reread: plan.reread(&file.relative_path).cloned(),
            origins: plan.origins(&file.relative_path),
            settled: settled.cloned().unwrap_or_default(),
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
) -> Result<BTreeMap<String, FileDefaults>, String> {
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
            reread: None,
            origins: Origins::new(),
            settled: BTreeSet::new(),
        })
        .collect::<Vec<_>>();
    metadata_defaults_for_entries(service_root, entries, &NeverCancelled)
}

/// 不在资源库里的一个文件的默认元数据：压缩包里取出来的，`path` 只用来认它。
pub(super) fn defaults_of_file(
    service_root: &Path,
    path: &str,
    file: &Path,
) -> Result<BTreeMap<String, serde_json::Value>, String> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let extension = name.rsplit_once('.').map_or("", |(_, end)| end);
    let entry = MetadataDefaultsBatchEntry {
        path: path.to_string(),
        absolute_path: Some(file.to_string_lossy().into_owned()),
        name: name.to_string(),
        extension: extension.to_lowercase(),
        kind: "file".to_string(),
        provider_id: None,
        provider_item_id: None,
        source_metadata: None,
        metadata: None,
        reread: None,
        origins: Origins::new(),
        settled: BTreeSet::new(),
    };
    let mut filled = metadata_defaults_for_entries(service_root, vec![entry], &NeverCancelled)?;
    let fields = filled.remove(path).unwrap_or_default().fields;
    Ok(fields
        .into_iter()
        .map(|(key, filled)| (key, filled.value))
        .collect())
}

/// 一次交给插件多少个文件。插件可能要逐个打开文件，整个库一次交过去会超过单次调用的时限。
const DEFAULTS_BATCH: usize = 64;

/// 十分钟里同步最多让同一个插件的进程结束这么多次，整批的和单个的都算。宿主在十分钟里第六次失败就不再
/// 重启它，打开文件和缩略图也跟着用不了，所以要给它们留余量。
const MAX_ENDED: usize = 3;
const ENDED_WINDOW: Duration = Duration::from_secs(600);

/// 让插件超时或崩溃的文件：插件、绝对路径、大小和修改时间。
type BrokenFile = (String, String, u64, Option<SystemTime>);

/// 同步弄坏插件的记录，应用重启后清空。
#[derive(Default)]
struct Trouble {
    /// 文件没变时不再交给那个插件。
    files: HashSet<BrokenFile>,
    /// 每个插件的进程什么时候结束过。
    ended: HashMap<String, Vec<Instant>>,
}

static TROUBLE: LazyLock<Mutex<Trouble>> = LazyLock::new(Mutex::default);

fn trouble() -> MutexGuard<'static, Trouble> {
    TROUBLE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 最近让这个插件的进程结束得太多了，先不问它。
fn worn_out(plugin_id: &str) -> bool {
    let trouble = trouble();
    let ended = trouble.ended.get(plugin_id).into_iter().flatten();
    ended.filter(|at| at.elapsed() < ENDED_WINDOW).count() >= MAX_ENDED
}

/// 依次合并可用 Parser 的返回值，并丢弃不属于本批次的路径。每批之间可以取消。
///
/// 默认值只是锦上添花：插件答不上来时记日志，文件照样入库。只有取消会往外抛。
fn metadata_defaults_for_entries(
    service_root: &Path,
    entries: Vec<MetadataDefaultsBatchEntry>,
    cancellation: &dyn CancellationCheck,
) -> Result<BTreeMap<String, FileDefaults>, String> {
    if entries.is_empty() {
        return Ok(BTreeMap::new());
    }

    let registry = plugin_catalog(service_root);
    let mut defaults_by_path = BTreeMap::new();
    for (plugin_id, action) in registry.metadata_default_providers() {
        let ask = |batch: &[&MetadataDefaultsBatchEntry]| {
            let entries = batch.iter().map(|entry| entry.asked_by(&plugin_id));
            let payload = serde_json::json!({ "entries": entries.collect::<Vec<_>>() });
            // 上一个文件弄崩了插件时等它重新启动，不能算到下一个文件头上。
            let response = wait_out_backoff(|| registry.call(&plugin_id, &action, payload.clone()));
            let answer = response.and_then(|response| {
                serde_json::from_value::<MetadataDefaultsBatchResponse>(response)
                    .map_err(|error| error.to_string())
            });
            answer.inspect_err(|error| {
                if ends_process(error) {
                    let mut trouble = trouble();
                    let ended = trouble.ended.entry(plugin_id.clone()).or_default();
                    ended.retain(|at| at.elapsed() < ENDED_WINDOW);
                    ended.push(Instant::now());
                }
                // 没有权限的插件只是不提供默认值，不能挡住同步；原因已由权限检查记进日志。
                if !is_permission_denied(error) {
                    log_metadata_defaults_error(&plugin_id, &action, error);
                }
            })
        };
        let entries = entries.iter();
        let entries = entries.filter(|entry| !entry.settled.contains(&plugin_id));
        let entries = entries.filter(|entry| !is_broken_file(&plugin_id, entry));
        let entries = entries.collect::<Vec<_>>();
        let worn_out = || {
            let worn_out = worn_out(&plugin_id);
            if worn_out {
                let reason = "刚连着超时或崩溃了几次，这次同步剩下的文件先不问它";
                log_metadata_defaults_error(&plugin_id, &action, reason);
            }
            worn_out
        };
        if worn_out() {
            continue;
        }
        let broken = |entry: &_| remember_broken_file(&plugin_id, entry);
        ask_in_batches(
            &plugin_id,
            &entries,
            ask,
            worn_out,
            broken,
            cancellation,
            &mut defaults_by_path,
        )?;
    }
    Ok(defaults_by_path)
}

/// 分批问一个插件，让它超时或崩溃的文件一查出来就交给 `broken`，中途取消也不会白查。
///
/// 算法：一批出错多半是里面某个文件的事，这一批改成一个一个问，其余文件照样拿到资料；单个也让插件的
/// 进程结束的就是那个文件。出错以后 `worn_out` 说够了就停，剩下的等下次同步。宿主自己拒绝的（没有权限、
/// 已经放弃重启）和文件无关，直接停；一批里没有一个答得上来的，是插件自己不行，也停。
fn ask_in_batches(
    plugin_id: &str,
    entries: &[&MetadataDefaultsBatchEntry],
    ask: impl Fn(&[&MetadataDefaultsBatchEntry]) -> Result<MetadataDefaultsBatchResponse, String>,
    worn_out: impl Fn() -> bool,
    broken: impl Fn(&MetadataDefaultsBatchEntry),
    cancellation: &dyn CancellationCheck,
    defaults_by_path: &mut BTreeMap<String, FileDefaults>,
) -> Result<(), String> {
    let refused = |error: &str| is_host_error(error) && !ends_process(error);
    let mut merge = |batch: &[&MetadataDefaultsBatchEntry],
                     mut answer: MetadataDefaultsBatchResponse| {
        for entry in batch {
            let defaults = answer.defaults_by_path.remove(&entry.path);
            let reread = entry.reread.as_ref();
            let unread = answer.unread_paths.as_ref();
            let later = unread.map(|paths| paths.contains(&entry.path));
            if defaults.is_none() && later == Some(true) {
                continue;
            }
            let file = defaults_by_path.entry(entry.path.clone()).or_default();
            if later != Some(true) {
                file.settled.insert(plugin_id.to_string());
            }
            // 没有字段的只在重读时要说明读没读过。
            if defaults.is_none() && !reread.is_some_and(|reread| reread.asks(plugin_id)) {
                continue;
            }
            match defaults {
                Some(defaults) if later == Some(true) => file.add_part(plugin_id, defaults),
                Some(defaults) => file.add(plugin_id, defaults),
                None if later == Some(false) => file.add(plugin_id, BTreeMap::new()),
                None => {
                    file.silent.insert(plugin_id.to_string());
                }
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
            Err(error) if refused(&error) || worn_out() => return Ok(()),
            Err(_) => {}
        }
        let mut answered = false;
        for entry in batch {
            cancellation.checkpoint()?;
            let error = match ask(&[*entry]) {
                Ok(answer) => {
                    merge(&[*entry], answer);
                    answered = true;
                    continue;
                }
                Err(error) => error,
            };
            if ends_process(&error) {
                broken(entry);
            }
            if refused(&error) || worn_out() {
                return Ok(());
            }
        }
        if !answered {
            return Ok(());
        }
    }
    Ok(())
}

impl MetadataDefaultsBatchEntry {
    /// 交给 `plugin_id` 的样子。要它重读的，它自己填的字段从 `metadata` 挪到 `reread`，不然它看见以前填的会跳过；
    /// 用户和别的插件填的照样带着。
    fn asked_by(&self, plugin_id: &str) -> serde_json::Value {
        let mut entry = serde_json::json!(self);
        if self
            .reread
            .as_ref()
            .is_some_and(|reread| reread.asks(plugin_id))
        {
            let known = self.metadata.iter().flatten();
            let (own, others) = known.partition::<BTreeMap<_, _>, _>(|(key, _)| {
                self.origins.get(*key).is_some_and(|by| by == plugin_id)
            });
            entry["metadata"] = serde_json::json!(others);
            entry["reread"] = serde_json::json!(own);
        }
        entry
    }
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
    let known = &trouble().files;
    // 没有坏文件时不去看每个文件的大小和时间。
    !known.is_empty() && broken_file_key(plugin_id, entry).is_some_and(|key| known.contains(&key))
}

fn remember_broken_file(plugin_id: &str, entry: &MetadataDefaultsBatchEntry) {
    let reason = format!("读 {} 时插件超时或崩溃，文件没变时不再读", entry.path);
    log_metadata_defaults_error(plugin_id, "metadata.defaults", &reason);
    if let Some(key) = broken_file_key(plugin_id, entry) {
        trouble().files.insert(key);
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
            reread: None,
            origins: Origins::new(),
            settled: BTreeSet::new(),
        }
    }

    /// 要重读的文件带着用户和别的插件填的，问到的插件自己填的单独放；不用它重读的照旧。
    #[test]
    fn a_changed_file_still_carries_what_others_filled() {
        let mut entry = entry(1);
        let fields = [("format", "GLB"), ("title", "我的"), ("artist", "别的")];
        let fields = fields.map(|(key, value)| (key.to_string(), serde_json::json!(value)));
        entry.metadata = Some(fields.into());
        let by = |key: &str, by: &str| (key.to_string(), by.to_string());
        entry.origins = Origins::from([by("format", "模型"), by("artist", "音乐")]);
        assert!(entry.asked_by("模型").get("reread").is_none());
        entry.reread = Some(Reread::Changed);
        let asked = entry.asked_by("模型");
        assert_eq!(asked["reread"], serde_json::json!({ "format": "GLB" }));
        let others = serde_json::json!({ "title": "我的", "artist": "别的" });
        assert_eq!(asked["metadata"], others);
        entry.reread = Some(Reread::Owed(["音乐".to_string()].into()));
        assert!(entry.asked_by("模型").get("reread").is_none());
    }

    /// 问 200 个文件，`bad` 里的让插件出 `error`。交回拿到资料的个数、坏文件和问了几次。
    fn ask(bad: &[&str], error: &str) -> (usize, Vec<String>, usize) {
        let entries = (0..200).map(entry).collect::<Vec<_>>();
        let entries = entries.iter().collect::<Vec<_>>();
        let (asked, ended) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
        let broken = std::cell::RefCell::new(Vec::new());
        let mut found = BTreeMap::new();
        ask_in_batches(
            "插件",
            &entries,
            |batch| {
                asked.set(asked.get() + 1);
                if batch.iter().any(|entry| bad.contains(&entry.path.as_str())) {
                    ended.set(ended.get() + usize::from(ends_process(error)));
                    return Err(error.to_string());
                }
                let known = BTreeMap::from([("format".to_string(), serde_json::json!("GLB"))]);
                let answers = batch
                    .iter()
                    .map(|entry| (entry.path.clone(), known.clone()));
                Ok(MetadataDefaultsBatchResponse {
                    defaults_by_path: answers.collect(),
                    unread_paths: None,
                })
            },
            || ended.get() >= MAX_ENDED,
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
        // 坏得太多时停下，前面的照样留着：整批一次、单个两次，或者两批各一次加上单个一次。
        let (found, broken, _) = ask(&["70.glb", "71.glb", "72.glb"], &crashed);
        assert_eq!((found, broken.len()), (64 + 6, 2));
        let (found, broken, _) = ask(&["70.glb", "130.glb"], &crashed);
        assert_eq!((found, broken.len()), (64 + 63, 1));
        // 插件自己说读不了的不算弄坏它，后面的照样问；一批全读不了才停。
        let unread = ["70.glb", "71.glb", "72.glb", "130.glb"];
        assert_eq!(ask(&unread, "读不了"), (196, vec![], 4 + 128));
        let whole = (64..128).map(|at| format!("{at}.glb")).collect::<Vec<_>>();
        let whole = whole.iter().map(String::as_str).collect::<Vec<_>>();
        assert_eq!(ask(&whole, "读不了"), (64, vec![], 2 + 64));
        // 宿主拒绝的和文件无关，直接停。
        for code in [PROCESS_UNAVAILABLE, PERMISSION_DENIED] {
            let refused = PluginCallError::new(code, "不行").to_string();
            assert_eq!(ask(&["70.glb"], &refused), (64, vec![], 2));
        }
    }
}
