//! MomoBako 的独立 ABI 插件宿主与显式插件路由。
//!
//! 包发现、依赖解析、artifact 校验和 staging 由 Momo 负责；ABI 生命周期、有限队列和
//! wire 请求由 mutsuki-plugin-host 负责。这里仅维护产品 generation、调用计数和协议路由；进程插件的
//! 协议和重启在 `process.rs`，界面调用的通道在 `ui_lane.rs`，图片解码在 `image_decoder.rs`，
//! 漫画取页在 `page_reader.rs`，字体和 3D 模型在 `asset_reader.rs`，压缩包在 `archive_reader.rs`。

mod archive_names;
mod archive_reader;
#[cfg(test)]
mod archive_reader_tests;
mod asset_reader;
#[cfg(test)]
mod asset_reader_tests;
#[cfg(test)]
mod defaults_tests;
mod file_call;
mod image_decoder;
#[cfg(test)]
mod image_decoder_tests;
mod page_reader;
#[cfg(test)]
mod page_reader_tests;
mod process;
mod restart;
#[cfg(test)]
mod test_plugin;
mod text_reader;
#[cfg(test)]
mod text_reader_tests;
#[cfg(test)]
mod ui_call_tests;
mod ui_lane;
mod work_folder;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use mutsuki_plugin_api::PluginHostContext;
use mutsuki_plugin_host::{PluginHostConfig, PluginLoadRequest, PluginSession};
use mutsuki_runtime_contracts::{
    BatchEntry, BatchPayload, DispatchLane, EntryCompletion, OrderingRequirement, PluginManifest,
    RowPayload, RunnerContext, Task, TaskLease, WorkBatch, WorkResourcePlan,
};
use serde_json::Value;
use sha2::{Digest, Sha256};

use self::archive_reader::ArchiveReaderTable;
pub(crate) use self::archive_reader::{
    close_all_archives, close_secret_archives, open_archive, peek_archive, sum_sizes, Stop,
};
pub use self::archive_reader::{
    plugin_opens_archive, ArchiveFile, ArchiveLock, OpenArchive, Opened,
};
pub(crate) use self::asset_reader::reader_thumbnail;
use self::asset_reader::AssetReaderTable;
pub use self::asset_reader::{
    open_font, open_model, plugin_opens, retry_open, FontAxis, FontFace, FontFile, FontInstance,
    GlyphBlock, GlyphSet, ModelFile, ModelInfo, ModelTexture, ReaderKind, UpAxis,
};
pub(crate) use self::image_decoder::retry_image_decode;
use self::image_decoder::DecoderTable;
pub use self::image_decoder::{decode_image_with_plugin, plugin_decodes, PluginImage};
use self::page_reader::PageReaderTable;
pub(crate) use self::page_reader::{book_cover, decode_page as decode_picture};
pub use self::page_reader::{
    list_book_pages, plugin_reads_pages, read_book_pages, retry_book, BookPage, BookPages,
    PageHeading,
};
use self::process::{ProcessLaunch, ProcessPolicy, ProcessSupervisor};
use self::restart::RestartPolicy;
use self::text_reader::TextReaderTable;
pub use self::text_reader::{
    open_text_book, plugin_reads_text, read_text_font, read_text_picture, read_text_section,
    BlockAlign, BlockKind, TextBlock, TextBook, TextHeading, TextPicture, TextSection, TextSpan,
};
pub use self::ui_lane::PluginUiCancellation;
use self::ui_lane::{SessionBackend, SessionFactory, SessionFailure, UiBackend, UiLane};
use crate::services::mutsuki_runner::MomoTaskRuntime;
use crate::services::plugin_error::{PluginCallError, PLUGIN_CALL_FAILED, PLUGIN_UNAVAILABLE};
use crate::services::plugin_events;
use crate::services::plugin_permissions::{self, PermissionedTaskGateway};
use crate::services::repository::{
    extract_zip_plugin, native_plugin_specs, plugin_data_dir, NativePluginSpec,
};
use crate::services::runtime::RepositoryRuntime;

const PLUGIN_RELOAD_DRAIN_TIMEOUT: Duration = Duration::from_secs(30);
/// 界面调用响应的上限（JSON 字节数）。
pub const PLUGIN_UI_RESPONSE_LIMIT: usize = 1024 * 1024;
/// 进程插件的一行响应在输出以外还有编号和状态，读取上限要留出这部分。
const PROCESS_RESPONSE_OVERHEAD: usize = 1024;

