//! 插件权限的放行规则。
//!
//! 宿主把调用发给插件、或替插件执行长任务以前，在这里算出需要哪些权限，和清单的 `permissions` 比对。
//! 规则表和宿主拦不住的部分写在 `docs/api-design.md` 的「插件权限」，改规则要两边一起改。

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use mutsuki_plugin_api::{PluginHostError, PluginResult, PluginTaskGateway};
use mutsuki_runtime_contracts::{Task, TaskBatch, TaskHandle, TaskOutcome};
use serde_json::Value;

use crate::services::mutsuki_runner::{
    PROTOCOL_EAGLE_IMPORT, PROTOCOL_ENTRY_COPY, PROTOCOL_ENTRY_DELETE, PROTOCOL_ENTRY_MOVE,
    PROTOCOL_ENTRY_TAKE, PROTOCOL_GATHER, PROTOCOL_PLAYBACK_PREPARE, PROTOCOL_PLAYLIST_DOWNLOAD,
    PROTOCOL_REPOSITORY_ACTION_RUN, PROTOCOL_REPOSITORY_ATTACH, PROTOCOL_REPOSITORY_CREATE,
    PROTOCOL_REPOSITORY_IMPORT, PROTOCOL_REPOSITORY_RELOCATE, PROTOCOL_REPOSITORY_SYNC,
    PROTOCOL_THUMBNAIL_REQUEST,
};
use crate::services::plugin_error::{PluginCallError, PERMISSION_DENIED};
use crate::services::repository::PluginManifest;

/// 一项要求：声明其中任意一个权限就满足。
pub(crate) type AnyOf = &'static [&'static str];

const FILE_READ: AnyOf = &["filesystem:read"];
const FILE_WRITE: AnyOf = &["filesystem:write"];
/// 解析器拿到素材文件路径要的权限，宿主挑解析器时也用这一条。
pub(crate) const REPOSITORY_READ: AnyOf = &["filesystem:read", "readRepository"];
const ARCHIVE_READ: AnyOf = &["filesystem:read", "readRepository", "readArchive"];
const NETWORK: AnyOf = &["network"];
const CREDENTIAL_READ: AnyOf = &["credential:read"];
const CREDENTIAL_WRITE: AnyOf = &["credential:write"];
const METADATA_READ: AnyOf = &["readMetadata"];
const CANDIDATE_WRITE: AnyOf = &["writeCandidates"];
const PROVIDER_USE: AnyOf = &["useProvider"];
const RENAME_SUGGEST: AnyOf = &["suggestRename"];
const MOVE_SUGGEST: AnyOf = &["suggestMove"];

/// 只读取来源的方法。别的 `filesystem.*` 都按写入算，新增方法不会漏检。
const SOURCE_READ_METHODS: [&str; 7] = [
    "filesystem.ensureAttachable",
    "filesystem.listFiles",
    "filesystem.listTree",
    "filesystem.listDirectory",
    "filesystem.listDirectoryPage",
    "filesystem.statEntry",
    "filesystem.describeRepositoryState",
];

/// 每个插件记住的已提交任务数上限，超过后最早的不再能由插件查询。
const OWNED_TASK_LIMIT: usize = 4096;

/// 去掉 `momobako.` 前缀的方法名。宿主发调用时也会补回这个前缀，两种写法必须按同一个方法检查。
pub(crate) fn normalized_method(method: &str) -> &str {
    method.trim().trim_start_matches("momobako.")
}

/// 是不是凭据样的键名。
pub(crate) fn is_credential_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ["cookie", "password", "secret", "credential"]
        .iter()
        .any(|part| key.contains(part))
        || key.ends_with("token")
}

/// 在任意一层里找第一个满足 `matches` 的键，数组里的对象也看。
pub(crate) fn find_key<'a>(
    value: &'a Value,
    matches: &dyn Fn(&str, &Value) -> bool,
) -> Option<&'a str> {
    match value {
        Value::Object(map) => map.iter().find_map(|(key, value)| {
            if matches(key, value) {
                Some(key.as_str())
            } else {
                find_key(value, matches)
            }
        }),
        Value::Array(items) => items.iter().find_map(|item| find_key(item, matches)),
        _ => None,
    }
}

/// 检查一次普通插件调用，缺权限时返回错误并记日志。
pub(crate) fn check_call(
    manifest: &PluginManifest,
    method: &str,
    payload: &Value,
) -> Result<(), PluginCallError> {
    let method = normalized_method(method);
    for requirement in call_requirements(manifest, method, payload) {
        require(
            &manifest.plugin_id,
            &manifest.permissions,
            requirement,
            method,
        )?;
    }
    Ok(())
}

