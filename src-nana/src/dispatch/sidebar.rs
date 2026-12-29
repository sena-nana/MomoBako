//! 把侧栏副作用交给已有的仓库树、智能文件夹、播放集和附加协议。任务都经 `task_guard` 派发：服务没起来、任务排不
//! 进去或任务 panic 时把错误写回侧栏，刷新和对话框不会停在进行中。

use crate::MomoBakoApplication;
use crate::backend::app::repository::RepositoryInteractionService;
use crate::backend::services::mutsuki_runner::{RepositoryAttach, RepositoryCreate};
use crate::backend::services::repository::{
    EntryList, EntryQuery, FileBrowserRequest, RecentAccessHistoryClearRequest,
    RepositoryFolderRequest, SmartFolderUpdateRequest,
};
use crate::dispatch::task_guard::{TaskHost, spawn_service};
use crate::shell::{
    ShellMessage, SidebarEffect, SidebarMessage, SidebarSmartFolder, SidebarTree,
    SmartFolderChange, SmartFolderOutcome, SmartFolderResult, VirtualQuery,
};

/// 执行侧栏归约留下的请求。
pub(crate) fn effects(app: &mut MomoBakoApplication, context: &impl TaskHost) {
    for effect in app.shell.sidebar.take_effects() {
        match effect {
            SidebarEffect::LoadTree { repo_id } => dispatch_tree(app, context, repo_id),
            SidebarEffect::LoadSmartFolders { repo_id } => {
                dispatch_smart_folders(app, context, repo_id)
            }
            SidebarEffect::QuerySmartFolder {
                repo_id,
                smart_folder_id,
                seq,
                seed,
            } => {
                let id = (smart_folder_id.clone(), seq);
                dispatch_smart_query(app, context, repo_id, id, move |interaction, repo_id| {
                    let found = interaction.list_smart_folder(repo_id, smart_folder_id, seed)?;
                    Ok(Found {
                        name: found.smart_folder.name,
                        query: found.query,
                        unread: found.unread,
                        list: found.list,
                    })
                });
            }
            SidebarEffect::QueryFilter {
                repo_id,
                view_id,
                seq,
                seed,
            } => {
                let Some(view) = app.shell.sidebar.filter_view() else {
                    eprintln!("Nana 筛选条件已经换掉，不查：{view_id}");
                    continue;
                };
                let query = view.request.query.clone();
                dispatch_smart_query(
                    app,
                    context,
                    repo_id,
                    (view_id, seq),
                    move |interaction, repo_id| {
                        let found = interaction.list_entries(repo_id, query, seed)?;
                        Ok(Found {
                            name: String::new(),
                            query: found.query,
                            unread: found.unread,
                            list: found.list,
                        })
                    },
                );
            }
            SidebarEffect::CreateSmartFolder(request) => {
                let repo_id = request.repo_id.clone();
                dispatch_save_smart(
                    app,
                    context,
                    "新建智能文件夹",
                    repo_id,
                    move |interaction| {
                        let response = interaction.create_smart_folder(request)?;
                        let created = response.smart_folder.map(|folder| folder.smart_folder_id);
                        Ok((response.smart_folders, SmartFolderChange::Created(created)))
                    },
                );
            }
            SidebarEffect::UpdateSmartFolder(request) => {
                let repo_id = request.repo_id.clone();
                let edited = request.smart_folder_id.clone();
                dispatch_save_smart(
                    app,
                    context,
                    "保存智能文件夹",
                    repo_id,
                    move |interaction| {
                        let response = interaction.update_smart_folder(request)?;
                        Ok((response.smart_folders, SmartFolderChange::Updated(edited)))
                    },
                );
            }
            SidebarEffect::SaveSmartQuery(request) => dispatch_save_query(app, context, request),
            SidebarEffect::DeleteSmartFolder {
                repo_id,
                smart_folder_id,
            } => {
                let task_repo = repo_id.clone();
                dispatch_save_smart(
                    app,
                    context,
                    "删除智能文件夹",
                    repo_id,
                    move |interaction| {
                        let response =
                            interaction.delete_smart_folder(task_repo, smart_folder_id.clone())?;
                        Ok((
                            response.smart_folders,
                            SmartFolderChange::Deleted(smart_folder_id),
                        ))
                    },
                );
            }
            SidebarEffect::DeletePlaylist {
                repo_id,
                playlist_id,
            } => dispatch_delete_playlist(app, context, repo_id, playlist_id),
            SidebarEffect::CreatePlaylist {
                repo_id,
                name,
                player_type_id,
            } => {
                dispatch_create_playlist(app, context, repo_id, name, player_type_id);
            }
            SidebarEffect::CreateBackendRepository {
                name,
                path,
                plugin_id,
                config,
            } => {
                dispatch_create_backend(app, context, name, path, plugin_id, config);
            }
            SidebarEffect::LoadPlaylists { repo_id } => dispatch_playlists(app, context, repo_id),
            SidebarEffect::LoadPlaylistDetail {
                repo_id,
                playlist_id,
            } => {
                dispatch_playlist_detail(app, context, repo_id, playlist_id);
            }
            SidebarEffect::Browse {
                repo_id,
                path,
                trash,
                progress,
            } => {
                let request = browse_request(&app.shell, &repo_id, &path, trash, progress);
                app.shell.note_sidebar_browse(&path, trash, progress);
                dispatch_browse_request(app, context, request);
            }
            SidebarEffect::AttachRepository { path } => dispatch_attach(app, context, path),
            SidebarEffect::ClearRecent { repo_id } => dispatch_clear_recent(app, context, repo_id),
        }
    }
}