static HOST: OnceLock<RwLock<Option<Arc<MomoPluginRuntime>>>> = OnceLock::new();

fn host_slot() -> &'static RwLock<Option<Arc<MomoPluginRuntime>>> {
    HOST.get_or_init(|| RwLock::new(None))
}

/// 独立插件运行时的一个已加载 generation。
pub struct MomoPluginRuntime {
    runtime: RepositoryRuntime,
    task_runtime: Arc<MomoTaskRuntime>,
    slots: RwLock<BTreeMap<String, Arc<PluginSlot>>>,
    /// 这一代里能解图片的插件，跟着 `slots` 一起换。
    decoders: RwLock<Arc<DecoderTable>>,
    page_readers: RwLock<Arc<PageReaderTable>>,
    text_readers: RwLock<Arc<TextReaderTable>>,
    font_readers: RwLock<Arc<AssetReaderTable>>,
    model_readers: RwLock<Arc<AssetReaderTable>>,
    archive_readers: RwLock<Arc<ArchiveReaderTable>>,
    generation: AtomicU64,
    next_invocation: AtomicU64,
}

struct PluginSlot {
    session: Option<PluginBackendSession>,
    /// 界面调用的独立通道，只有执行型插件有。
    ui: Option<UiLane>,
    generation: u64,
    active_calls: AtomicUsize,
    draining: AtomicBool,
    error: Option<String>,
}

#[derive(Clone)]
enum PluginBackendSession {
    Abi(Arc<PluginSession>),
    Process(Arc<ProcessSupervisor>),
}

/// 一个插件加载后的普通会话和界面通道。
struct LoadedPlugin {
    session: PluginBackendSession,
    ui: UiLane,
}

impl MomoPluginRuntime {
    pub fn new(runtime: RepositoryRuntime, task_runtime: Arc<MomoTaskRuntime>) -> Self {
        Self {
            runtime,
            task_runtime,
            slots: RwLock::new(BTreeMap::new()),
            decoders: RwLock::default(),
            page_readers: RwLock::default(),
            text_readers: RwLock::default(),
            font_readers: RwLock::default(),
            model_readers: RwLock::default(),
            archive_readers: RwLock::default(),
            generation: AtomicU64::new(0),
            next_invocation: AtomicU64::new(1),
        }
    }

    /// 加载新的插件 generation，并对旧 session 执行 drain-and-swap。
    pub fn reload(&self) -> Result<(), String> {
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        let service_root = self.runtime.service_root();
        let specs = native_plugin_specs(&service_root);
        let next = self.load_slots(generation, &specs)?;
        let decoders = Arc::new(DecoderTable::new(&service_root, &specs));
        let page_readers = Arc::new(PageReaderTable::new(&service_root, &specs));
        let text_readers = Arc::new(TextReaderTable::new(&service_root, &specs));
        let asset_table = |kind| Arc::new(AssetReaderTable::new(kind, &service_root, &specs));
        let font_readers = asset_table(ReaderKind::Font);
        let model_readers = asset_table(ReaderKind::Model);
        let archive_readers = Arc::new(ArchiveReaderTable::new(&service_root, &specs));
        if generation == 1 {
            decoders.clear_leftovers();
            page_readers.clear_leftovers();
            text_readers.clear_leftovers();
            font_readers.clear_leftovers();
            model_readers.clear_leftovers();
            archive_readers.clear_leftovers();
        }
        let previous = {
            let mut slots = self
                .slots
                .write()
                .map_err(|_| "Momo 插件 generation 状态锁已损坏。".to_string())?;
            let previous = std::mem::replace(&mut *slots, next);
            for slot in previous.values() {
                slot.draining.store(true, Ordering::Release);
            }
            *self
                .decoders
                .write()
                .map_err(|_| "Momo 图片解码插件表的锁已损坏。".to_string())? = decoders;
            *self
                .page_readers
                .write()
                .map_err(|_| "Momo 取页插件表的锁已损坏。".to_string())? = page_readers;
            *self
                .text_readers
                .write()
                .map_err(|_| "Momo 文字书插件表的锁已损坏。".to_string())? = text_readers;
            *self
                .archive_readers
                .write()
                .map_err(|_| "Momo 压缩包插件表的锁已损坏。".to_string())? = archive_readers;
            for (table, next) in [
                (&self.font_readers, font_readers),
                (&self.model_readers, model_readers),
            ] {
                *table
                    .write()
                    .map_err(|_| "Momo 打开文件的插件表的锁已损坏。".to_string())? = next;
            }
            previous
        };
        drain_slots(previous);
        Ok(())
    }

