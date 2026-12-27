//! 把文件浏览副作用交给已有的文件浏览应用服务和 Mutsuki 协议。
//!
//! 新建、重命名和回收站变更返回目录快照。复制、移动和删除走协议，成功后再重新读取目录，
//! 不用协议 JSON 改写本地行。复制、移动、删除的协议 JSON 若带文件夹树，只把树交给侧栏。
//! 任务都经 `task_guard` 派发：服务没起来、任务排不进去或任务 panic 时把错误写回状态，按钮不会停在进行中。

use nana_ui::RuntimeProgramContext;

mod batch;
mod effects;
mod organize;
mod protocol;
mod rename;

pub(super) use effects::load_content;
#[cfg(test)]
pub(crate) use protocol::protocol_folder_tree;

use crate::MomoBakoApplication;
use crate::backend::services::mutsuki_runner::{EagleImport, EntryCopy, EntryDelete, EntryMove};
use crate::backend::services::repository::{
    EagleLibraryImportRequest, EntryDeleteRequest, FileCopyRequest, FileMoveRequest,
    FileRenameRequest,
};
use crate::dispatch::task_guard::spawn_service;
use crate::shell::{
    FileContext, FilesEffect, FilesMessage, OrganizeEffect, ShellMessage, display_mode_path,
};

