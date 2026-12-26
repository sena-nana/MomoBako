//! MomoBako 宿主无关领域服务库。
//!
//! 领域服务（services）和宿主调用的应用层接口（app）住在这个 crate。Nana 宿主（`src-nana`）和 Eagle 来源插件依赖这里，
//! 不把窗口、界面框架或宿主的事件循环编进领域代码。

pub mod app;
pub mod services;

#[cfg(test)]
mod tests;

pub use services::host_events::{host_event_channel, HostEvent, HostEventSink};

pub use services::repository::eagle_import::source_adapter::{
    build_eagle_source_snapshot, unread_eagle_smart_folders, EagleSourceDiscoveredFile,
    EagleSourceEntry, EagleSourceEntryKind, EagleSourceSnapshot,
};
pub use services::runtime::RepositoryRuntime;
