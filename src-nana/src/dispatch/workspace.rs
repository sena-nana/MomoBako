//! 工作台归约留下的副作用：资源库列表、同步、摘要、首屏目录、重定向和删除，以及后台静默重读。

use super::task_guard::{TaskHost, spawn_service};
use crate::MomoBakoApplication;
use crate::backend::services::mutsuki_runner::{RepositoryRelocate, RepositorySync};
use crate::backend::services::repository::{
    FileBrowserRequest, RepositoryDeleteMode, RepositoryDeleteRequest, RepositoryRelocateRequest,
    SyncRequest,
};
use crate::shell::player::PlayerMessage;
use crate::shell::workspace_refresh::SilentMessage;
use crate::shell::{
    DeleteMode, ShellMessage, SyncCounts, WorkspaceEffect, last_repository_path, sidebar_prefs_path,
};

/// 读资源库列表（首屏启动第 1 步和刷新）。服务没起来、任务排不进去或 panic 时按失败交回，启动停在第 1 步给「重试」。
pub(crate) fn dispatch_list_repositories(
    app: &MomoBakoApplication,
    context: &impl TaskHost,
    generation: u64,
) {
    let failed = move |error| ShellMessage::WorkspaceListLoaded {
        generation,
        result: Err(error),
    };
    spawn_service(
        app.services.as_ref(),
        context,
        "资源库列表",
        failed,
        |services| {
            let query = services.repository_query.clone();
            move || ShellMessage::WorkspaceListLoaded {
                generation,
                result: query.list_repositories(),
            }
        },
    );
}

/// 执行工作台归约留下的副作用。服务都经 `task_guard` 派发：服务没起来、任务排不进去或 panic 时把错误写回状态机，
/// 启动和换仓库的步骤不会停在进行中。
pub(crate) fn effects(app: &mut MomoBakoApplication, context: &impl TaskHost) {
    for effect in app.shell.workspace.take_effects() {
        match effect {
            WorkspaceEffect::PersistSidebar => {
                app.shell.workspace.save_prefs_file(&sidebar_prefs_path());
            }
            WorkspaceEffect::PersistLastRepository => {
                app.shell
                    .workspace
                    .save_last_repository_file(&last_repository_path());
            }
            WorkspaceEffect::StopPlayback { previous_repo_id } => {
                eprintln!("Nana 仓库切换，停止播放会话：{previous_repo_id}");
                app.shell.reduce(ShellMessage::Player(PlayerMessage::Stop {
                    repo_id: Some(previous_repo_id),
                    clear_stored: true,
                }));
            }
            WorkspaceEffect::RefreshRepositories { generation } => {
                dispatch_list_repositories(app, context, generation)
            }
            WorkspaceEffect::SyncRepository {
                repo_id,
                generation,
            } => {
                let failed = move |error| ShellMessage::RepositorySynced {
                    generation,
                    result: Err(error),
                };
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "资源库同步",
                    failed,
                    |services| {
                        let tasks = services.tasks.clone();
                        move || {
                            let result = tasks
                                .run::<RepositorySync>(SyncRequest { repo_id })
                                .map(|output| SyncCounts::from(&output.result));
                            ShellMessage::RepositorySynced { generation, result }
                        }
                    },
                );
            }
            WorkspaceEffect::SyncQuietly { repo_id, token } => {
                dispatch_quiet_sync(app, context, repo_id, token)
            }
            WorkspaceEffect::StopQuietSync { token } => {
                let services = app.services.as_ref();
                if !services.is_some_and(|services| services.tasks.cancel(&quiet_sync_id(token))) {
                    eprintln!("Nana 第 {token} 次后台同步已经结束，不用取消");
                }
            }
            WorkspaceEffect::LoadSnapshot {
                repo_id,
                generation,
            } => {
                let failed = move |error| ShellMessage::RepositorySnapshotLoaded {
                    generation,
                    result: Err(error),
                };
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "资源库摘要",
                    failed,
                    |services| {
                        let query = services.repository_query.clone();
                        move || ShellMessage::RepositorySnapshotLoaded {
                            generation,
                            result: query.get_repository_snapshot(repo_id),
                        }
                    },
                );
            }
            WorkspaceEffect::LoadFirstScreen { repo_id } => {
                dispatch_first_screen(app, context, repo_id)
            }
            WorkspaceEffect::RelocateRepository { repo_id, path } => {
                let failed = |error| ShellMessage::MissingRelocateFinished(Err(error));
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "资源库重定向",
                    failed,
                    |services| {
                        let tasks = services.tasks.clone();
                        move || {
                            let result = tasks
                                .run::<RepositoryRelocate>(RepositoryRelocateRequest {
                                    repo_id,
                                    path,
                                })
                                .map(|output| output.result.repository);
                            ShellMessage::MissingRelocateFinished(result)
                        }
                    },
                );
            }
            WorkspaceEffect::DeleteRepository {
                repo_id,
                library,
                mode,
            } => {
                let mode = match mode {
                    DeleteMode::RecordOnly => RepositoryDeleteMode::RecordOnly,
                    DeleteMode::DeleteMetadata => RepositoryDeleteMode::DeleteMetadata,
                    DeleteMode::DeleteFolder => RepositoryDeleteMode::DeleteFolder,
                };
                let failed = |error| ShellMessage::MissingDeleteFinished(Err(error));
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "资源库删除",
                    failed,
                    |services| {
                        let management = services.repository_management.clone();
                        move || {
                            let request = RepositoryDeleteRequest {
                                repo_id,
                                mode,
                                library,
                            };
                            ShellMessage::MissingDeleteFinished(
                                management.delete_repository(request),
                            )
                        }
                    },
                );
            }
            WorkspaceEffect::RefreshRepositoriesSilent => {
                dispatch_silent_list(app, context);
            }
            WorkspaceEffect::LoadSnapshotSilent { repo_id } => {
                dispatch_silent_snapshot(app, context, repo_id);
            }
        }
    }
}