/// 清空最近使用。失败时把错误写回侧栏，不假装已经清空。
fn dispatch_clear_recent(app: &MomoBakoApplication, context: &impl TaskHost, repo_id: String) {
    let failed_repo = repo_id.clone();
    let failed = move |error| {
        sidebar_message(SidebarMessage::RecentCleared {
            repo_id: failed_repo.clone(),
            result: Err(error),
        })
    };
    spawn_service(
        app.services.as_ref(),
        context,
        "清空最近使用",
        failed,
        |services| {
            let interaction = services.repository_interaction.clone();
            move || {
                let result = interaction
                    .clear_recent_access_history(RecentAccessHistoryClearRequest {
                        repo_id: repo_id.clone(),
                    })
                    .map(|response| response.cleared_count);
                sidebar_message(SidebarMessage::RecentCleared { repo_id, result })
            }
        },
    );
}

fn dispatch_tree(app: &MomoBakoApplication, context: &impl TaskHost, repo_id: String) {
    let failed_repo = repo_id.clone();
    let failed = move |error| {
        sidebar_message(SidebarMessage::SidebarTreeLoaded {
            repo_id: failed_repo.clone(),
            result: Err(error),
        })
    };
    spawn_service(
        app.services.as_ref(),
        context,
        "目录树",
        failed,
        |services| {
            let browser = services.file_browser.clone();
            move || {
                let result = browser
                    .get_repository_tree(repo_id.clone())
                    .map(|snapshot| SidebarTree::from_nodes(&snapshot.tree));
                sidebar_message(SidebarMessage::SidebarTreeLoaded { repo_id, result })
            }
        },
    );
}

fn dispatch_smart_folders(app: &MomoBakoApplication, context: &impl TaskHost, repo_id: String) {
    let failed_repo = repo_id.clone();
    let failed = move |error| {
        sidebar_message(SidebarMessage::SidebarSmartFoldersLoaded {
            repo_id: failed_repo.clone(),
            result: Err(error),
        })
    };
    spawn_service(
        app.services.as_ref(),
        context,
        "智能文件夹",
        failed,
        |services| {
            let interaction = services.repository_interaction.clone();
            move || {
                let result = interaction
                    .list_smart_folders(repo_id.clone())
                    .map(|folders| {
                        folders
                            .iter()
                            .map(SidebarSmartFolder::from_tree_node)
                            .collect()
                    });
                sidebar_message(SidebarMessage::SidebarSmartFoldersLoaded { repo_id, result })
            }
        },
    );
}

