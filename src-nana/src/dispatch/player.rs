//! 把播放列表副作用交给已有的仓库交互。
//!
//! 成员、排序和按路径添加都没有替身。当前项的音视频在任务里打开成流式会话，图片读出字节再解码；
//! 条目里的相对路径由仓库服务换成本机路径，不直接拿去读盘；在线条目先经 `momobako.playback.prepare` 准备播放源，
//! 用后端交回的本地文件（`dispatch/playback_source.rs`）。任务都经 `task_guard` 派发：服务没起来、任务排不进去或任务 panic（解码器出错）
//! 时写回错误，避免界面停在“正在提交”或“读取中”。

use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::backend::services::repository::{FileReadRequest, PlaylistItemRemoveRequest};
use crate::dispatch::playback_source::{
    MediaRequest, Opened, Requester, open_media, prepare_and_read,
};
use crate::dispatch::task_guard::spawn_service;
use crate::shell::player::{
    LoadedItem, PlayerEffect, PlayerMessage, decode_loaded, preferences_path, sessions_path,
    settings_path,
};
use crate::shell::{ShellMessage, SourcePrep};

/// 执行播放器归约留下的请求。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for effect in app.shell.player.take_effects() {
        match effect {
            PlayerEffect::PersistSettings => app.shell.player.save_settings_file(&settings_path()),
            PlayerEffect::PersistSessions => app.shell.player.save_sessions_file(&sessions_path()),
            PlayerEffect::PersistPreferences => {
                app.shell.player.save_preferences_file(&preferences_path())
            }
            PlayerEffect::LoadMemberships { repo_id } => {
                dispatch_memberships(app, context, repo_id)
            }
            PlayerEffect::SetMembership(request) => dispatch_set_membership(app, context, request),
            PlayerEffect::AddByPaths(request) => dispatch_add_paths(app, context, request),
            PlayerEffect::RemoveItem(request) => dispatch_remove_item(app, context, request),
            PlayerEffect::Reorder(request) => dispatch_reorder(app, context, request),
            PlayerEffect::RestoreDetail {
                repo_id,
                playlist_id,
            } => dispatch_restore(app, context, repo_id, playlist_id),
            PlayerEffect::LoadItem {
                repo_id,
                item_id,
                path,
                extension,
                still,
                generation,
                virtual_entry,
            } => {
                dispatch_load_item(
                    app,
                    context,
                    LoadRequest {
                        repo_id,
                        item_id,
                        path,
                        extension,
                        still,
                        generation,
                        virtual_entry,
                    },
                );
            }
        }
    }
}

fn dispatch_memberships(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    repo_id: String,
) {
    let failed_repo = repo_id.clone();
    let failed = move |error| {
        player(PlayerMessage::MembershipsLoaded {
            repo_id: failed_repo.clone(),
            result: Err(error),
        })
    };
    spawn_service(
        app.services.as_ref(),
        context,
        "播放集成员",
        failed,
        |services| {
            let interaction = services.repository_interaction.clone();
            move || {
                let result = interaction
                    .list_playlist_memberships(repo_id.clone())
                    .map(|index| index.memberships);
                player(PlayerMessage::MembershipsLoaded { repo_id, result })
            }
        },
    );
}

fn dispatch_set_membership(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    request: crate::backend::services::repository::PlaylistMembershipRequest,
) {
    let repo_id = request.repo_id.clone();
    let saved = move |result| {
        let repo_id = repo_id.clone();
        player(PlayerMessage::MembershipSaved { repo_id, result })
    };
    let failed = saved.clone();
    spawn_service(
        app.services.as_ref(),
        context,
        "播放集成员",
        move |error| failed(Err(error)),
        move |services| {
            let interaction = services.repository_interaction.clone();
            move || saved(interaction.set_playlist_membership(request))
        },
    );
}

fn dispatch_add_paths(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    request: crate::backend::services::repository::PlaylistItemsByPathsAddRequest,
) {
    let failed = |error| player(PlayerMessage::PathsAdded(Err(error)));
    spawn_service(
        app.services.as_ref(),
        context,
        "播放集添加条目",
        failed,
        |services| {
            let interaction = services.repository_interaction.clone();
            move || {
                player(PlayerMessage::PathsAdded(
                    interaction.add_playlist_items_by_paths(request),
                ))
            }
        },
    );
}

