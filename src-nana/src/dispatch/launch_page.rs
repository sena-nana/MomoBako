//! 游戏、软件和项目那一页要的事：请插件看里面有什么、解截图、读说明、算校验值、记启动次数。

use std::sync::Arc;

use nana_ui::RuntimeProgramContext;

use super::inspect::load_preview_pixels;
use crate::MomoBakoApplication;
use crate::backend::app::repository::RepositoryInteractionService;
use crate::backend::services::repository::FileReadRequest;
use crate::dispatch::files::load_content;
use crate::dispatch::task_guard::spawn_service;
use crate::shell::launch_page::{
    LaunchEffect, LaunchMessage, UnreadEntry, launch_message, readme_text,
};
use crate::shell::{FileRow, PreviewPixels, ShellMessage, rgba_png_data_url};

/// 读列表里还没有内容的那一件。
fn read_entry(
    interaction: &RepositoryInteractionService,
    repo_id: &str,
    entry: UnreadEntry,
) -> Result<Box<FileRow>, String> {
    let page = load_content(
        interaction,
        repo_id,
        &entry.folder,
        None,
        vec![entry.asset_id],
    )?;
    let row = page.rows.into_iter().next();
    row.map(Box::new).ok_or_else(|| "它已经不在资源库里".into())
}

/// 执行归约留下的请求。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for effect in app.shell.launch.take_effects() {
        match effect {
            LaunchEffect::Open {
                ask,
                repo_id,
                path,
                retry,
                unread,
            } => {
                let name = path.clone();
                let done = move |(result, editors, content)| {
                    launch_message(LaunchMessage::Opened {
                        ask,
                        path: name.clone(),
                        result,
                        editors,
                        content,
                    })
                };
                let failed = done.clone();
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "看里面有什么",
                    move |error| failed((Err(error), crate::editors::installed(), None)),
                    |services| {
                        let query = services.repository_query.clone();
                        let interaction = services.repository_interaction.clone();
                        move || {
                            let content =
                                unread.map(|entry| read_entry(&interaction, &repo_id, entry));
                            let work = query.open_work(FileReadRequest { repo_id, path }, retry);
                            done((work.map(Arc::new), crate::editors::installed(), content))
                        }
                    },
                );
            }
            LaunchEffect::Picture {
                ask,
                repo_id,
                path,
                edge,
            } => picture(app, context, ask, FileReadRequest { repo_id, path }, edge),
            LaunchEffect::Text { ask, repo_id, path } => {
                let done = move |result| launch_message(LaunchMessage::TextRead { ask, result });
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "读说明",
                    move |error| done(Err(error)),
                    |services| {
                        let query = services.repository_query.clone();
                        move || {
                            let bytes = query.read_file(FileReadRequest { repo_id, path });
                            done(bytes.map(|bytes| readme_text(&bytes)))
                        }
                    },
                );
            }
            LaunchEffect::Checksum { ask, repo_id, path } => {
                let done =
                    move |result| launch_message(LaunchMessage::ChecksumRead { ask, result });
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "算校验值",
                    move |error| done(Err(error)),
                    |services| {
                        let query = services.repository_query.clone();
                        move || done(query.file_checksum(FileReadRequest { repo_id, path }))
                    },
                );
            }
            LaunchEffect::Record { repo_id, path } => {
                let (repo, name) = (repo_id.clone(), path.clone());
                let done = move |result| {
                    launch_message(LaunchMessage::Recorded {
                        repo_id: repo.clone(),
                        path: name.clone(),
                        result,
                    })
                };
                let failed = done.clone();
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "记启动次数",
                    move |error| failed(Err(error)),
                    |services| {
                        let query = services.repository_query.clone();
                        move || done(query.record_launch(FileReadRequest { repo_id, path }))
                    },
                );
            }
        }
    }
}

/// 解一张图：全屏用的保持原样，页面上的缩小编成 PNG。
fn picture(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    ask: u64,
    request: FileReadRequest,
    edge: Option<u32>,
) {
    let path = request.path.clone();
    let done = move |pixels: Result<PreviewPixels, String>| {
        let path = path.clone();
        launch_message(match edge {
            None => LaunchMessage::StageRead {
                ask,
                path,
                result: pixels,
            },
            Some(edge) => LaunchMessage::PictureRead {
                ask,
                path,
                result: pixels.and_then(|pixels| shrunk(pixels, edge)),
            },
        })
    };
    let failed = done.clone();
    spawn_service(
        app.services.as_ref(),
        context,
        "解截图",
        move |error| failed(Err(error)),
        |services| {
            let query = services.repository_query.clone();
            move || done(load_preview_pixels(query, request))
        },
    );
}

/// 缩到最长边不超过 `edge`，编成 data URL。
pub(super) fn shrunk(pixels: PreviewPixels, edge: u32) -> Result<(String, (u32, u32)), String> {
    let size = (pixels.width, pixels.height);
    let long = size.0.max(size.1).max(1);
    let small = if long > edge {
        let rgba = Vec::clone(&pixels.rgba);
        let image = image::RgbaImage::from_raw(size.0, size.1, rgba).ok_or("图的大小不对")?;
        let scale = |side: u32| ((side as u64 * edge as u64 / long as u64) as u32).max(1);
        image::imageops::resize(
            &image,
            scale(size.0),
            scale(size.1),
            image::imageops::FilterType::Triangle,
        )
    } else {
        let url = rgba_png_data_url(size.0, size.1, &pixels.rgba).ok_or("图编不成 PNG")?;
        return Ok((url, size));
    };
    let url = rgba_png_data_url(small.width(), small.height(), &small).ok_or("图编不成 PNG")?;
    Ok((url, small.dimensions()))
}
