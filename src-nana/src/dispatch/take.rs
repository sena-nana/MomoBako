//! 取用的服务调用：备文件和导出是后台长任务，剪贴板、列软件和用软件打开是系统调用，也放到任务线程里。

use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::backend::services::mutsuki_runner::{EntryTake, PROTOCOL_ENTRY_TAKE};
use crate::backend::services::repository::{TakeRequest, TakeResponse};
use crate::dispatch::task_guard::{spawn, spawn_service};
use crate::shell::ShellMessage;
use crate::shell::take::{ExportMessage, OpenMessage, TakeEffect, TakeMessage};

/// 执行取用归约留下的请求。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for effect in app.shell.take.take_effects() {
        match effect {
            TakeEffect::Prepare { ticket, request } => {
                run(app, context, "备文件", request, move |result| {
                    TakeMessage::Prepared { ticket, result }
                });
            }
            TakeEffect::Export { ticket, request } => {
                run(app, context, "导出", request, move |result| {
                    TakeMessage::Export(ExportMessage::Finished { ticket, result })
                });
            }
            TakeEffect::Cancel { phase } => cancel(app, phase),
            TakeEffect::Clipboard(offer) => {
                deliver(context, "没复制成", move || {
                    crate::clipboard::write(&offer)
                });
            }
            TakeEffect::Open {
                app,
                extension,
                files,
            } => deliver(context, "没打开", move || {
                crate::open_with::open(&app, &extension, &files)
            }),
            TakeEffect::ListApps { extension } => {
                let kind = extension.clone();
                let listed = move |result| {
                    let extension = kind.clone();
                    ShellMessage::Take(TakeMessage::OpenWith(OpenMessage::Listed {
                        extension,
                        result,
                    }))
                };
                let failed = {
                    let listed = listed.clone();
                    move |error| listed(Err(error))
                };
                spawn(context, "读能打开它的软件", failed, move || {
                    listed(crate::open_with::apps_for(&extension))
                });
            }
        }
    }
}

/// 交给系统，成不成都送回归约。
fn deliver(
    context: &RuntimeProgramContext<ShellMessage>,
    what: &'static str,
    work: impl FnOnce() -> Result<(), String> + Send + 'static,
) {
    let done = move |result| ShellMessage::Take(TakeMessage::Delivered { what, result });
    spawn(
        context,
        "交给别的软件",
        move |error| done(Err(error)),
        move || done(work()),
    );
}

fn run(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    what: &str,
    request: TakeRequest,
    done: impl Fn(Result<TakeResponse, String>) -> TakeMessage + Clone + Send + 'static,
) {
    let failed = {
        let done = done.clone();
        move |error| ShellMessage::Take(done(Err(error)))
    };
    spawn_service(app.services.as_ref(), context, what, failed, |services| {
        let tasks = services.tasks.clone();
        move || {
            let result = tasks.run::<EntryTake>(request);
            ShellMessage::Take(done(result.map(|output| output.result)))
        }
    });
}

/// 取消这个阶段的任务。还没报过进度的分不清是哪个阶段，按没有取消到算：备文件的结果会按号丢掉，
/// 导出的再点一次。
fn cancel(app: &mut MomoBakoApplication, phase: &str) {
    let Some(services) = app.services.as_ref() else {
        eprintln!("Nana 服务没有启动，不能取消");
        return;
    };
    let active = services.tasks.active_task_ids();
    let mut cancelled = false;
    for task in services.tasks.progress_snapshots() {
        if task.protocol_id == PROTOCOL_ENTRY_TAKE
            && task.phase.as_deref() == Some(phase)
            && active.contains(&task.task_id)
        {
            cancelled |= services.tasks.cancel(&task.task_id);
        }
    }
    if !cancelled {
        eprintln!("Nana 这次{phase}还没登记或已经结束，没有可以取消的任务");
        app.shell.take.note_cancel_missed(phase);
    }
}
