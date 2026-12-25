//! 看电子书的对照场景：读一本文字书、全屏时开着排版的单子、连着往下读一份 PDF 时开着目录。
//!
//! 文字书真的分页和画字，内容是 `tests/fixtures/tidal-post.txt` 里的几段轮着排；PDF 的页只画几条灰线。
//! 每个测试都会把场景重做一遍，分好的页和画好的画面按样子留着。

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use serde_json::json;

use super::super::image_view::{ImageViewMessage, image_message};
use super::super::read_page::{
    Layout, Listing, PageAsk, PageFrame, PaperPick, Pick, ReadMessage, Sheet, TextContents,
    TextPages, read_message,
};
use super::super::{ShellMessage, ShellViewModel};
use super::book_scenes::answer_pages;
use super::group_scenes::show_group;
use super::player_scenes::preview_scene_with;
use crate::backend::services::mutsuki_host::{
    BlockKind, TextBlock, TextBook, TextHeading, TextSection, TextSpan,
};
use crate::book_text::{self, Contents, Setting, Typeset};

const WORDS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/tidal-post.txt"
));
/// 每一章的名字和有几个字。
const CHAPTERS: [(&str, usize); 10] = [
    ("序", 1000),
    ("第一章　退潮", 2750),
    ("第二章　登记簿", 1750),
    ("第三章　灯塔", 3500),
    ("第四章　守灯的人", 2750),
    ("第五章　十一年前", 2750),
    ("第六章　回信", 2750),
    ("第七章　雾", 2750),
    ("第八章　涨潮", 3500),
    ("尾声", 1500),
];
/// PDF 的目录：名字、第几层、第几页。
const REPORT: [(&str, u8, usize); 9] = [
    ("1　概述", 1, 3),
    ("2　观测", 1, 8),
    ("2.1　水尺的布置", 2, 8),
    ("2.2　读数方法", 2, 10),
    ("2.3　潮位记录", 2, 12),
    ("2.4　灯塔的位置", 2, 13),
    ("3　船期", 1, 21),
    ("4　结论", 1, 39),
    ("附录", 1, 44),
];
const REPORT_PAGES: usize = 48;
/// PDF 一页的宽高。
const SHEET: (u32, u32) = (720, 1018);

pub(super) fn models() -> Vec<(&'static str, ShellViewModel)> {
    let full = [
        read_message(ReadMessage::Pick(Pick::Paper(PaperPick::Cream))),
        image_message(ImageViewMessage::EnterFull),
        image_message(ImageViewMessage::MenuToggled(true)),
    ];
    let outline = [
        image_message(ImageViewMessage::EnterFull),
        read_message(ReadMessage::Pick(Pick::Layout(Layout::Strip))),
        read_message(ReadMessage::Go(11)),
        read_message(ReadMessage::Outline(true)),
    ];
    vec![
        ("live-ebook", novel(Vec::new())),
        ("live-ebook-full", novel(Vec::from(full))),
        ("live-pdf", report(Vec::from(outline))),
    ]
}

/// 三部曲的第一本，翻到第三章，再依次发这几条消息。
fn novel(messages: Vec<ShellMessage>) -> ShellViewModel {
    let mut model = preview_scene_with(
        "潮汐邮局.epub",
        1_800_000,
        &[
            ("libraryKind", json!("ebook")),
            ("title", json!("潮汐邮局")),
            ("author", json!("林屿")),
            ("publisher", json!("海雾文库")),
            ("publishedAt", json!("2021-04")),
            ("language", json!("zh-CN")),
            ("wordCount", json!(124_000)),
            ("series", json!("海雾三部曲")),
            ("volumeNumber", json!(1)),
        ],
    );
    let members = [
        ("潮汐邮局.epub", 0, Some(("inProgress", 26.0))),
        ("雾中来信.epub", 0, None),
        ("守灯的人.epub", 0, None),
    ];
    show_group(&mut model, "系列", "海雾三部曲", Some("本"), &[], &members);
    if let Some(members) = &mut model.group_list.members {
        for (member, number) in members.members.iter_mut().zip(1..) {
            member.number = Some(number);
            member.unit = Some("本".into());
        }
    }
    answer_pages(&mut model);
    send(&mut model, vec![read_message(ReadMessage::Jump(3))]);
    send(&mut model, messages);
    model
}

/// 一份有目录的 PDF。
fn report(messages: Vec<ShellMessage>) -> ShellViewModel {
    let mut model = preview_scene_with(
        "灯塔观测报告.pdf",
        6_400_000,
        &[
            ("libraryKind", json!("ebook")),
            ("title", json!("灯塔观测报告")),
            ("author", json!("海雾水文站")),
            ("pageCount", json!(REPORT_PAGES)),
        ],
    );
    answer_pages(&mut model);
    send(&mut model, messages);
    model
}

fn send(model: &mut ShellViewModel, messages: Vec<ShellMessage>) {
    for message in messages {
        model.reduce(message);
        answer_pages(model);
    }
}

