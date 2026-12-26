//! 撤销和重做、「最近做过的事」的服务调用：读取走文件浏览服务，撤销和重做走后台任务协议，任务弹层里能看进度、能取消。

use nana_ui::RuntimeProgramContext;
use serde_json::json;

use super::task_guard::spawn_service;
use crate::MomoBakoApplication;
use crate::backend::services::mutsuki_runner::OperationApply;
use crate::backend::services::repository::OperationRequest;
use crate::shell::ShellMessage;
use crate::shell::operations::{OperationEffect, OperationMessage, operation_message};

/// 取走排下的读取，逐个派发。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for effect in app.shell.operations.take_effects() {
        dispatch(app, context, effect);
    }
}

fn dispatch(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    effect: OperationEffect,
) {
    let services = app.services.as_ref();
    match effect {
        OperationEffect::Find { repo_id, action } => {
            let lost = repo_id.clone();
            let found = move |repo_id, result| {
                operation_message(OperationMessage::Found {
                    repo_id,
                    action,
                    result,
                })
            };
            spawn_service(
                services,
                context,
                "查找上一件事",
                move |error| found(lost.clone(), Err(error)),
                |services| {
                    let browser = services.file_browser.clone();
                    move || {
                        let result = browser.peek_operation(repo_id.clone(), action);
                        found(repo_id, result)
                    }
                },
            );
        }
        OperationEffect::List {
            repo_id,
            generation,
        } => {
            let loaded =
                move |result| operation_message(OperationMessage::Loaded { generation, result });
            spawn_service(
                services,
                context,
                "读取「最近做过的事」",
                move |error| loaded(Err(error)),
                |services| {
                    let browser = services.file_browser.clone();
                    move || {
                        let result = browser.list_operations(repo_id.clone());
                        if let Err(error) = &result {
                            momobako_backend::app_log!(
                                "warn",
                                "operation",
                                "listFailed",
                                "读取「最近做过的事」失败。",
                                json!({ "repoId": repo_id, "error": error })
                            );
                        }
                        loaded(result)
                    }
                },
            );
        }
    }
}

/// 撤销或重做一件事。
pub(super) fn apply(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    request: OperationRequest,
) {
    let lost = request.clone();
    let applied =
        |request, result| operation_message(OperationMessage::Applied { request, result });
    spawn_service(
        app.services.as_ref(),
        context,
        "撤销或重做",
        move |error| applied(lost.clone(), Err(error)),
        |services| {
            let tasks = services.tasks.clone();
            move || {
                let result = tasks
                    .run::<OperationApply>(request.clone())
                    .map(|output| output.result);
                applied(request, result)
            }
        },
    );
}
