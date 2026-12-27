//! MomoBako 内建 Mutsuki 长任务 runner 组合入口。

#[cfg(test)]
mod cancellation_tests;
mod operations;
mod protocols;
mod task_runtime;

pub use protocols::{
    ArchiveExtract, ArchiveImport, EagleImport, EntryCopy, EntryDelete, EntryImport, EntryMove,
    MetadataLookup, OperationApply, OrganizePlanRun, OrganizeRun, PlaybackPrepare,
    PlaylistDownload, RepositoryActionRun, RepositoryAttach, RepositoryCreate, RepositoryExport,
    RepositoryImport, RepositoryRelocate, RepositorySync, TaskOutput, TaskProtocol,
    ThumbnailRequestTask,
};
pub use protocols::{
    PROTOCOL_ARCHIVE_EXTRACT, PROTOCOL_ARCHIVE_IMPORT, PROTOCOL_EAGLE_IMPORT, PROTOCOL_ENTRY_COPY,
    PROTOCOL_ENTRY_DELETE, PROTOCOL_ENTRY_IMPORT, PROTOCOL_ENTRY_MOVE, PROTOCOL_METADATA_LOOKUP,
    PROTOCOL_OPERATION_APPLY, PROTOCOL_ORGANIZE_PLAN, PROTOCOL_ORGANIZE_RUN,
    PROTOCOL_PLAYBACK_PREPARE, PROTOCOL_PLAYLIST_DOWNLOAD, PROTOCOL_REPOSITORY_ACTION_RUN,
    PROTOCOL_REPOSITORY_ATTACH, PROTOCOL_REPOSITORY_CREATE, PROTOCOL_REPOSITORY_EXPORT,
    PROTOCOL_REPOSITORY_IMPORT, PROTOCOL_REPOSITORY_RELOCATE, PROTOCOL_REPOSITORY_SYNC,
    PROTOCOL_THUMBNAIL_REQUEST,
};
pub use task_runtime::MomoTaskRuntime;
