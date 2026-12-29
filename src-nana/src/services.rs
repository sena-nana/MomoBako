//! Nana 宿主使用的共享应用服务组合。
//!
//! 每个应用服务都由同一个 `RepositoryRuntime` 构造，保证读写锁、事件 sink 和任务 runner 只有一份所有权；
//! 派发层在任务线程里同步调用它们。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::backend::RepositoryRuntime;
use crate::backend::app::{
    FileBrowserService, PluginService, RepositoryCollections, RepositoryDuplicates,
    RepositoryInteractionService, RepositoryManagementService, RepositoryQueryService,
    RepositoryTags, SystemService, TaskService,
};
use crate::backend::services::mutsuki_runner::MomoTaskRuntime;
use crate::settings::{self, ApplicationSettings, SettingsStore};

/// Nana Runtime 的领域服务依赖集合。
pub struct NativeServices {
    pub runtime: RepositoryRuntime,
    pub repository_query: RepositoryQueryService,
    pub duplicates: RepositoryDuplicates,
    pub file_browser: FileBrowserService,
    pub repository_interaction: RepositoryInteractionService,
    pub collections: RepositoryCollections,
    pub repository_management: RepositoryManagementService,
    pub tags: RepositoryTags,
    pub plugin: PluginService,
    pub system: SystemService,
    pub tasks: TaskService,
    pub settings: SettingsStore,
    host_events: Mutex<Option<mpsc::Receiver<crate::backend::services::host_events::HostEvent>>>,
    /// 宿主事件线程的停止标记和句柄，服务销毁时在运行时关闭前回收。
    host_events_stop: Arc<AtomicBool>,
    host_events_handle: Mutex<Option<JoinHandle<()>>>,
    /// 任务观察线程的停止标记和句柄，服务销毁时置真并等待退出。
    task_watch_stop: Arc<AtomicBool>,
    task_watch_handle: Mutex<Option<JoinHandle<()>>>,
}

impl NativeServices {
    /// 启动一次领域 Runtime，所有应用服务绑定到同一实例。服务目录按布局取（`app_paths.rs`）；
    /// 日志器起来以后接上随附插件和插件宿主（`plugin_host.rs`）。
    pub fn start() -> Result<Self, String> {
        let locations = crate::app_paths::current();
        let runtime = RepositoryRuntime::start_at(locations.service_root.clone())?;
        let (sink, receiver) = crate::backend::services::host_events::host_event_channel();
        if let Err(error) = runtime.set_event_sink(Arc::clone(&sink)) {
            eprintln!("Nana 资源库结构事件绑定失败：{error}");
        }
        match crate::backend::services::logging::init_app_logger(runtime.service_root()) {
            Ok(logger) => {
                if let Err(error) = logger.set_event_sink(sink) {
                    eprintln!("Nana 日志事件绑定失败：{error}");
                }
            }
            Err(error) => eprintln!("Nana 应用日志器启动失败：{error}"),
        }
        let task_runtime = Arc::new(MomoTaskRuntime::new(runtime.clone()));
        let plugin_report = crate::plugin_host::start(locations, &runtime, &task_runtime);
        if plugin_report.degraded() {
            eprintln!(
                "Nana 插件能力处于降级状态：随附插件={}、外部程序={}、插件宿主={}；可在插件管理页重试。",
                plugin_report.bundled_plugins,
                plugin_report.external_tools,
                plugin_report.plugin_host
            );
            momobako_backend::app_log!(
                "warn",
                "plugin.startup",
                "degraded",
                "插件能力处于降级状态，可在插件管理页重试。",
                serde_json::json!({
                    "bundledPlugins": plugin_report.bundled_plugins,
                    "externalTools": plugin_report.external_tools,
                    "pluginHost": plugin_report.plugin_host,
                })
            );
        }
        Ok(Self {
            repository_query: RepositoryQueryService::new(runtime.clone()),
            duplicates: RepositoryDuplicates::new(runtime.clone()),
            file_browser: FileBrowserService::new(runtime.clone()),
            repository_interaction: RepositoryInteractionService::new(runtime.clone()),
            collections: RepositoryCollections::new(runtime.clone()),
            repository_management: RepositoryManagementService::new(runtime.clone()),
            tags: RepositoryTags::new(runtime.clone()),
            plugin: PluginService::new(runtime.clone()),
            system: SystemService::new(runtime.clone()),
            tasks: TaskService::new(task_runtime),
            settings: SettingsStore::new(settings::default_path()),
            runtime,
            host_events: Mutex::new(Some(receiver)),
            host_events_stop: Arc::new(AtomicBool::new(false)),
            host_events_handle: Mutex::new(None),
            task_watch_stop: Arc::new(AtomicBool::new(false)),
            task_watch_handle: Mutex::new(None),
        })
    }

