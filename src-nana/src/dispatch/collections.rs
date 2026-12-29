//! 读写合集和文件夹的说明、图标、颜色。

use std::time::{Duration, Instant};

use nana_ui::RuntimeProgramContext;

use super::task_guard::{NO_SERVICES, spawn_service};
use crate::MomoBakoApplication;
use crate::backend::app::RepositoryCollections;
use crate::backend::services::mutsuki_runner::OrderChanged;
use crate::backend::services::repository::OrderChange;
use crate::shell::ShellMessage;
use crate::shell::collections::members::MembersMessage;
use crate::shell::collections::{
    CollectionEffect, CollectionMessage, Done, Shelf, collection_message,
};

/// 取走排下的读写，逐个派发。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for effect in app.shell.collections.take_effects() {
        match effect {
            CollectionEffect::Order { task_id, change } => order(app, context, task_id, change),
            effect => dispatch(app, context, effect),
        }
    }
}

/// 次序由后台任务记，在任务弹层里能取消；提交了就走，不占着界面线程等。
fn order(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    task_id: String,
    change: OrderChange,
) {
    let host = context.clone();
    let id = task_id.clone();
    let done = move |result| {
        let task_id = id.clone();
        host.dispatch(collection_message(CollectionMessage::Ordered {
            task_id,
            result,
        }));
    };
    let services = app.services.as_ref().ok_or_else(|| NO_SERVICES.to_string());
    match services.and_then(|services| services.tasks.reserve(task_id)) {
        Ok(task) => task.submit::<OrderChanged>(change, move |result| done(result.map(drop))),
        Err(error) => {
            eprintln!("Nana 次序交不出去：{error}");
            done(Err(error));
        }
    }
}

/// 要关窗口时最多等资源库腾出手来这么久，几处一共。
const CLOSE_WAIT: Duration = Duration::from_secs(1);

/// 要关窗口了：没存好的名字和说明当场写完，不走任务线程，关掉以后它们不一定还在。都写成了返回真。
///
/// 界面线程在这里等，别的事一直占着资源库时到点就算没存上，由调用方问用户。
pub(crate) fn save_words(app: &mut MomoBakoApplication) -> bool {
    let effects = app.shell.collections.words_to_save();
    let mut saved = true;
    let until = Instant::now() + CLOSE_WAIT;
    for effect in effects {
        let services = app.services.as_ref().ok_or_else(|| NO_SERVICES.to_string());
        let service = services.map(|services| services.collections.clone().waiting_until(until));
        let message = answer(effect, service);
        saved &= !matches!(&message, CollectionMessage::Saved { result: Err(_), .. });
        app.shell.reduce(collection_message(message));
    }
    saved
}

fn dispatch(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    effect: CollectionEffect,
) {
    let asked = effect.clone();
    let failed = move |error| collection_message(answer(asked.clone(), Err(error)));
    spawn_service(
        app.services.as_ref(),
        context,
        "合集和文件夹说明",
        failed,
        |services| {
            let collections = services.collections.clone();
            move || collection_message(answer(effect, Ok(collections)))
        },
    );
}

/// 照要求读写，结果写成消息；服务没起来时每一种都按失败回。
fn answer(
    effect: CollectionEffect,
    service: Result<RepositoryCollections, String>,
) -> CollectionMessage {
    let saved = |repo_id: String, done, result| CollectionMessage::Saved {
        repo_id,
        done,
        result,
    };
    match effect {
        CollectionEffect::Load { repo_id, seq } => {
            let result = service.and_then(|service| {
                Ok(Shelf {
                    collections: service.list_collections(repo_id.clone())?,
                    folders: service.list_folder_info(repo_id.clone())?,
                })
            });
            CollectionMessage::Loaded {
                repo_id,
                seq,
                result,
            }
        }
        CollectionEffect::Create(request, assets) => {
            let repo_id = request.repo_id.clone();
            let result = service.and_then(|service| service.save_collection(request));
            CollectionMessage::Created {
                repo_id,
                assets,
                result,
            }
        }
        CollectionEffect::Held(request, seq) => {
            let repo_id = request.repo_id.clone();
            let result = service.and_then(|service| service.asset_collections(request));
            CollectionMessage::Members(MembersMessage::Held {
                repo_id,
                seq,
                result,
            })
        }
        CollectionEffect::Save(request, done) => {
            let repo_id = request.repo_id.clone();
            let result = service.and_then(|service| service.save_collection(request).map(drop));
            saved(repo_id, done, result)
        }
        CollectionEffect::SetFolder(request, done) => {
            let repo_id = request.repo_id.clone();
            let result = service.and_then(|service| service.set_folder_info(request).map(drop));
            saved(repo_id, done, result)
        }
        CollectionEffect::SetMembers(request) => {
            let repo_id = request.repo_id.clone();
            let result =
                service.and_then(|service| service.set_collection_members(request).map(drop));
            saved(repo_id, Done::Changed, result)
        }
        CollectionEffect::Order { task_id, .. } => CollectionMessage::Ordered {
            task_id,
            result: Err("次序要由后台任务记".into()),
        },
        CollectionEffect::Delete {
            repo_id,
            collection_id,
        } => {
            let result = service
                .and_then(|service| service.delete_collection(repo_id.clone(), collection_id));
            saved(repo_id, Done::Changed, result)
        }
    }
}