/// 那句话里改的条件存回智能文件夹，不经过对话框。
fn dispatch_save_query(
    app: &MomoBakoApplication,
    context: &impl TaskHost,
    request: SmartFolderUpdateRequest,
) {
    let (repo_id, smart_folder_id) = (request.repo_id.clone(), request.smart_folder_id.clone());
    let saved = move |result| {
        sidebar_message(SidebarMessage::SmartQuerySaved {
            repo_id: repo_id.clone(),
            smart_folder_id: smart_folder_id.clone(),
            result,
        })
    };
    let failed = saved.clone();
    spawn_service(
        app.services.as_ref(),
        context,
        "保存智能文件夹的条件",
        move |error| failed(Err(error)),
        |services| {
            let interaction = services.repository_interaction.clone();
            move || {
                saved(interaction.update_smart_folder(request).map(|response| {
                    response
                        .smart_folders
                        .iter()
                        .map(SidebarSmartFolder::from_tree_node)
                        .collect()
                }))
            }
        },
    );
}

/// 新建、编辑、删除智能文件夹：在任务里调 `save`，结果（整份智能文件夹树和这次改的是哪个）回
/// `SmartFolderSaved`，归约据此打开新建的、重查或退出被删的（`shell/sidebar/smart_flow.rs`）。
fn dispatch_save_smart(
    app: &MomoBakoApplication,
    context: &impl TaskHost,
    what: &str,
    repo_id: String,
    save: impl FnOnce(
        crate::backend::app::RepositoryInteractionService,
    ) -> Result<
        (
            Vec<crate::backend::services::repository::SmartFolderTreeNode>,
            SmartFolderChange,
        ),
        String,
    > + Send
    + 'static,
) {
    let failed_repo = repo_id.clone();
    let failed = move |error| {
        sidebar_message(SidebarMessage::SmartFolderSaved {
            repo_id: failed_repo.clone(),
            result: Err(error),
        })
    };
    spawn_service(app.services.as_ref(), context, what, failed, |services| {
        let interaction = services.repository_interaction.clone();
        move || {
            let result = save(interaction).map(|(folders, change)| SmartFolderOutcome {
                folders: folders
                    .iter()
                    .map(SidebarSmartFolder::from_tree_node)
                    .collect(),
                change,
            });
            sidebar_message(SidebarMessage::SmartFolderSaved { repo_id, result })
        }
    });
}

fn dispatch_delete_playlist(
    app: &MomoBakoApplication,
    context: &impl TaskHost,
    repo_id: String,
    playlist_id: String,
) {
    let failed_repo = repo_id.clone();
    let failed = move |error| ShellMessage::PlaylistsLoaded {
        repo_id: failed_repo.clone(),
        result: Err(error),
    };
    spawn_service(
        app.services.as_ref(),
        context,
        "移除播放集",
        failed,
        |services| {
            let interaction = services.repository_interaction.clone();
            move || {
                let result = interaction
                    .delete_playlist(repo_id.clone(), playlist_id)
                    .map(|response| response.playlists);
                ShellMessage::PlaylistsLoaded { repo_id, result }
            }
        },
    );
}

/// 新建播放集。成功时带上整份列表和新播放集的编号，归约接着点开它；
/// 失败时按失败写回，对话框不会停在处理中。
fn dispatch_create_playlist(
    app: &MomoBakoApplication,
    context: &impl TaskHost,
    repo_id: String,
    name: String,
    player_type_id: String,
) {
    let request = crate::backend::services::repository::PlaylistMutationRequest {
        repo_id: repo_id.clone(),
        playlist_id: None,
        name,
        player_type_id,
    };
    let failed_repo = repo_id.clone();
    let failed = move |error| ShellMessage::PlaylistCreated {
        repo_id: failed_repo.clone(),
        result: Err(error),
    };
    spawn_service(
        app.services.as_ref(),
        context,
        "新建播放集",
        failed,
        |services| {
            let interaction = services.repository_interaction.clone();
            move || {
                let result = interaction.create_playlist(request).map(|response| {
                    let open = response
                        .playlist
                        .as_ref()
                        .map(|playlist| playlist.playlist_id.clone());
                    (response.playlists, open)
                });
                ShellMessage::PlaylistCreated { repo_id, result }
            }
        },
    );
}