    fn decoders(&self) -> Arc<DecoderTable> {
        self.decoders
            .read()
            .map(|table| table.clone())
            .unwrap_or_default()
    }

    fn page_readers(&self) -> Arc<PageReaderTable> {
        self.page_readers
            .read()
            .map(|table| table.clone())
            .unwrap_or_default()
    }

    fn text_readers(&self) -> Arc<TextReaderTable> {
        self.text_readers
            .read()
            .map(|table| table.clone())
            .unwrap_or_default()
    }

    fn archive_readers(&self) -> Arc<ArchiveReaderTable> {
        self.archive_readers
            .read()
            .map(|table| table.clone())
            .unwrap_or_default()
    }

    fn asset_readers(&self, kind: ReaderKind) -> Arc<AssetReaderTable> {
        let table = match kind {
            ReaderKind::Font => &self.font_readers,
            ReaderKind::Model => &self.model_readers,
        };
        table.read().map(|table| table.clone()).unwrap_or_default()
    }

    fn load_slots(
        &self,
        generation: u64,
        specs: &[NativePluginSpec],
    ) -> Result<BTreeMap<String, Arc<PluginSlot>>, String> {
        let mut slots = BTreeMap::new();
        for spec in specs {
            let plugin_id = spec.manifest.plugin_id.clone();
            let loaded = match load_plugin(&self.runtime, &self.task_runtime, spec, generation) {
                Ok(loaded) => loaded,
                Err(error) => {
                    crate::app_log!(
                        "error",
                        "plugin.runtime",
                        "candidateLoadFailed",
                        "候选插件 generation 加载失败，继续保留当前 generation。",
                        serde_json::json!({ "pluginId": plugin_id, "generation": generation, "error": error })
                    );
                    drain_slots(slots);
                    return Err(format!(
                        "plugin generation {generation} rejected by {plugin_id}: {error}"
                    ));
                }
            };
            slots.insert(
                plugin_id,
                Arc::new(PluginSlot {
                    session: Some(loaded.session),
                    ui: Some(loaded.ui),
                    generation,
                    active_calls: AtomicUsize::new(0),
                    draining: AtomicBool::new(false),
                    error: None,
                }),
            );
        }
        Ok(slots)
    }

    fn call(&self, plugin_id: &str, method: &str, payload: Value) -> Result<Value, String> {
        let slot = self
            .slots
            .read()
            .map_err(|_| "Momo 插件 generation 状态锁已损坏。".to_string())?
            .get(plugin_id)
            .cloned()
            .ok_or_else(|| format!("plugin is unavailable: {plugin_id}"))?;
        if slot.draining.load(Ordering::Acquire) {
            return Err(format!("plugin is reloading: {plugin_id}"));
        }
        let session = slot.session.as_ref().cloned().ok_or_else(|| {
            slot.error
                .clone()
                .unwrap_or_else(|| "插件未加载。".to_string())
        })?;
        slot.active_calls.fetch_add(1, Ordering::AcqRel);
        let result = if slot.draining.load(Ordering::Acquire) {
            Err(format!("plugin is reloading: {plugin_id}"))
        } else {
            call_backend_session(
                &session,
                slot.generation,
                &self.next_invocation,
                method,
                payload,
            )
        };
        slot.active_calls.fetch_sub(1, Ordering::AcqRel);
        result
    }

    /// 发一次界面调用。只占用界面通道，不和同一插件的普通调用互相排队。
    fn call_ui(
        &self,
        plugin_id: &str,
        method: &str,
        payload: Value,
        deadline: Instant,
        cancellation: &PluginUiCancellation,
    ) -> Result<Value, PluginCallError> {
        let unavailable = |reason: String| PluginCallError::new(PLUGIN_UNAVAILABLE, reason);
        let slot = self
            .slots
            .read()
            .map_err(|_| unavailable("Momo 插件 generation 状态锁已损坏。".to_string()))?
            .get(plugin_id)
            .cloned()
            .ok_or_else(|| unavailable(format!("插件没有加载：{plugin_id}")))?;
        // 界面通道关闭后会让等待中的调用立即返回，不用计入 drain 的调用数。
        let lane = slot
            .ui
            .as_ref()
            .ok_or_else(|| unavailable(format!("插件没有加载：{plugin_id}")))?;
        lane.call(method, payload, deadline, cancellation)
    }