/// 后台同步任务编号的开头，退出时照它找出来停下（`services.rs`）。
pub(crate) const QUIET_SYNC_PREFIX: &str = "quiet-sync-";

fn quiet_sync_id(token: u64) -> String {
    format!("{QUIET_SYNC_PREFIX}{token}")
}

/// 首屏出来以后在后台同步。当场占好编号，还在排队时换走也取消得掉。
fn dispatch_quiet_sync(
    app: &MomoBakoApplication,
    context: &impl TaskHost,
    repo_id: String,
    token: u64,
) {
    let synced = move |result| ShellMessage::QuietSynced { token, result };
    spawn_service(
        app.services.as_ref(),
        context,
        "后台同步",
        move |error| synced(Err(error)),
        |services| {
            let reserved = services.tasks.reserve(quiet_sync_id(token));
            move || {
                let run =
                    reserved.and_then(|task| task.run::<RepositorySync>(SyncRequest { repo_id }));
                synced(run.map(|output| output.result.changed))
            }
        },
    );
}

/// 启动和换仓库的第 4 步：读根目录首屏。服务没起来、任务排不进去或 panic 时按失败写回，启动不会停在第 4 步。
fn dispatch_first_screen(app: &MomoBakoApplication, context: &impl TaskHost, repo_id: String) {
    let request = FileBrowserRequest {
        repo_id,
        directory_path: None,
        include_tree: Some(false),
        special_location: None,
        offset: Some(0),
        limit: Some(200),
        sort: app.shell.browse_sort("", false),
    };
    let failed = |error| ShellMessage::FileBrowserLoaded(Err(error));
    spawn_service(
        app.services.as_ref(),
        context,
        "首屏目录",
        failed,
        |services| {
            let browser = services.file_browser.clone();
            move || ShellMessage::FileBrowserLoaded(browser.get_file_browser(request))
        },
    );
}

/// 后台读取仓库列表。失败（含服务没起来、任务排不进去和 panic，`dispatch/task_guard.rs`）交回静默归约，不增加列表代次。
fn dispatch_silent_list(app: &MomoBakoApplication, context: &impl TaskHost) {
    let failed = |error| ShellMessage::SilentWorkspace(SilentMessage::Repositories(Err(error)));
    spawn_service(
        app.services.as_ref(),
        context,
        "静默资源库列表",
        failed,
        |services| {
            let query = services.repository_query.clone();
            move || {
                ShellMessage::SilentWorkspace(SilentMessage::Repositories(
                    query.list_repositories(),
                ))
            }
        },
    );
}

/// 后台读取仓库摘要。失败走静默消息，不把页面改成错误。
fn dispatch_silent_snapshot(app: &MomoBakoApplication, context: &impl TaskHost, repo_id: String) {
    let failed = |error| ShellMessage::SilentWorkspace(SilentMessage::Snapshot(Err(error)));
    spawn_service(
        app.services.as_ref(),
        context,
        "静默资源库摘要",
        failed,
        |services| {
            let query = services.repository_query.clone();
            move || {
                ShellMessage::SilentWorkspace(SilentMessage::Snapshot(
                    query.get_repository_snapshot(repo_id),
                ))
            }
        },
    );
}
