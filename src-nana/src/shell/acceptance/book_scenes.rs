//! 看书的对照场景：双页摊开时指针停在进度线上、全屏时翻页方式的单子开着、连着往下读到两卷之间。
//!
//! 取页插件的应答在这里给：一百多页一样大，画几个格子和一座灯塔，每一页的灯塔位置不同，看得出是哪一页。

use serde_json::json;

use super::super::image_view::{ImageViewMessage, image_message};
use super::super::read_page::{
    Layout, Listing, PageFrame, Pick, ReadEffect, ReadMessage, read_message,
};
use super::super::{ShellMessage, ShellViewModel};
use super::ebook_scenes;
use super::group_scenes::show_group;
use super::player_scenes::preview_scene_with;

/// 一页的宽高。
const PAGE: (u32, u32) = (400, 566);
const PAGES: usize = 186;

pub(super) fn models() -> Vec<(&'static str, ShellViewModel)> {
    let menu = [
        image_message(ImageViewMessage::EnterFull),
        image_message(ImageViewMessage::MenuToggled(true)),
    ];
    let mut end = book(vec![
        image_message(ImageViewMessage::EnterFull),
        read_message(ReadMessage::Pick(Pick::Layout(Layout::Strip))),
        read_message(ReadMessage::Go(PAGES - 1)),
    ]);
    end.read.rest_at(0.65);
    vec![
        (
            "live-manga",
            book(vec![read_message(ReadMessage::Hover(Some(61)))]),
        ),
        ("live-manga-full", book(Vec::from(menu))),
        ("live-manga-end", end),
    ]
}

/// 第二卷看到第 48 页，再依次发这几条消息。
fn book(messages: Vec<ShellMessage>) -> ShellViewModel {
    let mut model = preview_scene_with(
        "潮汐邮局 2.cbz",
        128_000_000,
        &[
            ("libraryKind", json!("manga")),
            ("title", json!("潮汐邮局")),
            ("author", json!("林屿")),
            ("publisher", json!("海雾文库")),
            ("scanlationGroup", json!("晨光汉化组")),
            ("volumeNumber", json!(2)),
            ("chapterTitle", json!("第 9 话到第 16 话")),
            ("pageCount", json!(PAGES)),
            ("readingDirection", json!("rtl")),
            ("originalTitle", json!("Tidal Post")),
        ],
    );
    let members = [
        ("潮汐邮局 1.cbz", 0, Some(("finished", 100.0))),
        ("潮汐邮局 2.cbz", 0, Some(("inProgress", 26.0))),
        ("潮汐邮局 3.cbz", 0, None),
        ("潮汐邮局 5.cbz", 0, None),
    ];
    show_group(&mut model, "漫画", "潮汐邮局", Some("卷"), &[4], &members);
    // 第二卷自己的标题，写在卷号下面。
    if let Some(members) = &mut model.group_list.members {
        members.members[1].title = "第 9 话到第 16 话".into();
    }
    answer_pages(&mut model);
    model.reduce(read_message(ReadMessage::Go(47)));
    answer_pages(&mut model);
    for message in messages {
        model.reduce(message);
        answer_pages(&mut model);
    }
    model
}

/// 答复取页和文字书插件的请求，直到没有新的。
pub(crate) fn answer_pages(model: &mut ShellViewModel) {
    for _ in 0..40 {
        let effects = model.read.take_effects();
        if effects.is_empty() {
            return;
        }
        for effect in effects {
            let message = match effect {
                ReadEffect::List {
                    book, path, text, ..
                } => ebook_scenes::opened(book, &path, text).unwrap_or(ReadMessage::Listed {
                    book,
                    result: Ok(Listing {
                        pages: vec![Some((836, 1183)); PAGES],
                        ..Listing::default()
                    }),
                }),
                ReadEffect::Set {
                    book,
                    contents,
                    setting,
                } => ebook_scenes::set(book, contents, setting),
                ReadEffect::Take {
                    ask,
                    path,
                    sheet: Some(sheet),
                    ..
                } => ebook_scenes::taken(&ask, &path, Some(&sheet)),
                ReadEffect::Take { ask, path, .. } if path.ends_with(".pdf") => {
                    ebook_scenes::taken(&ask, &path, None)
                }
                ReadEffect::Take { ask, .. } => ReadMessage::Taken {
                    ask: ask.id,
                    pages: ask
                        .pages
                        .iter()
                        .map(|(index, _)| (*index, Ok(drawn(*index))))
                        .collect(),
                },
                ReadEffect::PersistWays => continue,
            };
            model.reduce(read_message(message));
        }
    }
    eprintln!("Nana 看书场景的取页一直没停");
}

/// 一页画面：白纸，上面一格夜空和灯塔，下面两格。
fn drawn(index: usize) -> PageFrame {
    let (width, height) = PAGE;
    let tower = 90 + (index as u32 * 53) % 200;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let cells = [
                (24, 24, width - 24, 260),
                (24, 276, width / 2 - 6, height - 24),
                (width / 2 + 6, 276, width - 24, height - 24),
            ];
            let cell = cells
                .iter()
                .position(|(l, t, r, b)| (*l..*r).contains(&x) && (*t..*b).contains(&y));
            let color = match cell {
                None => [0xff, 0xff, 0xff],
                Some(at) => {
                    let (l, t, r, b) = cells[at];
                    let line = x < l + 3 || y < t + 3 || x + 3 >= r || y + 3 >= b;
                    match at {
                        _ if line => [0x1c, 0x1d, 0x22],
                        0 if x.abs_diff(tower) < 10 && y > 90 => [0xff, 0xff, 0xff],
                        0 if x.abs_diff(tower) < 14 && y > 74 && y <= 90 => [0x1c, 0x1d, 0x22],
                        0 if y > 190 => [0x8f, 0x93, 0x9c],
                        0 => [0x3a, 0x3c, 0x46],
                        1 => [0xe0, 0xe2, 0xe7],
                        _ => [0xc6, 0xc9, 0xd1],
                    }
                }
            };
            rgba.extend_from_slice(&color);
            rgba.push(0xff);
        }
    }
    PageFrame {
        width,
        height,
        natural: (836, 1183),
        rgba,
    }
}
