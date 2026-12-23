//! 把播放进度和「继续」列表的请求交给仓库查询服务。
//!
//! 读列表、写进度、标记已完成或从头开始各是一个任务，结果都回到 `continue_list.rs`。失败写进系统日志；
//! 写进度失败不打断播放。任务都经 `task_guard` 派发。

use nana_ui::RuntimeProgramContext;
use serde_json::json;

use crate::MomoBakoApplication;
use crate::backend::services::repository::{ProgressMarkRequest, ProgressRecordRequest};
use crate::dispatch::task_guard::spawn_service;
use crate::shell::ShellMessage;
use crate::shell::continue_list::{ContinueMark, ContinueMessage, ProgressEffect};

/// 执行归约留下的请求。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for effect in app.shell.continues.take_effects() {
        match effect {
            ProgressEffect::List {
                repo_id,
                generation,
            } => dispatch_list(app, context, repo_id, generation),
            ProgressEffect::Record(request) => dispatch_record(app, context, request),
            ProgressEffect::Mark {
                request,
                asset_id,
                mark,
            } => dispatch_mark(app, context, request, asset_id, mark),
        }
    }
}

fn dispatch_list(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    repo_id: String,
    generation: u64,
) {
    let loaded =
        move |result| ShellMessage::Continue(ContinueMessage::Loaded { generation, result });
    spawn_service(
        app.services.as_ref(),
        context,
        "读取「继续」列表",
        move |error| loaded(Err(error)),
        |services| {
            let query = services.repository_query.clone();
            move || {
                let result = query.list_continue_entries(repo_id.clone());
                if let Err(error) = &result {
                    momobako_backend::app_log!(
                        "warn",
                        "file",
                        "listContinueFailed",
                        "读取「继续」列表失败。",
                        json!({ "repoId": repo_id, "error": error })
                    );
                }
                loaded(result)
            }
        },
    );
}

fn dispatch_record(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    request: ProgressRecordRequest,
) {
    let (repo_id, asset_id) = (request.repo_id.clone(), request.asset_id.clone());
    let recorded = move |result| {
        ShellMessage::Continue(ContinueMessage::Recorded {
            repo_id: repo_id.clone(),
            asset_id: asset_id.clone(),
            result,
        })
    };
    let failed = recorded.clone();
    spawn_service(
        app.services.as_ref(),
        context,
        "记录播放进度",
        move |error| failed(Err(error)),
        |services| {
            let query = services.repository_query.clone();
            move || {
                let logged = json!({ "repoId": request.repo_id, "assetId": request.asset_id });
                let result = query.record_progress(request);
                if let Err(error) = &result {
                    momobako_backend::app_log!(
                        "warn",
                        "file",
                        "recordProgressFailed",
                        "记录播放进度失败。",
                        json!({ "target": logged, "error": error })
                    );
                }
                recorded(result)
            }
        },
    );
}

fn dispatch_mark(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    request: ProgressMarkRequest,
    asset_id: String,
    mark: ContinueMark,
) {
    let repo_id = request.repo_id.clone();
    let marked = move |result| {
        ShellMessage::Continue(ContinueMessage::Marked {
            repo_id: repo_id.clone(),
            asset_id: asset_id.clone(),
            mark,
            result,
        })
    };
    let failed = marked.clone();
    spawn_service(
        app.services.as_ref(),
        context,
        "标记播放进度",
        move |error| failed(Err(error)),
        |services| {
            let query = services.repository_query.clone();
            move || {
                let logged = json!({
                    "repoId": request.repo_id,
                    "assetIds": request.asset_ids,
                    "action": request.action,
                });
                let result = query.mark_progress(request);
                if let Err(error) = &result {
                    momobako_backend::app_log!(
                        "warn",
                        "file",
                        "markProgressFailed",
                        "标记播放进度失败。",
                        json!({ "target": logged, "error": error })
                    );
                }
                marked(result)
            }
        },
    );
}