fn dispatch_create_backend(
    app: &MomoBakoApplication,
    context: &impl TaskHost,
    name: String,
    path: String,
    plugin_id: String,
    config: Option<serde_json::Value>,
) {
    let request = crate::backend::services::repository::RepositoryMutationRequest {
        repo_id: None,
        name,
        path,
        backend_plugin_id: Some(plugin_id),
        backend_config: config,
        skip_initial_sync: false,
    };
    let failed = |error| sidebar_message(SidebarMessage::RepositoryAttachFinished(Err(error)));
    spawn_service(
        app.services.as_ref(),
        context,
        "创建资源库",
        failed,
        |services| {
            let tasks = services.tasks.clone();
            move || {
                let result = tasks
                    .run::<RepositoryCreate>(request)
                    .map(|output| output.result.repository);
                sidebar_message(SidebarMessage::RepositoryAttachFinished(result))
            }
        },
    );
}

/// 随清单一起取内容的条数：够铺满第一屏，列表按前 200 条决定多出哪几列。
const FIRST_PAGE: usize = 200;

/// 查回来的名字、连同父级一起的条件、认不出来的条件和结果清单。
struct Found {
    name: String,
    query: EntryQuery,
    unread: Vec<String>,
    list: EntryList,
}

/// 清单铺成行，带上开头一批的内容。内容没读到时先空着，露出来的会再读一次。
fn with_first_page(
    interaction: &RepositoryInteractionService,
    repo_id: &str,
    list: EntryList,
    collection: Option<String>,
) -> VirtualQuery {
    let mut found = VirtualQuery {
        collection,
        ..VirtualQuery::of(list)
    };
    let asked = found.first_page(FIRST_PAGE);
    if asked.is_empty() {
        return found;
    }
    let (folder, collection) = (&found.folder, found.collection.as_deref());
    match super::files::load_content(interaction, repo_id, folder, collection, asked.clone()) {
        Ok(page) => found.fill(&asked, page.rows),
        Err(error) => eprintln!("Nana 读取查询结果开头的内容失败：{error}"),
    }
    found
}

/// 查智能文件夹或者没保存的条件，结果按编号和第几次查认。
fn dispatch_smart_query(
    app: &MomoBakoApplication,
    context: &impl TaskHost,
    repo_id: String,
    (smart_folder_id, seq): (String, u64),
    query: impl FnOnce(&RepositoryInteractionService, String) -> Result<Found, String> + Send + 'static,
) {
    let (failed_repo, failed_id) = (repo_id.clone(), smart_folder_id.clone());
    let failed = move |error| {
        sidebar_message(SidebarMessage::SidebarSmartFolderQueried {
            repo_id: failed_repo.clone(),
            smart_folder_id: failed_id.clone(),
            seq,
            result: Err(error),
        })
    };
    spawn_service(
        app.services.as_ref(),
        context,
        "智能文件夹查询",
        failed,
        |services| {
            let interaction = services.repository_interaction.clone();
            move || {
                let result = query(&interaction, repo_id.clone()).map(|found| SmartFolderResult {
                    name: found.name,
                    unread: found.unread,
                    found: with_first_page(
                        &interaction,
                        &repo_id,
                        found.list,
                        found.query.collection_id.clone(),
                    ),
                    query: found.query,
                });
                sidebar_message(SidebarMessage::SidebarSmartFolderQueried {
                    repo_id,
                    smart_folder_id,
                    seq,
                    result,
                })
            }
        },
    );
}

