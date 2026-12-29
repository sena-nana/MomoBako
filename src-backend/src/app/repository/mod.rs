//! 资源库的应用服务：查询、文件浏览、合集、交互（播放集、智能文件夹、动作、访问记录）、查重和管理。

mod archive;
mod browser;
mod collections;
mod duplicates;
mod interaction;
mod management;
mod query;
mod tags;
mod works;

pub use browser::FileBrowserService;
pub use collections::RepositoryCollections;
pub use duplicates::RepositoryDuplicates;
pub use interaction::RepositoryInteractionService;
pub use management::RepositoryManagementService;
pub use query::RepositoryQueryService;
pub use tags::RepositoryTags;
pub use works::WorkFile;
