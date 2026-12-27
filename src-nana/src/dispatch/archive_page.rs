//! 看压缩包要做的事：试密码、把东西取出来放进资源库。
//! 列目录和文件列表是同一条读取，在 `dispatch/files/effects.rs`。

use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::backend::services::repository::ArchiveUnlockRequest;
use crate::dispatch::task_guard::spawn_service;
use crate::shell::ShellMessage;
use crate::shell::archive_page::{ArchiveEffect, ArchiveMessage, archive_message};

/// 执行归约留下的请求。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for effect in app.shell.archives.take_effects() {
        match effect {
            ArchiveEffect::Unlock {
                repo_id,
                archive_path,
                password,
            } => {
                let path = archive_path.clone();
                let done = move |result| {
                    archive_message(ArchiveMessage::Unlocked {
                        archive_path: path.clone(),
                        result,
                    })
                };
                let failed = done.clone();
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "打开有密码的压缩包",
                    move |error| failed(Err(error)),
                    |services| {
                        let browser = services.file_browser.clone();
                        move || {
                            done(browser.unlock_archive(ArchiveUnlockRequest {
                                repo_id,
                                archive_path,
                                password: password.0,
                            }))
                        }
                    },
                );
            }
            ArchiveEffect::Leave => spawn_service(
                app.services.as_ref(),
                context,
                "关掉有密码的压缩包",
                |error| archive_message(ArchiveMessage::Left(Err(error))),
                |services| {
                    let browser = services.file_browser.clone();
                    move || archive_message(ArchiveMessage::Left(browser.close_locked_archives()))
                },
            ),
        }
    }
}
