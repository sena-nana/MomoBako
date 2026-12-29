//! MomoBako 内建长任务的稳定协议标识，以及宿主侧的类型化协议。

use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;

use crate::services::repository::{
    DownloaderPlaylistRequest, DuplicateMergeRequest, DuplicateMergeResponse,
    EagleLibraryImportRequest, EagleLibraryImportResponse, EntryDeleteRequest, EntryDeleteResponse,
    EntryPlaybackRequest, EntryPlaybackSourceResponse, FileBrowserSnapshot, FileCopyRequest,
    FileMoveRequest, GatherRequest, GatherResponse, MetadataLookupRequest, MetadataLookupResponse,
    OperationOutcome, OperationRequest, OrderChange, OrganizePlanRequest, OrganizeResult,
    OrganizeRunRequest, RepositoryActionRunRequest, RepositoryActionRunResponse,
    RepositoryFolderRequest, RepositoryMutationRequest, RepositoryMutationResponse,
    RepositoryRelocateRequest, SyncRequest, SyncResult, TagChangeRequest, TagChangeResponse,
    TakeRequest, TakeResponse, ThumbnailRequest, ThumbnailResponse,
};

pub const PROTOCOL_REPOSITORY_CREATE: &str = "momobako.repository.create";
pub const PROTOCOL_REPOSITORY_IMPORT: &str = "momobako.repository.import";
pub const PROTOCOL_REPOSITORY_ATTACH: &str = "momobako.repository.attach";
pub const PROTOCOL_REPOSITORY_RELOCATE: &str = "momobako.repository.relocate";
pub const PROTOCOL_REPOSITORY_SYNC: &str = "momobako.repository.sync";
pub const PROTOCOL_GATHER: &str = "momobako.entry.gather";
pub const PROTOCOL_EAGLE_IMPORT: &str = "momobako.eagle.import";
pub const PROTOCOL_ENTRY_COPY: &str = "momobako.entry.copy";
pub const PROTOCOL_ENTRY_MOVE: &str = "momobako.entry.move";
pub const PROTOCOL_ENTRY_DELETE: &str = "momobako.entry.delete";
pub const PROTOCOL_ENTRY_TAKE: &str = "momobako.entry.take";
pub const PROTOCOL_OPERATION_APPLY: &str = "momobako.operation.apply";
pub const PROTOCOL_ORGANIZE_RUN: &str = "momobako.organize.run";
pub const PROTOCOL_ORGANIZE_PLAN: &str = "momobako.organize.plan";
pub const PROTOCOL_DUPLICATES_MERGE: &str = "momobako.duplicates.merge";
pub const PROTOCOL_REPOSITORY_ACTION_RUN: &str = "momobako.repository.action.run";
pub const PROTOCOL_THUMBNAIL_REQUEST: &str = "momobako.thumbnail.request";
pub const PROTOCOL_PLAYBACK_PREPARE: &str = "momobako.playback.prepare";
pub const PROTOCOL_PLAYLIST_DOWNLOAD: &str = "momobako.playlist.download";
pub const PROTOCOL_METADATA_LOOKUP: &str = "momobako.metadata.lookup";
pub const PROTOCOL_TAG_CHANGE: &str = "momobako.tag.change";
pub const PROTOCOL_ORDER_CHANGE: &str = "momobako.order.change";

/// 宿主提交的内建长任务：协议标识、请求类型和结果类型绑在一起，宿主拿到的是带类型的结果
/// （见 `MomoTaskRuntime::run`）。任务在 runner 里照旧按 JSON 收发，这里只是两头的类型。
pub trait TaskProtocol {
    const ID: &'static str;
    type Request: Serialize + Send + 'static;
    type Response: DeserializeOwned;
}

/// 任务的结果和它报过的进度事件。
#[derive(Debug, Clone)]
pub struct TaskOutput<T> {
    pub result: T,
    pub events: Vec<Value>,
}