fn dispatch_playlists(app: &MomoBakoApplication, context: &impl TaskHost, repo_id: String) {
    let failed_repo = repo_id.clone();
    let failed = move |error| {
        sidebar_message(SidebarMessage::SidebarPlaylistsLoaded {
            repo_id: failed_repo.clone(),
            result: Err(error),
        })
    };
    spawn_service(
        app.services.as_ref(),
        context,
        "播放集列表",
        failed,
        |services| {
            let interaction = services.repository_interaction.clone();
            move || {
                super::legacy_asmr_playlist::migrate(&interaction, &repo_id);
                let result = interaction.list_playlists(repo_id.clone());
                sidebar_message(SidebarMessage::SidebarPlaylistsLoaded { repo_id, result })
            }
        },
    );
}

fn dispatch_playlist_detail(
    app: &MomoBakoApplication,
    context: &impl TaskHost,
    repo_id: String,
    playlist_id: String,
) {
    let failed = |error| ShellMessage::PlaylistDetailLoaded(Err(error));
    spawn_service(
        app.services.as_ref(),
        context,
        "播放集详情",
        failed,
        |services| {
            let interaction = services.repository_interaction.clone();
            move || {
                ShellMessage::PlaylistDetailLoaded(
                    interaction.get_playlist_detail(repo_id, playlist_id),
                )
            }
        },
    );
}

/// 交出 `prepare` 暂存的目录浏览，并写成和领域服务相同的请求。
pub(crate) fn dispatch_prepared_browses(
    shell: &mut crate::shell::ShellViewModel,
) -> Vec<FileBrowserRequest> {
    let staged = std::mem::take(&mut shell.staged_browses);
    staged
        .into_iter()
        .filter_map(|effect| match effect {
            SidebarEffect::Browse {
                repo_id,
                path,
                trash,
                progress,
            } => Some(browse_request(shell, &repo_id, &path, trash, progress)),
            _ => None,
        })
        .collect()
}

/// 侧栏打开目录。再点已经显示的这一层时，条数不少于列表里已经有的，避免静默重读把续读出来的条目读少。
fn browse_request(
    shell: &crate::shell::ShellViewModel,
    repo_id: &str,
    path: &str,
    trash: bool,
    progress: bool,
) -> FileBrowserRequest {
    let limit = if !progress && shell.files.shows_directory(path, trash) {
        shell.files.listed_count().max(200)
    } else {
        200
    };
    FileBrowserRequest {
        repo_id: repo_id.to_string(),
        directory_path: if trash || path.is_empty() {
            None
        } else {
            Some(path.to_string())
        },
        include_tree: Some(false),
        special_location: if trash { Some("trash".into()) } else { None },
        offset: Some(0),
        limit: Some(limit),
        sort: shell.browse_sort(path, trash),
    }
}

pub(crate) fn dispatch_browse_request(
    app: &MomoBakoApplication,
    context: &impl TaskHost,
    request: FileBrowserRequest,
) {
    let failed = |error| ShellMessage::FileBrowserLoaded(Err(error));
    spawn_service(
        app.services.as_ref(),
        context,
        "目录浏览",
        failed,
        |services| {
            let browser = services.file_browser.clone();
            move || ShellMessage::FileBrowserLoaded(browser.get_file_browser(request))
        },
    );
}

fn dispatch_attach(app: &MomoBakoApplication, context: &impl TaskHost, path: String) {
    let failed = |error| sidebar_message(SidebarMessage::RepositoryAttachFinished(Err(error)));
    spawn_service(
        app.services.as_ref(),
        context,
        "附加资源库",
        failed,
        |services| {
            let tasks = services.tasks.clone();
            move || {
                let result = tasks
                    .run::<RepositoryAttach>(RepositoryFolderRequest { path })
                    .map(|output| output.result.repository);
                sidebar_message(SidebarMessage::RepositoryAttachFinished(result))
            }
        },
    );
}

fn sidebar_message(message: SidebarMessage) -> ShellMessage {
    ShellMessage::Sidebar(message)
}
