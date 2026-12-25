//! 书的预览页要的事：列出有哪几页、取几页画面、记翻页方式。
//!
//! 页由取页插件给，画面在任务线程里缩到要显示的大小，像素交回以后由宿主上传（`book_host.rs`）。

use image::DynamicImage;
use image::imageops::FilterType;
use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::backend::services::image_codec::lay_on_backdrop;
use crate::backend::services::mutsuki_host::PluginImage;
use crate::backend::services::repository::FileReadRequest;
use crate::dispatch::task_guard::spawn_service;
use crate::shell::ShellMessage;
use crate::shell::read_page::{PageAsk, PageFrame, ReadEffect, ReadMessage, ways_path};

/// 执行归约留下的请求。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for effect in app.shell.read.take_effects() {
        match effect {
            ReadEffect::List {
                book,
                repo_id,
                path,
                retry,
            } => {
                let done = move |result| ShellMessage::Read(ReadMessage::Listed { book, result });
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "列出书里的页",
                    move |error| done(Err(error)),
                    |services| {
                        let query = services.repository_query.clone();
                        move || {
                            let request = FileReadRequest { repo_id, path };
                            let pages = query.list_book_pages(request, retry);
                            done(pages.map(|pages| {
                                let size = pages.pages.into_iter();
                                size.map(|page| page.width.zip(page.height)).collect()
                            }))
                        }
                    },
                );
            }
            ReadEffect::Take { ask, repo_id, path } => {
                take(app, context, ask, FileReadRequest { repo_id, path });
            }
            ReadEffect::PersistWays => {
                if let Err(error) = app.shell.read.ways().save(&ways_path()) {
                    eprintln!("Nana 保存翻页方式失败：{error}");
                }
            }
        }
    }
}

/// 取一批页。
fn take(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    ask: PageAsk,
    request: FileReadRequest,
) {
    let (id, retry) = (ask.id, ask.retry);
    let done = move |pages| ShellMessage::Read(ReadMessage::Taken { ask: id, pages });
    let indexes = ask
        .pages
        .iter()
        .map(|(index, _)| *index)
        .collect::<Vec<_>>();
    // 界面上的大小换成屏幕上的像素。
    let scale = context.geometry().scale_factor.max(1.0);
    let wanted = ask
        .pages
        .iter()
        .map(|(index, (width, height))| {
            let pixels = |edge: f32| (edge * scale).ceil().max(1.0) as u32;
            (*index, (pixels(*width), pixels(*height)))
        })
        .collect::<Vec<_>>();
    let missing = indexes.clone();
    spawn_service(
        app.services.as_ref(),
        context,
        "取书里的页",
        move |error| {
            let failed = missing.iter().map(|index| (*index, Err(error.clone())));
            done(failed.collect())
        },
        |services| {
            let query = services.repository_query.clone();
            move || {
                let longest = wanted.iter().map(|(_, (width, height))| *width.max(height));
                let edge = longest.max().unwrap_or(1);
                let pages = query.read_book_pages(request, &indexes, edge, retry);
                let frames = pages.into_iter().map(|(index, page)| {
                    let size = wanted.iter().find(|(one, _)| *one == index);
                    let size = size.map_or((1, 1), |(_, size)| *size);
                    (index, page.and_then(|page| frame(page, size)))
                });
                done(frames.collect())
            }
        },
    );
}

/// 一页最多缩成这么高，再长的条漫切几段也太占显存。
const TALLEST: u32 = 32_000;
/// 宽度的上限，也是一张纹理的上限。
const WIDEST: u32 = 8192;

/// 缩到要显示的大小，垫上底色。比要的小的不放大。超过一张纹理的由宿主切开上传。
fn frame(page: PluginImage, (width, height): (u32, u32)) -> Result<PageFrame, String> {
    let natural = (page.width, page.height);
    let (width, height) = (width.min(WIDEST), height.min(TALLEST));
    let image: DynamicImage = page.image;
    let image = if image.width() > width || image.height() > height {
        // 网点纸缩小时用面积平均的滤波，免得起摩尔纹。
        image.resize(width, height, FilterType::CatmullRom)
    } else {
        image
    };
    let (width, height) = (image.width(), image.height());
    if width == 0 || height == 0 {
        return Err(format!("图片尺寸不受支持：{width}x{height}"));
    }
    let mut rgba = image.into_rgba8().into_raw();
    lay_on_backdrop(&mut rgba);
    Ok(PageFrame {
        width,
        height,
        natural,
        rgba,
    })
}
