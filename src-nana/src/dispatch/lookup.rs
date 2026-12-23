//! 联网查信息的服务调用：查询是后台长任务，取消走任务服务。

use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::backend::services::mutsuki_runner::{MetadataLookup, PROTOCOL_METADATA_LOOKUP};
use crate::backend::services::repository::MetadataLookupRequest;
use crate::dispatch::task_guard::spawn_service;
use crate::shell::ShellMessage;
use crate::shell::lookup::{LookupEffect, LookupMessage};

/// 执行联网查信息归约留下的请求。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for effect in app.shell.lookup.take_effects() {
        match effect {
            LookupEffect::Run(request) => dispatch_run(app, context, request),
            LookupEffect::Cancel => cancel(app),
        }
    }
}

fn dispatch_run(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    request: MetadataLookupRequest,
) {
    let repo_id = request.repo_id.clone();
    let finished = move |result| {
        ShellMessage::Lookup(LookupMessage::Finished {
            repo_id: repo_id.clone(),
            result,
        })
    };
    let failed = {
        let finished = finished.clone();
        move |error| finished(Err(error))
    };
    spawn_service(
        app.services.as_ref(),
        context,
        "联网查信息",
        failed,
        |services| {
            let tasks = services.tasks.clone();
            move || {
                finished(
                    tasks
                        .run::<MetadataLookup>(request)
                        .map(|output| output.result),
                )
            }
        },
    );
}

/// 取消正在查的任务。同时只有一次查询，按协议认；取消只是打个标记，不用排后台任务。
fn cancel(app: &MomoBakoApplication) {
    let Some(services) = app.services.as_ref() else {
        eprintln!("Nana 服务没有启动，不能取消联网查询");
        return;
    };
    let active = services.tasks.active_task_ids();
    let mut cancelled = false;
    for task in services.tasks.progress_snapshots() {
        if task.protocol_id == PROTOCOL_METADATA_LOOKUP && active.contains(&task.task_id) {
            cancelled |= services.tasks.cancel(&task.task_id);
        }
    }
    if !cancelled {
        eprintln!("Nana 联网查询已经结束，没有可以取消的任务");
    }
}