    fn unavailable_reason(&self, plugin_id: &str) -> Result<Option<String>, String> {
        let slots = self
            .slots
            .read()
            .map_err(|_| "Momo 插件 generation 状态锁已损坏。".to_string())?;
        plugin_slot_unavailable_reason(plugin_id, slots.get(plugin_id).map(Arc::as_ref))
    }
}

/// 普通调用的进程放弃重启时的错误，带合同里的错误码；其他情况为空。
pub(crate) fn plugin_process_error(plugin_id: &str) -> Option<PluginCallError> {
    let host = active_host().ok()?;
    let slots = host.slots.read().ok()?;
    match slots.get(plugin_id)?.session.as_ref()? {
        PluginBackendSession::Process(process) => process.unavailable_error(),
        PluginBackendSession::Abi(_) => None,
    }
}

/// 将当前 generation 的插件槽位收窄为可用、不可用或状态错误三种结果。
fn plugin_slot_unavailable_reason(
    plugin_id: &str,
    slot: Option<&PluginSlot>,
) -> Result<Option<String>, String> {
    let slot = slot.ok_or_else(|| format!("插件未加载到当前 Host generation：{plugin_id}"))?;
    if slot.draining.load(Ordering::Acquire) {
        return Ok(Some("插件正在重新加载。".to_string()));
    }
    if let Some(error) = slot.error.as_ref() {
        return Ok(Some(error.clone()));
    }
    if slot.session.is_none() {
        return Ok(Some("插件未加载。".to_string()));
    }
    if let Some(PluginBackendSession::Process(process)) = slot.session.as_ref() {
        return Ok(process.unavailable_error().map(|error| error.message));
    }
    Ok(None)
}

/// 保留健康插件的 None，同时将 Host 或插件状态错误转为不可用原因。
fn resolve_plugin_unavailable_reason(reason: Result<Option<String>, String>) -> Option<String> {
    match reason {
        Ok(reason) => reason,
        Err(error) => Some(error),
    }
}

/// 让 RepositoryService 内部的插件调用复用 Momo 管理的唯一独立 Host。
pub fn install_host(host: Arc<MomoPluginRuntime>) -> Result<(), String> {
    let mut slot = host_slot()
        .write()
        .map_err(|_| "Momo 插件 Host 状态锁已损坏。".to_string())?;
    *slot = Some(host);
    Ok(())
}

#[cfg(test)]
thread_local! {
    /// 测试只给当前线程装宿主：全局槽位一旦装上，并行跑的其他测试就用不了它们的本地适配器。
    static TEST_HOST: std::cell::RefCell<Option<Arc<MomoPluginRuntime>>> =
        const { std::cell::RefCell::new(None) };
}

/// 测试线程的宿主装了这个插件没有；没装的由测试适配器代替。
#[cfg(test)]
fn test_host_has(plugin_id: &str) -> bool {
    active_host().is_ok_and(|host| {
        host.slots
            .read()
            .is_ok_and(|slots| slots.contains_key(plugin_id))
    })
}

fn active_host() -> Result<Arc<MomoPluginRuntime>, String> {
    #[cfg(test)]
    if let Some(host) = TEST_HOST.with(|host| host.borrow().clone()) {
        return Ok(host);
    }
    host_slot()
        .read()
        .map_err(|_| "Momo 插件 Host 状态锁已损坏。".to_string())?
        .clone()
        .ok_or_else(|| "Momo 独立插件 Host 尚未启动。".to_string())
}

pub fn call_plugin(plugin_id: &str, method: &str, payload: Value) -> Result<Value, String> {
    #[cfg(test)]
    if plugin_id == "momobako.local-filesystem"
        && (crate::services::repository::local_filesystem_adapter_enabled()
            || payload.get("repoRoot").is_some())
        && !test_host_has(plugin_id)
    {
        return crate::services::repository::call_local_filesystem(method, payload);
    }
    #[cfg(test)]
    if plugin_id == "momobako.netease.source"
        && crate::services::repository::local_filesystem_adapter_enabled()
    {
        if let Err(error) = active_host() {
            if error == "Momo 独立插件 Host 尚未启动。" {
                return Ok(match method {
                    "filesystem.listDirectoryPage" => serde_json::json!({
                        "entries": [],
                        "totalEntries": 0,
                    }),
                    "filesystem.listFiles" | "filesystem.listTree" | "filesystem.listDirectory" => {
                        serde_json::json!([])
                    }
                    _ => serde_json::json!({}),
                });
            }
        }
    }
    let protocol_id = format!("momobako.{}", plugin_permissions::normalized_method(method));
    active_host()?.call(plugin_id, &protocol_id, payload)
}

