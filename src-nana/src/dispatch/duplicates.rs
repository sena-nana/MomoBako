//! 「重复的」的服务调用。
//!
//! 两份列表走 [`RepositoryDuplicates`](crate::backend::app::repository::RepositoryDuplicates)，读了多久一起交回，
//! 界面照它决定多久以后再问；合并走后台任务，任务弹层里能看进度、能取消。

use std::time::Instant;

use super::launch_page::shrunk;
use super::task_guard::{TaskHost, spawn_service};
use crate::MomoBakoApplication;
use crate::backend::services::mutsuki_runner::DuplicatesMerge;
use crate::backend::services::repository::{
    CombineRequest, DuplicateMergeRequest, FileReadRequest, KeepAllRequest,
};
use crate::dispatch::inspect::load_preview_pixels;
use crate::shell::duplicates::{DuplicateEffect, DuplicateMessage, LARGE_EDGE, duplicate_message};

/// 取走排下的，逐个派发。
pub(crate) fn effects(app: &mut MomoBakoApplication, context: &impl TaskHost) {
    for effect in app.shell.duplicates.take_effects() {
        dispatch(app, context, effect);
    }
}

fn dispatch(app: &MomoBakoApplication, context: &impl TaskHost, effect: DuplicateEffect) {
    let services = app.services.as_ref();
    match effect {
        DuplicateEffect::ListSame {
            repo_id,
            generation,
        } => {
            let loaded = move |took_ms, result| {
                duplicate_message(DuplicateMessage::SameLoaded {
                    generation,
                    took_ms,
                    result,
                })
            };
            spawn_service(
                services,
                context,
                "找一样的文件",
                move |error| loaded(0, Err(error)),
                |services| {
                    let duplicates = services.duplicates.clone();
                    move || {
                        let started = Instant::now();
                        let result = duplicates.list_same(repo_id);
                        loaded(elapsed(started), result)
                    }
                },
            );
        }
        DuplicateEffect::ListNear {
            request,
            generation,
        } => {
            let loaded = move |took_ms, result| {
                duplicate_message(DuplicateMessage::NearLoaded {
                    generation,
                    took_ms,
                    result,
                })
            };
            spawn_service(
                services,
                context,
                "找看着像的图",
                move |error| loaded(0, Err(error)),
                |services| {
                    let duplicates = services.duplicates.clone();
                    move || {
                        let started = Instant::now();
                        let result = duplicates.list_similar(request);
                        loaded(elapsed(started), result)
                    }
                },
            );
        }
        DuplicateEffect::Forget { repo_id } => {
            let forgotten = services.map(|services| services.duplicates.forget_reading(&repo_id));
            if let Some(Err(error)) = forgotten {
                eprintln!("Nana 没能停掉上一个资源库的读引用：{error}");
            }
        }
        DuplicateEffect::Keep(request) => keep(app, context, request),
        DuplicateEffect::Combine(request) => combine(app, context, request),
        DuplicateEffect::Large {
            repo_id,
            path,
            content_key,
        } => {
            let done = move |result| {
                duplicate_message(DuplicateMessage::LargeRead {
                    content_key: content_key.clone(),
                    result,
                })
            };
            let failed = done.clone();
            spawn_service(
                services,
                context,
                "解并排比的大图",
                move |error| failed(Err(error)),
                |services| {
                    let query = services.repository_query.clone();
                    move || {
                        let pixels = load_preview_pixels(query, FileReadRequest { repo_id, path });
                        let picture = pixels.and_then(|pixels| shrunk(pixels, LARGE_EDGE));
                        done(picture.map(|(url, _)| url))
                    }
                },
            );
        }
    }
}

fn elapsed(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// 都留着，或者不是一回事。
fn keep(app: &MomoBakoApplication, context: &impl TaskHost, request: KeepAllRequest) {
    let lost = request.clone();
    let done = |request, result| duplicate_message(DuplicateMessage::Kept { request, result });
    spawn_service(
        app.services.as_ref(),
        context,
        "记下都留着",
        move |error| done(lost.clone(), Err(error)),
        |services| {
            let duplicates = services.duplicates.clone();
            move || {
                let result = duplicates.keep_all(request.clone());
                done(request, result)
            }
        },
    );
}

/// 合成一组。有几件没写成时交回各自的原因。
fn combine(app: &MomoBakoApplication, context: &impl TaskHost, request: CombineRequest) {
    let lost = request.clone();
    let done = |request, result| duplicate_message(DuplicateMessage::Combined { request, result });
    spawn_service(
        app.services.as_ref(),
        context,
        "合成一组",
        move |error| done(lost.clone(), Err(error)),
        |services| {
            let duplicates = services.duplicates.clone();
            move || {
                let result = duplicates.combine_similar(request.clone());
                let failures = result.map(|response| {
                    let failures = response.failures.into_iter();
                    failures.map(|failure| failure.error).collect()
                });
                done(request, failures)
            }
        },
    );
}

/// 合并，走后台任务。
pub(super) fn merge(
    app: &MomoBakoApplication,
    context: &impl TaskHost,
    request: DuplicateMergeRequest,
) {
    let lost = request.clone();
    let done = |request, result| duplicate_message(DuplicateMessage::Merged { request, result });
    spawn_service(
        app.services.as_ref(),
        context,
        "合并重复的",
        move |error| done(lost.clone(), Err(error)),
        |services| {
            let tasks = services.tasks.clone();
            move || {
                let result = tasks
                    .run::<DuplicatesMerge>(request.clone())
                    .map(|output| output.result);
                done(request, result)
            }
        },
    );
}
