//! Mutsuki 协议、硬链接和资源库导出副作用。

use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::backend::services::mutsuki_runner::RepositoryExport;
use crate::backend::services::repository::{
    FileBrowserSnapshot, HardlinkConfirmRequest, RepositoryArchiveExportOptions,
    RepositoryExportRequest, RepositoryExportResponse, RepositoryGitExportOptions,
    TrashMutationRequest,
};
use crate::dispatch::task_guard::spawn_service;
use crate::shell::{FilesMessage, HardlinkPrompt, ProtocolFolderTree, ShellMessage};

use super::{files_message, snapshot_message};

/// 复制、移动、导入、压缩包和 Eagle 导入、删除：在任务里跑 Mutsuki 协议，结果回 `ProtocolFinished`（`hardlinks` 为真时
/// 成功后再读硬链接候选）。`sidebar_tree` 为真时从结果的目录快照取出文件夹树，没有树就不编。
pub(super) fn dispatch_protocol(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    repo_id: String,
    what: &str,
    hardlinks: bool,
    sidebar_tree: bool,
    run: impl FnOnce(crate::backend::app::TaskService) -> Result<Option<FileBrowserSnapshot>, String>
    + Send
    + 'static,
) {
    let failed_repo = repo_id.clone();
    let failed = move |error| protocol_message(failed_repo.clone(), Err(error), false, false);
    spawn_service(app.services.as_ref(), context, what, failed, |services| {
        let tasks = services.tasks.clone();
        move || protocol_message(repo_id, run(tasks), hardlinks, sidebar_tree)
    });
}

pub(super) fn dispatch_trash(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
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

/// 硬链接候选是为什么读的，结果按它交回不同的消息。
#[derive(Clone, Copy)]
pub(super) enum HardlinkRead {
    /// 复制以后：弹出确认，失败写进文件列表。
    Load,
    /// 结构更新的静默重读：只换列表。
    Refresh,
    /// 启动和换仓库后的后台读取：没有别的对话框时弹出确认，失败只记日志。
    Check,
}

/// 拉取硬链接候选，结果按 `read` 交回，带着请求时候选列表的版本 `epoch`。
pub(super) fn dispatch_hardlinks(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    repo_id: String,
    read: HardlinkRead,
    epoch: u64,
) {
    let failed = move |error| hardlinks_message(read, epoch, Err(error));
    spawn_service(
        app.services.as_ref(),
        context,
        "硬链接候选",
        failed,
        |services| {
            let interaction = services.repository_interaction.clone();
            move || {
                let result = interaction
                    .list_hardlink_candidates(repo_id)
                    .map(|response| {
                        response
                            .candidates
                            .into_iter()
                            .map(|candidate| HardlinkPrompt {
                                id: candidate.candidate_id,
                                new_path: candidate.new_path,
                                existing_path: candidate.existing_path,
                                size_label: candidate.size_label,
                            })
                            .collect()
                    });
                hardlinks_message(read, epoch, result)
            }
        },
    );
}

fn hardlinks_message(
    read: HardlinkRead,
    epoch: u64,
    result: Result<Vec<HardlinkPrompt>, String>,
) -> ShellMessage {
    files_message(match read {
        HardlinkRead::Load => FilesMessage::HardlinksLoaded { epoch, result },
        HardlinkRead::Refresh => FilesMessage::HardlinksRefreshed { epoch, result },
        HardlinkRead::Check => FilesMessage::HardlinksChecked { epoch, result },
    })
}

pub(super) fn dispatch_confirm_hardlink(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    repo_id: String,
    candidate_id: String,
) {
    let failed_repo = repo_id.clone();
    let failed = move |error| {
        files_message(FilesMessage::HardlinkConfirmed {
            repo_id: failed_repo.clone(),
            result: Err(error),
        })
    };
    spawn_service(
        app.services.as_ref(),
        context,
        "确认硬链接",
        failed,
        |services| {
            let interaction = services.repository_interaction.clone();
            move || {
                let request = HardlinkConfirmRequest {
                    repo_id: repo_id.clone(),
                    candidate_id: candidate_id.clone(),
                };
                let result = interaction
                    .confirm_hardlink_candidate(request)
                    .map(|_| candidate_id);
                files_message(FilesMessage::HardlinkConfirmed { repo_id, result })
            }
        },
    );
}

/// 选中文件后读素材详情。派发层自己的失败（服务没起来、任务排不进去、panic）写进文件列，不像服务交回的失败那样
/// 把整页换成错误页。
pub(super) fn dispatch_asset(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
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
    hardlinks: bool,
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
        hardlinks: hardlinks && reload,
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

/// 用对话框里的格式、路径和压缩选项组压缩包导出请求。
pub(super) fn archive_export(
    repo_id: String,
    format: String,
    output_path: String,
    compression: String,
    encrypt: bool,
    password: String,
) -> RepositoryExportRequest {
    let password = password.trim().to_string();
    RepositoryExportRequest {
        repo_id,
        target: "archive".into(),
        archive: Some(RepositoryArchiveExportOptions {
            format,
            output_path,
            compression,
            encrypt,
            password: (!password.is_empty()).then_some(password),
        }),
        git: None,
    }
}

/// 用对话框里的远端、分支和提交说明组 Git 导出请求。空白字段省略。
pub(super) fn git_export(
    repo_id: String,
    remote: String,
    branch: String,
    message: String,
) -> RepositoryExportRequest {
    RepositoryExportRequest {
        repo_id,
        target: "git".into(),
        archive: None,
        git: Some(RepositoryGitExportOptions {
            remote: filled(remote),
            branch: filled(branch),
            message: filled(message),
        }),
    }
}

fn filled(value: String) -> Option<String> {
    let value = value.trim().to_string();
    (!value.is_empty()).then_some(value)
}

/// 调用 `momobako.repository.export`。成功把宿主 message 写回对话框，失败写真实错误。
pub(super) fn dispatch_export(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    request: RepositoryExportRequest,
) {
    let failed = |error| files_message(FilesMessage::ExportFinished(Err(error)));
    spawn_service(
        app.services.as_ref(),
        context,
        "资源库导出",
        failed,
        |services| {
            let tasks = services.tasks.clone();
            move || {
                let result = tasks
                    .run::<RepositoryExport>(request)
                    .map(|output| export_notice(&output.result));
                files_message(FilesMessage::ExportFinished(result))
            }
        },
    );
}

/// 导出结果的说明。说明是空的时记日志，写「导出已返回，但没有结果说明。」，不编造成功。
fn export_notice(response: &RepositoryExportResponse) -> String {
    let message = response.message.trim();
    if message.is_empty() {
        eprintln!("Nana 导出返回没有说明：{response:?}");
        return "导出已返回，但没有结果说明。".into();
    }
    message.to_string()
}
