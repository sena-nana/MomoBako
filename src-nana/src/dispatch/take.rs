//! 取用的服务调用：备文件和导出是后台长任务，剪贴板、列软件和用软件打开是系统调用，也放到任务线程里。

use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::backend::services::mutsuki_runner::EntryTake;
use crate::backend::services::repository::{TakeRequest, TakeResponse};
use crate::clipboard::{ClipboardOffer, Turn, Written};
use crate::dispatch::files::load_content;
use crate::dispatch::task_guard::{TaskHost, spawn, spawn_service};
use crate::shell::ShellMessage;
use crate::shell::take::{
    CopiedGroups, Exit, ExportMessage, OnlineLookup, OpenMessage, TakeEffect, TakeMessage, task_id,
};

/// 执行取用归约留下的请求。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for effect in app.shell.take.take_effects() {
        match effect {
            TakeEffect::Prepare {
                ticket,
                request,
                online,
            } => {
                run(
                    app,
                    context,
                    "备文件",
                    ticket,
                    request,
                    online,
                    move |result| TakeMessage::Prepared { ticket, result },
                );
            }
            TakeEffect::CopyGroups {
                ticket,
                turn,
                request,
                only_paths,
            } => {
                run(
                    app,
                    context,
                    "复制",
                    ticket,
                    request,
                    None,
                    move |result| {
                        let result = result.and_then(|response| copy(turn, response, only_paths));
                        TakeMessage::Copied { ticket, result }
                    },
                );
            }
            TakeEffect::Count {
                generation,
                request,
            } => {
                let done =
                    move |result| ShellMessage::Take(TakeMessage::Counted { generation, result });
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "数选中的文件",
                    move |error| done(Err(error)),
                    |services| {
                        let query = services.repository_query.clone();
                        move || done(query.summarize_groups(request))
                    },
                );
            }
            TakeEffect::Export {
                ticket,
                request,
                online,
            } => {
                run(
                    app,
                    context,
                    "导出",
                    ticket,
                    request,
                    online,
                    move |result| TakeMessage::Export(ExportMessage::Finished { ticket, result }),
                );
            }
            TakeEffect::Cancel { ticket } => cancel(app, ticket),
            TakeEffect::Clipboard { turn, offer } => {
                deliver(context, "没复制成", move || {
                    crate::clipboard::write(turn, &offer)
                });
            }
            TakeEffect::Open {
                app,
                extension,
                files,
            } => deliver(context, "没打开", move || {
                let lost = crate::open_with::open(&app, &extension, &files)?;
                Ok(Written {
                    lost,
                    overtaken: false,
                })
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
    work: impl FnOnce() -> Result<Written, String> + Send + 'static,
) {
    let done = move |result| ShellMessage::Take(TakeMessage::Delivered { what, result });
    spawn(
        context,
        "交给别的软件",
        move |error| done(Err(error)),
        move || done(work()),
    );
}

/// 整组的文件找到以后当场写进剪贴板，不经过界面。
fn copy(turn: Turn, response: TakeResponse, only_paths: bool) -> Result<CopiedGroups, String> {
    let files = response.files.into_iter().map(|file| file.path);
    let files = files.collect::<Vec<_>>();
    let offer = match only_paths {
        true => ClipboardOffer {
            text: files.join("\n"),
            ..ClipboardOffer::default()
        },
        false => ClipboardOffer {
            files,
            ..ClipboardOffer::default()
        },
    };
    Ok(CopiedGroups {
        written: crate::clipboard::write(turn, &offer)?,
        failed: response.failed,
    })
}

/// 复制一段文字，和复制文件排同一条队。没写成时把原因交给 `failed`，由要复制的那一处自己显示。
pub(super) fn copy_text(
    app: &mut MomoBakoApplication,
    context: &impl TaskHost,
    text: String,
    failed: impl Fn(String) -> ShellMessage + Clone + Send + 'static,
) {
    let turn = app.shell.take.begin(&Exit::Clipboard);
    let offer = ClipboardOffer {
        text,
        ..ClipboardOffer::default()
    };
    let refused = failed.clone();
    spawn(
        context,
        "复制",
        failed,
        move || match crate::clipboard::write(turn, &offer) {
            Ok(written) => ShellMessage::Take(TakeMessage::Delivered {
                what: "没复制成",
                result: Ok(written),
            }),
            Err(error) => {
                eprintln!("Nana 复制到系统剪贴板失败：{error}");
                refused(error)
            }
        },
    );
}

/// 交给后端做。任务线程只管交进去，不守着等：结果由后端做完时送回来。`online` 是还不知道怎么下载的在线条目，先补上。
#[allow(clippy::too_many_arguments)]
fn run(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    what: &str,
    ticket: u64,
    mut request: TakeRequest,
    online: Option<OnlineLookup>,
    done: impl Fn(Result<TakeResponse, String>) -> TakeMessage + Clone + Send + 'static,
) {
    let failed = {
        let done = done.clone();
        move |error| ShellMessage::Take(done(Err(error)))
    };
    spawn_service(app.services.as_ref(), context, what, failed, |services| {
        // 当场占好编号，任务线程还没轮到它时也能取消。
        let reserved = services.tasks.reserve(task_id(ticket));
        let host = context.clone();
        let interaction = services.repository_interaction.clone();
        move || {
            let task = match reserved {
                Ok(task) => task,
                Err(error) => return ShellMessage::Take(done(Err(error))),
            };
            if let Some(online) = online {
                let repo_id = request.repo_id.clone();
                online.fill(
                    &mut request,
                    || task.cancelled(),
                    |asset_ids| {
                        let (folder, collection) = (&online.folder, online.collection.as_deref());
                        let page =
                            load_content(&interaction, &repo_id, folder, collection, asset_ids);
                        page.map(|page| page.rows)
                    },
                );
            }
            task.submit::<EntryTake>(request, move |result| {
                let result = result.map(|output| output.result);
                host.dispatch(ShellMessage::Take(done(result)));
            });
            ShellMessage::Take(TakeMessage::Queued)
        }
    });
}

/// 取消这个号的任务，还在排队的也算。已经结束的结果随后就到，不用管。
fn cancel(app: &MomoBakoApplication, ticket: u64) {
    let Some(services) = app.services.as_ref() else {
        eprintln!("Nana 服务没有启动，不能取消");
        return;
    };
    if !services.tasks.cancel(&task_id(ticket)) {
        eprintln!("Nana 第 {ticket} 次取用已经结束，不用取消");
    }
}