/// 打开一本书的答复，不是电子书时没有。
pub(super) fn opened(book: u64, path: &str, text: bool) -> Option<ReadMessage> {
    static NOVEL: LazyLock<Arc<Contents>> = LazyLock::new(|| Arc::new(written()));
    if text {
        return Some(ReadMessage::Opened {
            book,
            result: Ok(TextContents(NOVEL.clone())),
        });
    }
    path.ends_with(".pdf").then(|| ReadMessage::Listed {
        book,
        result: Ok(Listing {
            pages: vec![Some(SHEET); REPORT_PAGES],
            outline: REPORT
                .iter()
                .map(|(title, level, page)| ((*title).to_string(), *level, page - 1))
                .collect(),
            direction: None,
        }),
    })
}

fn written() -> Contents {
    let block = |kind: BlockKind, text: &str| TextBlock {
        kind,
        level: u8::from(kind == BlockKind::Heading),
        spans: vec![TextSpan {
            text: text.into(),
            ..TextSpan::default()
        }],
        ..TextBlock::default()
    };
    let sections = CHAPTERS.map(|(title, length)| {
        let mut blocks = vec![block(BlockKind::Heading, title)];
        let mut written = 0;
        let mut lines = WORDS.lines().filter(|line| !line.is_empty()).cycle();
        while written < length {
            let line = lines.next().expect("有字");
            written += line.chars().count();
            blocks.push(block(BlockKind::default(), line));
        }
        blocks
    });
    let outline = CHAPTERS.iter().enumerate();
    let outline = outline.map(|(section, (title, _))| TextHeading {
        title: (*title).into(),
        level: 1,
        section,
        block: 0,
    });
    let book = TextBook {
        sections: vec![TextSection::default(); CHAPTERS.len()],
        outline: outline.collect(),
        language: Some("zh-CN".into()),
        cover: None,
        font: None,
    };
    Contents::new(book, Vec::from(sections), None).expect("有字")
}

/// 照这个样子分好的页。
pub(super) fn set(book: u64, contents: Arc<Contents>, setting: Setting) -> ReadMessage {
    static DONE: Mutex<Vec<Arc<Typeset>>> = Mutex::new(Vec::new());
    let mut done = DONE.lock().expect("没有别的测试在里面出错");
    let found = done.iter().find(|set| set.setting == setting).cloned();
    let typeset = found.unwrap_or_else(|| {
        let typeset = Arc::new(Typeset::new(contents, setting));
        done.push(typeset.clone());
        typeset
    });
    ReadMessage::Set {
        book,
        result: Ok(TextPages(typeset)),
    }
}

/// 画好的几页，`sheet` 没有时是 PDF 的页。
pub(super) fn taken(ask: &PageAsk, path: &str, sheet: Option<&Sheet>) -> ReadMessage {
    static DONE: LazyLock<Mutex<HashMap<String, PageFrame>>> = LazyLock::new(Default::default);
    let pages = ask.pages.iter().map(|(index, size)| {
        let look = sheet.map(|sheet| (sheet.typeset.setting, sheet.paper, sheet.fold));
        let key = format!("{path} {index} {size:?} {look:?}");
        let mut done = DONE.lock().expect("没有别的测试在里面出错");
        let page = done.entry(key).or_insert_with(|| match sheet {
            Some(sheet) => written_page(sheet, *index, *size),
            None => lined_page(*index),
        });
        (*index, Ok(page.clone()))
    });
    ReadMessage::Taken {
        ask: ask.id,
        pages: pages.collect(),
    }
}

fn written_page(sheet: &Sheet, index: usize, (width, _): (f32, f32)) -> PageFrame {
    let natural = sheet.typeset.sizes()[index];
    let scale = width / natural.0 as f32;
    let look = (sheet.paper, sheet.fold);
    let page = book_text::draw(&sheet.typeset, index, look, scale, &|_, _| {
        Err("没有图".into())
    });
    let page = page.expect("画得出来");
    PageFrame {
        width: page.width,
        height: page.height,
        natural,
        rgba: page.rgba,
    }
}

/// 白纸上一条粗的标题线，下面一行行细的灰线，每一页最后一行长短不同。
fn lined_page(index: usize) -> PageFrame {
    let (width, height) = SHEET;
    let (left, right) = (80, width - 80);
    let last = left + 120 + (index as u32 * 97) % 380;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let line = (y.wrapping_sub(130)) / 27;
            let text = y >= 130 && y < height - 90 && (y - 130) % 27 < 9;
            let end = if line == 28 { last } else { right };
            let color = if (72..90).contains(&y) && (left..left + 180).contains(&x) {
                [0x1c, 0x1d, 0x21]
            } else if text && line <= 28 && (left..end).contains(&x) {
                [0xc4, 0xc8, 0xd0]
            } else {
                [0xff, 0xff, 0xff]
            };
            rgba.extend_from_slice(&color);
            rgba.push(0xff);
        }
    }
    PageFrame {
        width,
        height,
        natural: SHEET,
        rgba,
    }
}
