//! MomoBako 内建 Mutsuki 长任务 runner 组合入口。

#[cfg(test)]
mod cancellation_tests;
mod lanes;
mod operations;
mod protocols;
mod task_runtime;

pub(crate) use operations::WriteTurn;
pub use protocols::{
    DuplicatesMerge, EagleImport, EntryCopy, EntryDelete, EntryGather, EntryMove, EntryTake,
    MetadataLookup, OperationApply, OrderChanged, OrganizePlanRun, OrganizeRun, PlaybackPrepare,
    PlaylistDownload, RepositoryActionRun, RepositoryAttach, RepositoryCreate, RepositoryImport,
    RepositoryRelocate, RepositorySync, TagRename, TaskOutput, TaskProtocol, ThumbnailRequestTask,
};
pub use protocols::{
    PROTOCOL_DUPLICATES_MERGE, PROTOCOL_EAGLE_IMPORT, PROTOCOL_ENTRY_COPY, PROTOCOL_ENTRY_DELETE,
    PROTOCOL_ENTRY_MOVE, PROTOCOL_ENTRY_TAKE, PROTOCOL_GATHER, PROTOCOL_METADATA_LOOKUP,
    PROTOCOL_OPERATION_APPLY, PROTOCOL_ORDER_CHANGE, PROTOCOL_ORGANIZE_PLAN, PROTOCOL_ORGANIZE_RUN,
    PROTOCOL_PLAYBACK_PREPARE, PROTOCOL_PLAYLIST_DOWNLOAD, PROTOCOL_REPOSITORY_ACTION_RUN,
    PROTOCOL_REPOSITORY_ATTACH, PROTOCOL_REPOSITORY_CREATE, PROTOCOL_REPOSITORY_IMPORT,
    PROTOCOL_REPOSITORY_RELOCATE, PROTOCOL_REPOSITORY_SYNC, PROTOCOL_TAG_CHANGE,
    PROTOCOL_THUMBNAIL_REQUEST,
};
pub(crate) use task_runtime::{GuardedTasks, TaskGuard};
pub use task_runtime::{MomoTaskRuntime, ReservedTask};