macro_rules! task_protocol {
    ($(#[$doc:meta])* $name:ident, $id:ident, $request:ty => $response:ty) => {
        $(#[$doc])*
        pub struct $name;

        impl TaskProtocol for $name {
            const ID: &'static str = $id;
            type Request = $request;
            type Response = $response;
        }
    };
}

task_protocol!(/// 新建资源库。
    RepositoryCreate, PROTOCOL_REPOSITORY_CREATE, RepositoryMutationRequest => RepositoryMutationResponse);
task_protocol!(/// 导入已有的资源库目录。
    RepositoryImport, PROTOCOL_REPOSITORY_IMPORT, RepositoryMutationRequest => RepositoryMutationResponse);
task_protocol!(/// 把本地文件夹附加成资源库。
    RepositoryAttach, PROTOCOL_REPOSITORY_ATTACH, RepositoryFolderRequest => RepositoryMutationResponse);
task_protocol!(/// 资源库换位置。
    RepositoryRelocate, PROTOCOL_REPOSITORY_RELOCATE, RepositoryRelocateRequest => RepositoryMutationResponse);
task_protocol!(/// 全量同步资源库。
    RepositorySync, PROTOCOL_REPOSITORY_SYNC, SyncRequest => SyncResult);
task_protocol!(/// 收东西进资源库：文件、网址、剪贴板图片、截屏、压缩包里的文件。
    EntryGather, PROTOCOL_GATHER, GatherRequest => GatherResponse);
task_protocol!(/// 导入 Eagle 资源库。
    EagleImport, PROTOCOL_EAGLE_IMPORT, EagleLibraryImportRequest => EagleLibraryImportResponse);
task_protocol!(/// 复制条目。
    EntryCopy, PROTOCOL_ENTRY_COPY, FileCopyRequest => FileBrowserSnapshot);
task_protocol!(/// 移动条目。
    EntryMove, PROTOCOL_ENTRY_MOVE, FileMoveRequest => FileBrowserSnapshot);
task_protocol!(/// 删除一个或一批条目。
    EntryDelete, PROTOCOL_ENTRY_DELETE, EntryDeleteRequest => EntryDeleteResponse);
task_protocol!(/// 把素材交到资源库外面：备给剪贴板、拖放和别的软件，或者导出。
    EntryTake, PROTOCOL_ENTRY_TAKE, TakeRequest => TakeResponse);
task_protocol!(/// 撤销或重做一件事。
    OperationApply, PROTOCOL_OPERATION_APPLY, OperationRequest => OperationOutcome);
task_protocol!(/// 按模板整理：移动用户确认的文件。
    OrganizeRun, PROTOCOL_ORGANIZE_RUN, OrganizeRunRequest => OrganizeResult);
task_protocol!(/// 继续或退回一份整理计划。
    OrganizePlanRun, PROTOCOL_ORGANIZE_PLAN, OrganizePlanRequest => OrganizeResult);
task_protocol!(/// 重复的并成一份。
    DuplicatesMerge, PROTOCOL_DUPLICATES_MERGE, DuplicateMergeRequest => DuplicateMergeResponse);
task_protocol!(/// 运行资源库动作。
    RepositoryActionRun, PROTOCOL_REPOSITORY_ACTION_RUN, RepositoryActionRunRequest => RepositoryActionRunResponse);
task_protocol!(/// 生成或保存缩略图。
    ThumbnailRequestTask, PROTOCOL_THUMBNAIL_REQUEST, ThumbnailRequest => ThumbnailResponse);
task_protocol!(/// 准备条目的播放源。
    PlaybackPrepare, PROTOCOL_PLAYBACK_PREPARE, EntryPlaybackRequest => EntryPlaybackSourceResponse);
task_protocol!(/// 下载播放列表；结果是来源插件给的载荷。
    PlaylistDownload, PROTOCOL_PLAYLIST_DOWNLOAD, DownloaderPlaylistRequest => Value);
task_protocol!(/// 联网查一批素材的信息，结果存成候选。
    MetadataLookup, PROTOCOL_METADATA_LOOKUP, MetadataLookupRequest => MetadataLookupResponse);
task_protocol!(/// 改名、合并或删除标签。
    TagRename, PROTOCOL_TAG_CHANGE, TagChangeRequest => TagChangeResponse);
task_protocol!(/// 手动排一个地方的次序。
    OrderChanged, PROTOCOL_ORDER_CHANGE, OrderChange => ());

/// 返回宿主内建 runner 接受的全部协议。
#[cfg(test)]
const fn all() -> [&'static str; 22] {
    [
        PROTOCOL_REPOSITORY_CREATE,
        PROTOCOL_REPOSITORY_IMPORT,
        PROTOCOL_REPOSITORY_ATTACH,
        PROTOCOL_REPOSITORY_RELOCATE,
        PROTOCOL_REPOSITORY_SYNC,
        PROTOCOL_GATHER,
        PROTOCOL_EAGLE_IMPORT,
        PROTOCOL_ENTRY_COPY,
        PROTOCOL_ENTRY_MOVE,
        PROTOCOL_ENTRY_DELETE,
        PROTOCOL_ENTRY_TAKE,
        PROTOCOL_OPERATION_APPLY,
        PROTOCOL_ORGANIZE_RUN,
        PROTOCOL_ORGANIZE_PLAN,
        PROTOCOL_DUPLICATES_MERGE,
        PROTOCOL_REPOSITORY_ACTION_RUN,
        PROTOCOL_THUMBNAIL_REQUEST,
        PROTOCOL_PLAYBACK_PREPARE,
        PROTOCOL_PLAYLIST_DOWNLOAD,
        PROTOCOL_METADATA_LOOKUP,
        PROTOCOL_TAG_CHANGE,
        PROTOCOL_ORDER_CHANGE,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn protocol_ids_are_unique_and_namespaced() {
        let protocols = all();
        assert_eq!(
            protocols.iter().copied().collect::<BTreeSet<_>>().len(),
            protocols.len()
        );
        assert!(protocols
            .iter()
            .all(|protocol| protocol.starts_with("momobako.")));
    }
}