/// 发一次界面调用；来源、素材和权限由 `repository/plugin/ui_call.rs` 查过，这里只管执行。
pub(crate) fn call_plugin_ui(
    plugin_id: &str,
    method: &str,
    payload: Value,
    deadline: Instant,
    cancellation: &PluginUiCancellation,
) -> Result<Value, PluginCallError> {
    active_host()
        .map_err(|error| PluginCallError::new(PLUGIN_UNAVAILABLE, error))?
        .call_ui(plugin_id, method, payload, deadline, cancellation)
}

pub fn plugin_unavailable_reason(plugin_id: &str) -> Option<String> {
    resolve_plugin_unavailable_reason(
        active_host().and_then(|host| host.unavailable_reason(plugin_id)),
    )
}

pub fn reload_plugins() -> Result<(), String> {
    active_host()?.reload()
}

fn load_plugin(
    runtime: &RepositoryRuntime,
    task_runtime: &Arc<MomoTaskRuntime>,
    spec: &NativePluginSpec,
    generation: u64,
) -> Result<LoadedPlugin, String> {
    let plugin_id = spec.manifest.plugin_id.clone();
    let (stage_root, expected_manifest) = stage_plugin(spec, &runtime.service_root())?;
    let data_dir = plugin_data_dir(&runtime.service_root(), &plugin_id);
    fs::create_dir_all(&data_dir).map_err(|error| error.to_string())?;
    let config_values = runtime
        .repository_state
        .get_plugin_config(plugin_id.clone())
        .map(|snapshot| snapshot.values)
        .unwrap_or_default();
    let config = serde_json::json!({
        "pluginId": plugin_id,
        "pluginDataDir": data_dir,
        "serviceRootDir": runtime.service_root(),
        "pluginConfig": config_values,
        "_mutsuki": { "runtime_dir": stage_root },
    });
    let library_path = artifact_path(&stage_root, &expected_manifest.artifact.path)?;
    if spec.manifest.runtime == "process" {
        return load_process_plugin(
            ProcessLaunch {
                plugin_id,
                lane: "main",
                executable: library_path,
                runtime_dir: stage_root,
                runtime: config,
            },
            ProcessPolicy::default(),
        );
    }
    // 权限以产品清单为准，每个插件拿到的任务网关只按它自己的声明放行。
    let gateway = Arc::new(PermissionedTaskGateway::new(
        &spec.manifest,
        task_runtime.clone(),
    ));
    let load_session = move |host_config: PluginHostConfig| {
        PluginSession::load(PluginLoadRequest {
            library_path: library_path.clone(),
            expected_manifest: expected_manifest.clone(),
            config: Some(config.clone()),
            host_context: PluginHostContext::default().with_task_gateway(gateway.clone()),
            host_config,
        })
        .map_err(|error| error.to_string())
    };
    let session = load_session(PluginHostConfig::default())?;
    let factory: SessionFactory = Arc::new(move || {
        // 界面会话一次只跑一个调用，不需要默认的四个工作线程。
        let session = load_session(PluginHostConfig {
            work_workers: 1,
            ..PluginHostConfig::default()
        })?;
        let next_invocation = AtomicU64::new(1);
        Ok(Box::new(move |method: &str, payload| {
            call_session(
                &session,
                generation,
                &next_invocation,
                &format!("momobako.{method}"),
                payload,
            )
        }))
    });
    let ui_plugin_id = plugin_id.clone();
    Ok(LoadedPlugin {
        session: PluginBackendSession::Abi(Arc::new(session)),
        ui: UiLane::new(
            plugin_id,
            PLUGIN_UI_RESPONSE_LIMIT,
            Box::new(move || {
                UiBackend::Session(SessionBackend::new(
                    ui_plugin_id.clone(),
                    factory.clone(),
                    RestartPolicy::default(),
                ))
            }),
        ),
    })
}