    /// 在独立线程里把宿主事件交给界面。通道只消费一次。
    pub fn pump_host_events<F>(&self, dispatch: F)
    where
        F: Fn(crate::backend::services::host_events::HostEvent) + Send + 'static,
    {
        let Some(receiver) = self.take_host_events() else {
            return;
        };
        let stop = Arc::clone(&self.host_events_stop);
        let started = std::thread::Builder::new()
            .name("nana-host-events".into())
            .spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    match receiver.recv_timeout(Duration::from_millis(100)) {
                        Ok(event) => dispatch(event),
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            eprintln!("Nana 宿主事件通道已关闭");
                            break;
                        }
                    }
                }
            });
        match started {
            Ok(handle) => match self.host_events_handle.lock() {
                Ok(mut slot) => *slot = Some(handle),
                Err(error) => {
                    eprintln!("Nana 宿主事件线程句柄锁失效，线程将在停止信号后退出：{error}");
                }
            },
            Err(error) => eprintln!("Nana 宿主事件线程启动失败：{error}"),
        }
    }

    /// 在独立线程里观察运行中的任务，有变化就把活动任务交给界面，见 `task_watch`。
    pub fn watch_tasks<F>(&self, dispatch: F)
    where
        F: Fn(Vec<crate::backend::services::repository::TaskProgressSnapshot>) + Send + 'static,
    {
        let stop = Arc::clone(&self.task_watch_stop);
        let tasks = self.tasks.clone();
        let started = std::thread::Builder::new()
            .name("nana-task-watch".into())
            .spawn(move || {
                let mut watch = crate::task_watch::TaskWatch::default();
                while !stop.load(Ordering::Acquire) {
                    if let Some(active) =
                        watch.poll(&tasks.active_task_ids(), || tasks.progress_snapshots())
                    {
                        dispatch(active);
                    }
                    // 可中断的短睡眠让服务销毁时无需等完整轮询周期。
                    for _ in 0..25 {
                        if stop.load(Ordering::Acquire) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
            });
        match started {
            Ok(handle) => match self.task_watch_handle.lock() {
                Ok(mut slot) => *slot = Some(handle),
                Err(error) => {
                    eprintln!("Nana 任务观察线程句柄锁失效，线程将在停止信号后退出：{error}");
                }
            },
            Err(error) => eprintln!("Nana 任务观察线程启动失败，任务弹层不会更新：{error}"),
        }
    }

    /// 取出宿主事件接收端。通道只交给一个消费线程。
    pub fn take_host_events(
        &self,
    ) -> Option<mpsc::Receiver<crate::backend::services::host_events::HostEvent>> {
        match self.host_events.lock() {
            Ok(mut receiver) => receiver.take(),
            Err(error) => {
                eprintln!("Nana 宿主事件通道锁失效：{error}");
                None
            }
        }
    }

    pub fn load_settings(&self) -> Result<(ApplicationSettings, Option<String>), String> {
        self.settings.load_or_recover()
    }

    pub fn save_settings(
        &self,
        settings: &ApplicationSettings,
    ) -> Result<ApplicationSettings, String> {
        settings.validate()?;
        self.settings.save(settings)?;
        Ok(settings.clone())
    }
}

impl Drop for NativeServices {
    fn drop(&mut self) {
        // 后台同步停在两段之间，写好的留着，下次打开接着做。
        for task_id in self.tasks.active_task_ids() {
            if task_id.starts_with(crate::dispatch::workspace::QUIET_SYNC_PREFIX) {
                self.tasks.cancel(&task_id);
            }
        }
        self.host_events_stop.store(true, Ordering::Release);
        self.task_watch_stop.store(true, Ordering::Release);
        // 先收回观察线程，再销毁 RepositoryRuntime，避免线程在服务依赖被拆掉后继续读快照。
        if let Ok(mut slot) = self.task_watch_handle.lock() {
            if let Some(handle) = slot.take() {
                if handle.join().is_err() {
                    eprintln!("Nana 任务观察线程异常退出");
                }
            }
        }
        if let Ok(mut slot) = self.host_events_handle.lock() {
            if let Some(handle) = slot.take() {
                if handle.join().is_err() {
                    eprintln!("Nana 宿主事件线程异常退出");
                }
            }
        }
        self.runtime.shutdown_helpers();
    }
}
