//! 走 Mutsuki 协议的文件变更、回收站和素材详情。

use crate::MomoBakoApplication;
use crate::backend::services::repository::{FileBrowserSnapshot, TrashMutationRequest};
use crate::dispatch::task_guard::{TaskHost, spawn_service};
use crate::shell::{FilesMessage, ProtocolFolderTree, ShellMessage};

use super::{files_message, snapshot_message};

/// 复制、移动、导入、压缩包和 Eagle 导入、删除：在任务里跑 Mutsuki 协议，结果回 `ProtocolFinished`。
/// `sidebar_tree` 为真时从结果的目录快照取出文件夹树，没有树就不编。
pub(super) fn dispatch_protocol(
    app: &MomoBakoApplication,
    context: &impl TaskHost,
    repo_id: String,
    what: &str,
    sidebar_tree: bool,
    run: impl FnOnce(crate::backend::app::TaskService) -> Result<Option<FileBrowserSnapshot>, String>
    + Send
    + 'static,
) {
    let failed_repo = repo_id.clone();
    let failed = move |error| protocol_message(failed_repo.clone(), Err(error), false);
    spawn_service(app.services.as_ref(), context, what, failed, |services| {
        let tasks = services.tasks.clone();
        move || protocol_message(repo_id, run(tasks), sidebar_tree)
    });
}

pub(super) fn dispatch_trash(
    app: &MomoBakoApplication,
    context: &impl TaskHost,
    repo_id: String,
    action: String,
    paths: Vec<String>,
) {
    let failed_repo = repo_id.clone();
    let failed = move |error| snapshot_message(failed_repo.clone(), Err(error), None);
    spawn_service(
        app.services.as_ref(),
        context,
        "回收站变更",
        failed,
        |services| {
            let browser = services.file_browser.clone();
            move || {
                let calls: Vec<Option<String>> = if paths.is_empty() {
                    vec![None]
                } else {
                    paths.into_iter().map(Some).collect()
                };
                let mut last = None;
                for path in calls {
                    let request = TrashMutationRequest {
                        repo_id: repo_id.clone(),
                        action: action.clone(),
                        path,
                    };
                    match browser.mutate_trash(request) {
                        Ok(snapshot) => last = Some(snapshot),
                        Err(error) => {
                            eprintln!("Nana 回收站变更失败：{error}");
                            return snapshot_message(repo_id, Err(error), None);
                        }
                    }
                }
                match last {
                    Some(snapshot) => snapshot_message(repo_id, Ok(snapshot), None),
                    None => snapshot_message(repo_id, Err("回收站变更没有返回快照".into()), None),
                }
            }
        },
    );
}

/// 选中文件后读素材详情。派发层自己的失败（服务没起来、任务排不进去、panic）写进文件列，不像服务交回的失败那样
/// 把整页换成错误页。
pub(super) fn dispatch_asset(
    app: &MomoBakoApplication,
    context: &impl TaskHost,
    repo_id: String,
    asset_id: String,
    ask: u64,
) {
    let failed = move |error| ShellMessage::AssetDetailUnsent { ask, error };
    spawn_service(
        app.services.as_ref(),
        context,
        "文件元数据",
        failed,
        |services| {
            let query = services.repository_query.clone();
            move || ShellMessage::AssetDetailRead {
                ask,
                result: query.get_asset_detail(repo_id, asset_id),
            }
        },
    );
}

fn protocol_message(
    repo_id: String,
    result: Result<Option<FileBrowserSnapshot>, String>,
    sidebar_tree: bool,
) -> ShellMessage {
    let folder_tree = match &result {
        Ok(Some(snapshot)) if sidebar_tree => protocol_folder_tree(snapshot),
        _ => None,
    };
    let result = result.map(|_| ());
    let reload = result.is_ok();
    files_message(FilesMessage::ProtocolFinished {
        repo_id,
        result,
        reload,
        folder_tree,
    })
}

/// 复制、移动、删除后的目录快照里带着文件夹树时，取出来交给侧栏。没有树或没有仓库时不写。
pub(crate) fn protocol_folder_tree(snapshot: &FileBrowserSnapshot) -> Option<ProtocolFolderTree> {
    let nodes = snapshot.tree.clone()?;
    if snapshot.repo_id.is_empty() {
        eprintln!("Nana 协议结果的文件夹树没有仓库，不写入侧栏");
        return None;
    }
    Some(ProtocolFolderTree {
        repo_id: snapshot.repo_id.clone(),
        current_path: snapshot.current_path.clone(),
        trash: snapshot.special_location.as_deref() == Some("trash"),
        nodes,
    })
}