/// 启动进程插件。普通调用的进程随加载启动，界面进程等第一次界面调用才起。
fn load_process_plugin(
    launch: ProcessLaunch,
    policy: ProcessPolicy,
) -> Result<LoadedPlugin, String> {
    let supervisor = ProcessSupervisor::new(launch.clone(), policy.clone());
    supervisor.start()?;
    let plugin_id = launch.plugin_id.clone();
    let ui_launch = ProcessLaunch {
        lane: "ui",
        ..launch
    };
    let ui_policy = ProcessPolicy {
        max_response_bytes: Some(PLUGIN_UI_RESPONSE_LIMIT + PROCESS_RESPONSE_OVERHEAD),
        ..policy
    };
    Ok(LoadedPlugin {
        session: PluginBackendSession::Process(Arc::new(supervisor)),
        ui: UiLane::new(
            plugin_id,
            PLUGIN_UI_RESPONSE_LIMIT,
            Box::new(move || UiBackend::Process {
                supervisor: Arc::new(ProcessSupervisor::new(ui_launch.clone(), ui_policy.clone())),
                next_request: 0,
            }),
        ),
    })
}

fn stage_plugin(
    spec: &NativePluginSpec,
    service_root: &Path,
) -> Result<(PathBuf, PluginManifest), String> {
    let stage_root = if spec.archive_path.is_dir() {
        spec.archive_path.clone()
    } else {
        let cache_root = service_root
            .join("mutsuki-plugin-cache")
            .join(cache_name(&spec.package_hash)?);
        if !cache_root.is_dir() {
            let cache_parent = cache_root
                .parent()
                .ok_or_else(|| "invalid plugin cache path".to_string())?;
            fs::create_dir_all(cache_parent).map_err(|error| error.to_string())?;
            let temporary_root = cache_parent.join(format!(
                ".staging-{}-{}",
                std::process::id(),
                spec.package_hash.trim_start_matches("sha256:")
            ));
            if temporary_root.exists() {
                fs::remove_dir_all(&temporary_root).map_err(|error| error.to_string())?;
            }
            fs::create_dir_all(&temporary_root).map_err(|error| error.to_string())?;
            let file = File::open(&spec.archive_path).map_err(|error| error.to_string())?;
            let mut archive = zip::ZipArchive::new(file).map_err(|error| error.to_string())?;
            if let Err(error) =
                extract_zip_plugin(&mut archive, &spec.manifest_prefix, &temporary_root)
            {
                let _ = fs::remove_dir_all(&temporary_root);
                return Err(error);
            }
            if let Err(error) = read_staged_plugin_manifest(&temporary_root, spec) {
                let _ = fs::remove_dir_all(&temporary_root);
                return Err(error);
            }
            match fs::rename(&temporary_root, &cache_root) {
                Ok(()) => {}
                Err(_) if cache_root.is_dir() => {
                    let _ = fs::remove_dir_all(&temporary_root);
                }
                Err(error) => {
                    let _ = fs::remove_dir_all(&temporary_root);
                    return Err(error.to_string());
                }
            }
        }
        cache_root
    };
    let expected_manifest = read_staged_plugin_manifest(&stage_root, spec)?;
    Ok((stage_root, expected_manifest))
}

fn read_staged_plugin_manifest(
    stage_root: &Path,
    spec: &NativePluginSpec,
) -> Result<PluginManifest, String> {
    let manifest_path = stage_root.join("plugin.toml");
    let manifest_raw = fs::read_to_string(&manifest_path).map_err(|error| {
        format!(
            "plugin.toml unavailable for {}: {error}",
            spec.manifest.plugin_id
        )
    })?;
    let expected_manifest = toml::from_str::<PluginManifest>(&manifest_raw).map_err(|error| {
        format!(
            "invalid plugin.toml for {}: {error}",
            spec.manifest.plugin_id
        )
    })?;
    if expected_manifest.plugin_id != spec.manifest.plugin_id
        || expected_manifest.version != spec.manifest.version
    {
        return Err(format!(
            "Momo/Mutsuki manifest mismatch for {}",
            spec.manifest.plugin_id
        ));
    }
    let library_path = artifact_path(&stage_root, &expected_manifest.artifact.path)?;
    verify_artifact_hash(&library_path, &expected_manifest.artifact.sha256)?;
    Ok(expected_manifest)
}