/// 界面调用把素材快照交给插件以前的检查。
pub(crate) fn check_ui_asset(
    manifest: &PluginManifest,
    method: &str,
) -> Result<(), PluginCallError> {
    require(
        &manifest.plugin_id,
        &manifest.permissions,
        METADATA_READ,
        method,
    )
}

/// 界面调用交回候选动作时的检查；`kind` 不认识时返回 `None`。
pub(crate) fn check_ui_action(
    manifest: &PluginManifest,
    kind: &str,
) -> Option<Result<(), PluginCallError>> {
    let requirement = match kind {
        "metadata.update" => CANDIDATE_WRITE,
        "entry.rename" => RENAME_SUGGEST,
        "entry.move" => MOVE_SUGGEST,
        _ => return None,
    };
    Some(require(
        &manifest.plugin_id,
        &manifest.permissions,
        requirement,
        kind,
    ))
}

/// 算出一次调用需要的权限：方法名、清单把这个方法登记成什么用途、载荷里宿主给了什么，三处都看。
fn call_requirements(manifest: &PluginManifest, method: &str, payload: &Value) -> Vec<AnyOf> {
    let mut required = Vec::new();
    if method.starts_with("filesystem.") {
        required.push(if SOURCE_READ_METHODS.contains(&method) {
            FILE_READ
        } else {
            FILE_WRITE
        });
    }
    source_requirements(manifest, method, &mut required);

    let contributed = |pointer: &str| {
        manifest
            .contributes
            .pointer(pointer)
            .and_then(Value::as_str)
            .is_some_and(|action| normalized_method(action) == method)
    };
    if method == "metadata.defaults.batch" || contributed("/metadataDefaults/action") {
        required.extend([METADATA_READ, CANDIDATE_WRITE]);
    }
    if method == "metadata.candidates.batch" || contributed("/parser/action") {
        required.push(CANDIDATE_WRITE);
    }
    if method.starts_with("provider.") || contributed("/provider/lookup/action") {
        required.extend([PROVIDER_USE, CANDIDATE_WRITE]);
    }
    payload_requirements(payload, &mut required);
    required
}

/// 来源插件登记的认证、媒体方法和条目动作。
fn source_requirements(manifest: &PluginManifest, method: &str, required: &mut Vec<AnyOf>) {
    let source = manifest.contributes.get("source");
    let declared = |section: &str, key: &str| {
        source
            .and_then(|source| source.get(section)?.get(key)?.as_str())
            .is_some_and(|name| normalized_method(name) == method)
    };
    let status = declared("authentication", "statusMethod");
    if status {
        required.push(CREDENTIAL_READ);
    } else if method.starts_with("auth.")
        || ["createSessionMethod", "pollSessionMethod", "clearMethod"]
            .iter()
            .any(|key| declared("authentication", key))
    {
        required.push(CREDENTIAL_WRITE);
    }
    if ["preparePlaybackMethod", "resolveLyricsMethod"]
        .iter()
        .any(|key| declared("media", key))
    {
        required.push(FILE_READ);
    }
    if [
        "downloadEntryMethod",
        "downloadDirectoryMethod",
        "clearCacheMethod",
    ]
    .iter()
    .any(|key| declared("media", key))
    {
        required.push(FILE_WRITE);
    }
    let actions = source
        .and_then(|source| source.get("entryActions")?.as_array())
        .into_iter()
        .flatten();
    for action in actions {
        let same = action
            .get("method")
            .and_then(Value::as_str)
            .is_some_and(|name| normalized_method(name) == method);
        match action.get("operation").and_then(Value::as_str) {
            Some("refresh-playback") if same => required.push(FILE_READ),
            Some("download-entry" | "download-directory" | "clear-cache") if same => {
                required.push(FILE_WRITE)
            }
            _ => {}
        }
    }
}

/// 载荷里交给插件的路径、写入位置和凭据。
fn payload_requirements(payload: &Value, required: &mut Vec<AnyOf>) {
    let filled = |key: &str| payload.get(key).is_some_and(is_filled);
    let entry_paths = payload
        .get("entries")
        .and_then(Value::as_array)
        .is_some_and(|entries| {
            entries
                .iter()
                .any(|entry| entry.get("absolutePath").is_some_and(is_filled))
        });
    if entry_paths
        || ["repoRoot", "sourcePath", "absolutePath"]
            .iter()
            .any(|key| filled(key))
    {
        required.push(REPOSITORY_READ);
    }
    if filled("archivePath") {
        required.push(ARCHIVE_READ);
    }
    if ["destination", "destinationPath", "managedCacheRoot"]
        .iter()
        .any(|key| filled(key))
    {
        required.push(FILE_WRITE);
    }
    let credentials = payload.get("config").is_some_and(|config| {
        find_key(config, &|key, value| {
            is_credential_key(key) && is_filled(value)
        })
        .is_some()
    });
    if credentials {
        required.push(CREDENTIAL_READ);
    }
}

