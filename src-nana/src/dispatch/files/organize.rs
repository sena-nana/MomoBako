//! 按模板整理的服务调用：预览和查计划走浏览服务，移动、继续和退回走后台任务协议。

use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::backend::services::mutsuki_runner::{OrganizePlanRun, OrganizeRun};
use crate::backend::services::repository::{OrganizePlanAction, OrganizeResult};
use crate::dispatch::task_guard::spawn_service;
use crate::shell::{FilesMessage, OrganizeEffect, OrganizeMessage, ShellMessage};

use super::files_message;

fn message(message: OrganizeMessage) -> ShellMessage {
    files_message(FilesMessage::Organize(message))
}

pub(super) fn dispatch(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    effect: OrganizeEffect,
) {
    let services = app.services.as_ref();
    match effect {
        OrganizeEffect::Preview { seq, request } => {
            let done = move |result| message(OrganizeMessage::Previewed { seq, result });
            spawn_service(
                services,
                context,
                "整理预览",
                move |error| done(Err(error)),
                |services| {
                    let browser = services.file_browser.clone();
                    move || {
                        done(
                            browser
                                .preview_organize(request)
                                .map(|response| response.items),
                        )
                    }
                },
            );
        }
        OrganizeEffect::LoadPlans { repo_id, epoch } => {
            let done = {
                let repo_id = repo_id.clone();
                move |result| {
                    message(OrganizeMessage::PlansLoaded {
                        repo_id: repo_id.clone(),
                        epoch,
                        result,
                    })
                }
            };
            let failed = {
                let done = done.clone();
                move |error| done(Err(error))
            };
            spawn_service(services, context, "读取整理计划", failed, |services| {
                let browser = services.file_browser.clone();
                move || done(browser.list_organize_plans(repo_id))
            });
        }
        OrganizeEffect::Run(request) => {
            let repo_id = request.repo_id.clone();
            run(app, context, "整理文件", repo_id, false, move |tasks| {
                tasks
                    .run::<OrganizeRun>(request)
                    .map(|output| output.result)
            });
        }
        OrganizeEffect::Plan(request) => {
            let repo_id = request.repo_id.clone();
            let undo = request.action == OrganizePlanAction::Undo;
            let what = if undo { "退回整理" } else { "继续整理" };
            run(app, context, what, repo_id, undo, move |tasks| {
                tasks
                    .run::<OrganizePlanRun>(request)
                    .map(|output| output.result)
            });
        }
    }
}

/// 在后台任务里移动文件，结果回 `Finished`。
fn run(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    what: &str,
    repo_id: String,
    undo: bool,
    work: impl FnOnce(crate::backend::app::TaskService) -> Result<OrganizeResult, String>
    + Send
    + 'static,
) {
    let done = move |result| {
        message(OrganizeMessage::Finished {
            repo_id: repo_id.clone(),
            undo,
            result,
        })
    };
    let failed = {
        let done = done.clone();
        move |error| done(Err(error))
    };
    spawn_service(app.services.as_ref(), context, what, failed, |services| {
        let tasks = services.tasks.clone();
        move || done(work(tasks))
    });
}
