//! 读写合集和文件夹的说明、图标、颜色。

use nana_ui::RuntimeProgramContext;

use super::task_guard::spawn_service;
use crate::MomoBakoApplication;
use crate::backend::app::RepositoryCollections;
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
        dispatch(app, context, effect);
    }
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
        CollectionEffect::SetOrder(request, done) => {
            let repo_id = request.repo_id.clone();
            let result = service.and_then(|service| service.set_manual_order(request));
            saved(repo_id, done, result)
        }
        CollectionEffect::Arrange(request, done) => {
            let repo_id = request.repo_id.clone();
            let result = service.and_then(|service| service.arrange(request));
            saved(repo_id, done, result)
        }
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