fn artifact_path(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let relative_path = Path::new(relative);
    if relative_path.as_os_str().is_empty()
        || relative_path.is_absolute()
        || relative_path
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::Prefix(_)))
    {
        return Err(format!("invalid plugin artifact path: {relative}"));
    }
    let path = root.join(relative_path);
    if !path.is_file() {
        return Err(format!("plugin artifact is missing: {}", path.display()));
    }
    Ok(path)
}

fn verify_artifact_hash(path: &Path, expected: &str) -> Result<(), String> {
    let expected = expected
        .strip_prefix("sha256:")
        .ok_or_else(|| format!("plugin artifact hash is invalid: {expected}"))?;
    let mut hasher = Sha256::new();
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let actual = hex::encode(hasher.finalize());
    if actual != expected {
        return Err(format!(
            "plugin artifact hash mismatch: expected sha256:{expected}, got sha256:{actual}"
        ));
    }
    Ok(())
}

fn cache_name(package_hash: &str) -> Result<String, String> {
    let digest = package_hash
        .strip_prefix("sha256:")
        .filter(|value| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        })
        .ok_or_else(|| format!("invalid plugin package hash: {package_hash}"))?;
    Ok(format!("plugin-{digest}"))
}

fn call_backend_session(
    session: &PluginBackendSession,
    generation: u64,
    next_invocation: &AtomicU64,
    protocol_id: &str,
    payload: Value,
) -> Result<Value, String> {
    match session {
        PluginBackendSession::Abi(session) => {
            call_session(session, generation, next_invocation, protocol_id, payload)
                .map_err(|failure| failure.error.into())
        }
        PluginBackendSession::Process(process) => {
            let request_id = next_invocation.fetch_add(1, Ordering::Relaxed);
            let method = protocol_id.strip_prefix("momobako.").unwrap_or(protocol_id);
            process
                .call(request_id, method, payload)
                .map_err(String::from)
        }
    }
}

/// 在进程内会话里执行一次调用，先转交插件写的日志，再交回输出或原因。
fn call_session(
    session: &PluginSession,
    generation: u64,
    next_invocation: &AtomicU64,
    protocol_id: &str,
    payload: Value,
) -> Result<Value, SessionFailure> {
    let plugin_id = session.manifest().plugin_id.clone();
    let repo_id = payload
        .get("repoId")
        .and_then(Value::as_str)
        .map(str::to_string);
    let failure = |broken| {
        move |message| SessionFailure {
            error: PluginCallError::new(PLUGIN_CALL_FAILED, message),
            broken,
        }
    };
    // 走到响应以前就失败，说明会话的收发已经对不上，不能接着用。
    let entry = run_session(session, generation, next_invocation, protocol_id, payload)
        .map_err(failure(true))?;
    plugin_events::settle_call(
        &plugin_id,
        repo_id.as_deref(),
        entry,
        &mut plugin_events::write_system_log,
    )
    .map_err(failure(false))
}

fn run_session(
    session: &PluginSession,
    generation: u64,
    next_invocation: &AtomicU64,
    protocol_id: &str,
    payload: Value,
) -> Result<EntryCompletion, String> {
    let plugin_id = &session.manifest().plugin_id;
    let runner_id = format!("{plugin_id}.runner");
    let runner = session
        .runner(&runner_id)
        .or_else(|| session.runners().next().cloned())
        .ok_or_else(|| format!("plugin runner is unavailable: {runner_id}"))?;
    let invocation_id = format!(
        "momobako.plugin.{}",
        next_invocation.fetch_add(1, Ordering::Relaxed)
    );
    let task_id = format!("{invocation_id}.task");
    let batch_id = format!("{invocation_id}.batch");
    let lease_id = format!("{invocation_id}.lease");
    let binding_id = format!("binding:{}:{protocol_id}", session.manifest().plugin_id);
    let mut task = Task::new(task_id.clone(), protocol_id, payload);
    task.target_binding_id = Some(binding_id);
    task.runner_hint = Some(runner.descriptor().runner_id.clone());
    let lease = TaskLease {
        lease_id: lease_id.clone(),
        task_id: task_id.clone(),
        attempt_generation: 1,
        runner_id: runner.descriptor().runner_id.clone(),
        executor_id: "momobako.plugin-host".to_string(),
        registry_generation: generation,
        acquired_at_step: 0,
        expires_at_step: None,
    };
    let entry = BatchEntry {
        entry_id: format!("{invocation_id}.entry"),
        task_id: task_id.clone(),
        trace_id: task.trace_id.clone(),
        parent_id: None,
        payload_index: 0,
        resource_requirement_indices: Vec::new(),
        cancel_index: None,
        deadline_tick: None,
        priority: task.priority,
        lane: DispatchLane::Normal,
        ordering: OrderingRequirement::None,
    };
    let batch = WorkBatch {
        batch_id: batch_id.clone(),
        tick_id: format!("{invocation_id}.tick"),
        batch_key: format!("plugin:{}", session.manifest().plugin_id),
        entries: vec![entry],
        payload: BatchPayload::Row(RowPayload {
            rows: vec![serde_json::to_value(&task).map_err(|error| error.to_string())?],
        }),
        resource_plan: WorkResourcePlan::empty(),
        task_leases: vec![lease],
    };
    let context = RunnerContext::new(
        generation,
        0,
        "momobako.plugin-host",
        vec![lease_id],
        invocation_id,
    )
    .with_batch(batch_id, 1);
    let completion = runner
        .run_batch(context, batch)
        .map_err(|error| format!("{}: {:?}", error.error.route, error.error.evidence))?;
    completion
        .results
        .into_iter()
        .next()
        .ok_or_else(|| "plugin returned an empty completion batch".to_string())
}