fn is_filled(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(text) => !text.trim().is_empty(),
        _ => true,
    }
}

/// 比对一项要求；没有声明就返回错误并记日志。
fn require(
    plugin_id: &str,
    granted: &[String],
    requirement: AnyOf,
    operation: &str,
) -> Result<(), PluginCallError> {
    if granted
        .iter()
        .any(|permission| requirement.contains(&permission.trim()))
    {
        return Ok(());
    }
    crate::app_log!(
        "warn",
        "plugin.runtime",
        "permissionDenied",
        "插件没有声明需要的权限，宿主拒绝执行。",
        serde_json::json!({
            "pluginId": plugin_id,
            "operation": operation,
            "requiredAnyOf": requirement,
            "granted": granted,
        })
    );
    Err(PluginCallError::new(
        PERMISSION_DENIED,
        format!(
            "{plugin_id} 没有声明权限 {}，不能执行 {operation}",
            requirement.join(" 或 ")
        ),
    ))
}

/// 宿主长任务需要的权限；宿主不认识的协议返回 `None`，一律拒绝。
fn task_requirements(protocol_id: &str) -> Option<&'static [AnyOf]> {
    Some(match protocol_id {
        PROTOCOL_PLAYBACK_PREPARE | PROTOCOL_THUMBNAIL_REQUEST => &[REPOSITORY_READ],
        PROTOCOL_GATHER | PROTOCOL_PLAYLIST_DOWNLOAD => &[NETWORK, FILE_WRITE],
        PROTOCOL_ENTRY_TAKE => &[REPOSITORY_READ, FILE_WRITE],
        PROTOCOL_EAGLE_IMPORT
        | PROTOCOL_ENTRY_COPY
        | PROTOCOL_ENTRY_DELETE
        | PROTOCOL_ENTRY_MOVE
        | PROTOCOL_REPOSITORY_ACTION_RUN
        | PROTOCOL_REPOSITORY_ATTACH
        | PROTOCOL_REPOSITORY_CREATE
        | PROTOCOL_REPOSITORY_IMPORT
        | PROTOCOL_REPOSITORY_RELOCATE
        | PROTOCOL_REPOSITORY_SYNC => &[FILE_WRITE],
        _ => return None,
    })
}

/// 取用里写着由别的插件下载的那一项。宿主照着描述去调用，放行就等于借了那个插件的权限和凭据。
fn foreign_download(task: &Task, plugin_id: &str) -> Option<String> {
    if task.protocol_id != PROTOCOL_ENTRY_TAKE {
        return None;
    }
    let payload = task.payload.to_value();
    let items = payload.get("items").and_then(Value::as_array)?;
    let mut downloads = items
        .iter()
        .filter_map(|item| item.get("download").filter(|download| !download.is_null()));
    downloads.find_map(|download| {
        let other = download.get("pluginId").and_then(Value::as_str);
        let other = other.unwrap_or_default();
        (other != plugin_id).then(|| other.to_string())
    })
}

/// 一个资源库归哪个插件管，找不到时没有。
pub(crate) type LibraryOwner = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// 单个进程内插件看到的任务网关：提交前查权限，查询和取消只限本插件提交的任务。
pub(crate) struct PermissionedTaskGateway {
    plugin_id: String,
    owner: LibraryOwner,
    permissions: Vec<String>,
    inner: Arc<dyn PluginTaskGateway>,
    owned: Mutex<OwnedTasks>,
}

/// 本插件提交过的任务编号，按提交先后淘汰。
#[derive(Default)]
struct OwnedTasks {
    order: std::collections::VecDeque<String>,
    ids: BTreeSet<String>,
}

impl OwnedTasks {
    fn insert(&mut self, task_id: String) {
        if self.ids.insert(task_id.clone()) {
            self.order.push_back(task_id);
        }
        if self.order.len() > OWNED_TASK_LIMIT {
            if let Some(oldest) = self.order.pop_front() {
                self.ids.remove(&oldest);
            }
        }
    }
}