/// 执行文件归约留下的请求。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    let ctx = FileContext::from_model(&app.shell);
    for effect in app.shell.files.take_effects() {
        // 按路径动手的都带上列表上各是哪一件，后端先核对再动。
        let files = &app.shell.files;
        match effect {
            FilesEffect::Browse {
                repo_id,
                path,
                trash,
                offset,
                limit,
                ..
            } => {
                effects::dispatch_browse(app, context, repo_id, path, trash, offset, limit);
            }
            FilesEffect::PrefetchVirtualPage {
                repo_id,
                path,
                trash,
                offset,
                limit,
            } => {
                effects::dispatch_virtual_page(app, context, repo_id, path, trash, offset, limit);
            }
            FilesEffect::CreateDirectory {
                repo_id,
                parent,
                name,
            } => {
                effects::dispatch_create(app, context, repo_id, parent, name, true);
            }
            FilesEffect::CreateFile {
                repo_id,
                parent,
                name,
            } => {
                effects::dispatch_create(app, context, repo_id, parent, name, false);
            }
            FilesEffect::Rename {
                repo_id,
                path,
                new_name,
            } => {
                let expected = files.expected_of(&ctx, [&path]);
                let request = FileRenameRequest {
                    repo_id,
                    path,
                    new_name,
                    expected,
                };
                effects::dispatch_rename(app, context, request)
            }
            FilesEffect::RenameBatch { repo_id, items } => {
                let expected = files.expected_of(&ctx, items.iter().map(|(path, _)| path));
                rename::dispatch_rename_batch(app, context, repo_id, items, expected)
            }
            FilesEffect::ApplyOperation { request, .. } => {
                super::operations::apply(app, context, request)
            }
            FilesEffect::Organize(mut effect) => {
                if let OrganizeEffect::Preview { request, .. } = &mut effect {
                    request.expected = files.expected_of(&ctx, &request.paths);
                }
                organize::dispatch(app, context, effect)
            }
            FilesEffect::Copy {
                repo_id,
                sources,
                parent,
            } => {
                let repo = repo_id.clone();
                let request = FileCopyRequest {
                    expected: files.expected_of(&ctx, &sources),
                    repo_id,
                    source_paths: sources,
                    parent_path: parent,
                    mode: Some("hardlinkPreferred".into()),
                };
                protocol::dispatch_protocol(
                    app,
                    context,
                    repo,
                    "复制",
                    true,
                    true,
                    move |tasks| {
                        tasks
                            .run::<EntryCopy>(request)
                            .map(|output| Some(output.result))
                    },
                );
            }
            FilesEffect::Move {
                repo_id,
                sources,
                parent,
            } => {
                let repo = repo_id.clone();
                let request = FileMoveRequest {
                    expected: files.expected_of(&ctx, &sources),
                    repo_id,
                    source_paths: sources,
                    parent_path: parent,
                };
                protocol::dispatch_protocol(
                    app,
                    context,
                    repo,
                    "移动",
                    false,
                    true,
                    move |tasks| {
                        tasks
                            .run::<EntryMove>(request)
                            .map(|output| Some(output.result))
                    },
                );
            }
            FilesEffect::ImportEagle {
                repo_id,
                parent,
                library_path,
                mode,
            } => {
                let request = EagleLibraryImportRequest {
                    repo_id,
                    parent_path: parent,
                    library_path,
                    mode,
                };
                let settled = {
                    let repo_id = request.repo_id.clone();
                    move |result| {
                        files_message(FilesMessage::EagleImportSettled { repo_id, result })
                    }
                };
                let failed = {
                    let settled = settled.clone();
                    move |error| settled.clone()(Err(error))
                };
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "Eagle 导入",
                    failed,
                    |services| {
                        let tasks = services.tasks.clone();
                        move || {
                            let result = tasks.run::<EagleImport>(request).map(|output| {
                                crate::shell::admin::eagle_import_report(&output.result)
                            });
                            settled(result)
                        }
                    },
                );
            }
            FilesEffect::Delete {
                repo_id,
                paths,
                mode,
            } => {
                let repo = repo_id.clone();
                // 回收站里的已经不在原处，没有可以核对的。
                let expected = match ctx.trash {
                    true => Vec::new(),
                    false => files.expected_of(&ctx, &paths),
                };
                protocol::dispatch_protocol(
                    app,
                    context,
                    repo,
                    "删除",
                    false,
                    true,
                    move |tasks| {
                        if paths.is_empty() {
                            return Ok(None);
                        }
                        tasks
                            .run::<EntryDelete>(EntryDeleteRequest::Batch {
                                repo_id,
                                paths,
                                mode,
                                expected,
                            })
                            .map(|output| output.result.snapshot)
                    },
                );
            }
            FilesEffect::MutateTrash {
                repo_id,
                action,
                paths,
            } => protocol::dispatch_trash(app, context, repo_id, action, paths),
            FilesEffect::LoadContent {
                repo_id,
                folder,
                asset_ids,
            } => effects::dispatch_content(app, context, repo_id, folder, asset_ids),
            FilesEffect::LoadHardlinks { repo_id, epoch } => protocol::dispatch_hardlinks(
                app,
                context,
                repo_id,
                protocol::HardlinkRead::Load,
                epoch,
            ),
            FilesEffect::RefreshHardlinks { repo_id, epoch } => protocol::dispatch_hardlinks(
                app,
                context,
                repo_id,
                protocol::HardlinkRead::Refresh,
                epoch,
            ),
            FilesEffect::CheckHardlinks { repo_id, epoch } => protocol::dispatch_hardlinks(
                app,
                context,
                repo_id,
                protocol::HardlinkRead::Check,
                epoch,
            ),
            FilesEffect::ConfirmHardlink {
                repo_id,
                candidate_id,
            } => {
                protocol::dispatch_confirm_hardlink(app, context, repo_id, candidate_id);
            }
            FilesEffect::LoadAsset { repo_id, asset_id } => {
                let ask = app.shell.detail_asks.ask();
                protocol::dispatch_asset(app, context, repo_id, asset_id, ask)
            }
            FilesEffect::BatchMetadata {
                repo_id,
                asset_ids,
                change,
            } => batch::dispatch_batch(app, context, repo_id, asset_ids, change),
            FilesEffect::PersistDisplayMode => {
                app.shell.files.save_display_mode_file(&display_mode_path())
            }
            FilesEffect::DecodeThumbnails { paths } => effects::dispatch_thumbnails(context, paths),
            FilesEffect::EnsureThumbnail {
                repo_id,
                path,
                source_url,
            } => {
                effects::dispatch_ensure(app, context, repo_id, path, source_url);
            }
            FilesEffect::SaveCover {
                repo_id,
                path,
                source_url,
                pasted,
            } => {
                effects::dispatch_save_cover(app, context, repo_id, path, source_url, pasted);
            }
            FilesEffect::MutateThumbnail {
                repo_id,
                path,
                kind,
                action,
                source_path,
                image_bytes,
            } => {
                effects::dispatch_thumbnail(
                    app,
                    context,
                    repo_id,
                    path,
                    kind,
                    action,
                    source_path,
                    image_bytes,
                );
            }
            FilesEffect::CopyText(text) => {
                super::take::copy_text(app, context, text, |error| {
                    files_message(FilesMessage::NoteError(format!("复制失败：{error}")))
                });
            }
        }
    }
}

fn files_message(message: FilesMessage) -> ShellMessage {
    ShellMessage::Files(message)
}

fn snapshot_message(
    repo_id: String,
    result: Result<crate::backend::services::repository::FileBrowserSnapshot, String>,
    created_name: Option<String>,
) -> ShellMessage {
    files_message(FilesMessage::MutationSnapshot {
        repo_id,
        result,
        created_name,
    })
}