fn dispatch_reorder(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    request: crate::backend::services::repository::PlaylistItemsOrderRequest,
) {
    let failed = |error| player(PlayerMessage::ItemsChanged(Err(error)));
    spawn_service(
        app.services.as_ref(),
        context,
        "播放集排序",
        failed,
        |services| {
            let interaction = services.repository_interaction.clone();
            move || {
                player(PlayerMessage::ItemsChanged(
                    interaction.reorder_playlist_items(request),
                ))
            }
        },
    );
}

fn dispatch_restore(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    repo_id: String,
    playlist_id: String,
) {
    let failed = |error| player(PlayerMessage::RestoreDetail(Err(error)));
    spawn_service(
        app.services.as_ref(),
        context,
        "播放集详情",
        failed,
        |services| {
            let interaction = services.repository_interaction.clone();
            move || {
                player(PlayerMessage::RestoreDetail(
                    interaction.get_playlist_detail(repo_id, playlist_id),
                ))
            }
        },
    );
}

/// 一次当前项读取请求。`virtual_entry` 是在线条目，先准备播放源。
struct LoadRequest {
    repo_id: String,
    item_id: String,
    path: String,
    extension: String,
    still: bool,
    generation: u64,
    virtual_entry: bool,
}

/// 装载当前项：音视频在任务里打开成流式会话，打不开时整段解码；图片经仓库服务读出字节再解码。在线条目先准备
/// 播放源，失败时标成可以重试（`dispatch/playback_source.rs`）。
fn dispatch_load_item(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    request: LoadRequest,
) {
    let LoadRequest {
        repo_id,
        item_id,
        path,
        extension,
        still,
        generation,
        virtual_entry,
    } = request;
    let failed_item = item_id.clone();
    let failed = move |error| {
        let prep = SourcePrep {
            retryable: virtual_entry,
            ..SourcePrep::default()
        };
        player(PlayerMessage::ItemLoaded {
            item_id: failed_item.clone(),
            generation,
            still,
            result: Err(error),
            prep,
        })
    };
    spawn_service(
        app.services.as_ref(),
        context,
        "播放当前项读取",
        failed,
        |services| {
            let query = services.repository_query.clone();
            let tasks = services.tasks.clone();
            move || {
                let (result, prep) = if still {
                    let (bytes, prep) = if virtual_entry {
                        prepare_and_read(&tasks, Requester::Player, &repo_id, &path)
                    } else {
                        let bytes = query
                            .read_file(FileReadRequest {
                                repo_id: repo_id.clone(),
                                path: path.clone(),
                            })
                            .map_err(|error| {
                                eprintln!("Nana 播放当前项读取失败：{path}：{error}");
                                format!("无法读取当前项：{error}")
                            });
                        (bytes, SourcePrep::default())
                    };
                    let result =
                        bytes.and_then(|bytes| decode_loaded(&repo_id, still, &extension, &bytes));
                    (result, prep)
                } else {
                    let (result, prep, _) = open_media(
                        &query,
                        &tasks,
                        MediaRequest {
                            requester: Requester::Player,
                            repo_id: &repo_id,
                            path: &path,
                            extension: &extension,
                            virtual_entry,
                        },
                    );
                    let result = result.map(|opened| match opened {
                        Opened::Stream(parts) => LoadedItem::Stream(parts),
                        Opened::Memory(parts) => LoadedItem::Media(parts),
                    });
                    (result, prep)
                };
                player(PlayerMessage::ItemLoaded {
                    item_id,
                    generation,
                    still,
                    result,
                    prep,
                })
            }
        },
    );
}

fn dispatch_remove_item(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    request: PlaylistItemRemoveRequest,
) {
    let failed = |error| player(PlayerMessage::ItemsChanged(Err(error)));
    spawn_service(
        app.services.as_ref(),
        context,
        "播放列表项目移除",
        failed,
        |services| {
            let interaction = services.repository_interaction.clone();
            move || {
                player(PlayerMessage::ItemsChanged(
                    interaction.remove_playlist_item(request),
                ))
            }
        },
    );
}

fn player(message: PlayerMessage) -> ShellMessage {
    ShellMessage::Player(message)
}