impl PermissionedTaskGateway {
    pub(crate) fn new(
        manifest: &PluginManifest,
        inner: Arc<dyn PluginTaskGateway>,
        owner: LibraryOwner,
    ) -> Self {
        Self {
            owner,
            plugin_id: manifest.plugin_id.clone(),
            permissions: manifest.permissions.clone(),
            inner,
            owned: Mutex::new(OwnedTasks::default()),
        }
    }

    /// 要借别的插件下载时说明借了谁的。歌单的下载由宿主带着那个资源库的凭据去调它的来源插件，和取用一样只准用自己的。
    fn borrowed_download(&self, task: &Task) -> Option<String> {
        if let Some(other) = foreign_download(task, &self.plugin_id) {
            return Some(format!("取用只能用自己的下载动作，不能借 {other} 的"));
        }
        if task.protocol_id != PROTOCOL_PLAYLIST_DOWNLOAD {
            return None;
        }
        let payload = task.payload.to_value();
        let library = payload.get("sourceRepositoryId").and_then(Value::as_str);
        // 宿主用的时候也这样去掉两头的空白。
        let library = library.unwrap_or_default().trim();
        let own = (self.owner)(library).is_some_and(|owner| owner == self.plugin_id);
        (!own).then(|| format!("歌单只能从自己的资源库下载，不能借「{library}」的"))
    }

    fn denied(&self, route: &str, message: String) -> PluginHostError {
        PluginHostError::new(
            PERMISSION_DENIED,
            format!("plugin:{}", self.plugin_id),
            route,
            message,
        )
    }

    /// 不是本插件提交的任务一律拒绝，插件不能查看或取消用户和别的插件的任务。
    fn require_owned(&self, handle: &TaskHandle, route: &str) -> PluginResult<()> {
        let owned = self
            .owned
            .lock()
            .map(|owned| owned.ids.contains(&handle.task_id))
            .unwrap_or(false);
        if owned {
            return Ok(());
        }
        crate::app_log!(
            "warn",
            "plugin.runtime",
            "permissionDenied",
            "插件访问了不是自己提交的宿主任务，宿主拒绝执行。",
            serde_json::json!({
                "pluginId": self.plugin_id,
                "operation": route,
                "taskId": handle.task_id,
            })
        );
        Err(self.denied(route, format!("任务不是本插件提交的：{}", handle.task_id)))
    }
}

impl PluginTaskGateway for PermissionedTaskGateway {
    fn submit_batch(&self, batch: TaskBatch) -> PluginResult<Vec<TaskHandle>> {
        const ROUTE: &str = "plugin.task.submit";
        for task in &batch.tasks {
            let Some(requirements) = task_requirements(&task.protocol_id) else {
                crate::app_log!(
                    "warn",
                    "plugin.runtime",
                    "permissionDenied",
                    "插件提交了宿主不开放的任务协议，宿主拒绝执行。",
                    serde_json::json!({
                        "pluginId": self.plugin_id,
                        "operation": task.protocol_id,
                    })
                );
                return Err(self.denied(ROUTE, format!("宿主不开放任务 {}", task.protocol_id)));
            };
            for requirement in requirements {
                require(
                    &self.plugin_id,
                    &self.permissions,
                    requirement,
                    &task.protocol_id,
                )
                .map_err(|error| self.denied(ROUTE, error.message))?;
            }
            if let Some(reason) = self.borrowed_download(task) {
                crate::app_log!(
                    "warn",
                    "plugin.runtime",
                    "permissionDenied",
                    "插件提交的任务要借别的插件下载，宿主拒绝执行。",
                    serde_json::json!({
                        "pluginId": self.plugin_id,
                        "operation": task.protocol_id,
                        "reason": reason,
                    })
                );
                return Err(self.denied(ROUTE, reason));
            }
        }
        let handles = self.inner.submit_batch(batch)?;
        if let Ok(mut owned) = self.owned.lock() {
            for handle in &handles {
                owned.insert(handle.task_id.clone());
            }
        }
        Ok(handles)
    }

    fn cancel_task(&self, handle: &TaskHandle) -> PluginResult<()> {
        self.require_owned(handle, "plugin.task.cancel")?;
        self.inner.cancel_task(handle)
    }

    fn task_outcome(&self, handle: &TaskHandle) -> PluginResult<Option<TaskOutcome>> {
        self.require_owned(handle, "plugin.task.outcome")?;
        self.inner.task_outcome(handle)
    }
}

#[cfg(test)]
#[path = "plugin_permissions_tests.rs"]
pub(crate) mod tests;