fn drain_slots(slots: BTreeMap<String, Arc<PluginSlot>>) {
    let started = Instant::now();
    for (plugin_id, slot) in slots.into_iter() {
        if let Some(ui) = slot.ui.as_ref() {
            ui.close();
        }
        while slot.active_calls.load(Ordering::Acquire) != 0
            && started.elapsed() < PLUGIN_RELOAD_DRAIN_TIMEOUT
        {
            thread::sleep(Duration::from_millis(10));
        }
        if slot.active_calls.load(Ordering::Acquire) != 0 {
            crate::app_log!(
                "error",
                "plugin.runtime",
                "drainTimeout",
                "独立 ABI 插件 reload drain 超时。",
                serde_json::json!({ "pluginId": plugin_id, "activeCalls": slot.active_calls.load(Ordering::Acquire) })
            );
        }
        if let Some(session) = slot.session.as_ref() {
            match session {
                PluginBackendSession::Abi(session) => {
                    let _ = session.dispose();
                }
                PluginBackendSession::Process(process) => process.terminate(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_target_is_explicitly_plugin_scoped() {
        let plugin_id = "momobako.source.eagle-library";
        let method = "filesystem.listFiles";
        assert_eq!(
            format!("binding:{plugin_id}:momobako.{method}"),
            "binding:momobako.source.eagle-library:momobako.filesystem.listFiles"
        );
    }

    #[test]
    fn healthy_plugin_reason_remains_none() {
        assert_eq!(resolve_plugin_unavailable_reason(Ok(None)), None);
    }

    #[test]
    fn plugin_and_host_errors_are_preserved() {
        assert_eq!(
            resolve_plugin_unavailable_reason(Ok(Some("插件加载失败。".to_string()))),
            Some("插件加载失败。".to_string())
        );
        assert_eq!(
            resolve_plugin_unavailable_reason(Err("Momo 独立插件 Host 尚未启动。".to_string())),
            Some("Momo 独立插件 Host 尚未启动。".to_string())
        );
    }

    #[test]
    fn missing_plugin_generation_is_unavailable() {
        let error = plugin_slot_unavailable_reason("momobako.local-filesystem", None)
            .expect_err("missing generation slot should be unavailable");

        assert!(error.contains("momobako.local-filesystem"));
        assert!(error.contains("未加载到当前 Host generation"));
    }

    #[test]
    fn unloaded_and_draining_slots_remain_unavailable() {
        let unloaded = PluginSlot {
            session: None,
            ui: None,
            generation: 1,
            active_calls: AtomicUsize::new(0),
            draining: AtomicBool::new(false),
            error: None,
        };
        assert_eq!(
            plugin_slot_unavailable_reason("momobako.local-filesystem", Some(&unloaded)),
            Ok(Some("插件未加载。".to_string()))
        );

        let draining = PluginSlot {
            draining: AtomicBool::new(true),
            ..unloaded
        };
        assert_eq!(
            plugin_slot_unavailable_reason("momobako.local-filesystem", Some(&draining)),
            Ok(Some("插件正在重新加载。".to_string()))
        );
    }
}
