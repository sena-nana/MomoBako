//! 文字书的单子：右下写着「宋体，16，双页」，点开是字体、字号、行距、纸色和翻法。选了就换，单子留着。

use nana_ui::runtime::PopoverAlignment;
use nana_ui::runtime::view::{AnyView, IntoView, Signal, computed, dynamic};

use super::looks::paint;
use super::stage::StageView;
use super::text::paper_of;
use super::ways::{PaperPick, SIZES, TextWays};
use super::{Layout, Pick, ReadMessage, read_message};
use crate::book_text::{Leading, Typeface};
use crate::shell::ShellMessage;
use crate::shell::image_view::{ImageViewMessage, image_message};
use crate::shell::media_page::controls::{
    Slide, segment, segments, slide_end, slider, swatch, swatches,
};
use crate::shell::media_page::menu::{self, Drop};

/// 单子里面的宽。
const WIDTH: f32 = 236.0;

fn pick(pick: Pick) -> ShellMessage {
    read_message(ReadMessage::Pick(pick))
}

/// 按钮和单子要知道的。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TypeView {
    pub ways: TextWays,
    pub full: bool,
    /// 书里带着字体。
    pub own: bool,
}

pub(super) fn menu(stage: Signal<StageView>) -> AnyView {
    let view = move || stage.with(|stage| stage.typing);
    let words = move || {
        let ready = stage.with(|stage| stage.count > 0);
        view()
            .filter(|_| ready)
            .map(|view| view.ways.words(view.full, view.own))
            .unwrap_or_default()
    };
    let open = move || stage.with(|stage| stage.menu && stage.typing.is_some());
    // 带没带字体变了才重建，选了什么只改样子。
    let shown = computed(move || open().then(|| view().is_some_and(|view| view.own)));
    let body = dynamic(shown, move |own: &Option<bool>| match own {
        Some(own) => panel(stage, *own),
        None => ().into_any(),
    });
    menu::drop(
        Drop {
            key: "read-type",
            alignment: PopoverAlignment::Center,
            width: WIDTH,
            words: 200.0,
            gap: menu::GAP,
        },
        words,
        move || format!("怎么排，现在是{}", words()),
        open,
        body,
        |open| image_message(ImageViewMessage::MenuToggled(open)),
    )
}

fn panel(stage: Signal<StageView>, own: bool) -> AnyView {
    let ways = move || {
        stage
            .with(|stage| stage.typing.map(|view| view.ways))
            .unwrap_or_default()
    };
    let mut faces = vec![
        ("read-face-serif", "宋体", Typeface::Serif),
        ("read-face-sans", "黑体", Typeface::Sans),
    ];
    if own {
        faces.push(("read-face-own", "书里的", Typeface::Own));
    }
    let faces = faces.into_iter().map(|(key, name, face)| {
        // 没带字体时「书里的」就是宋体。
        let picked = move || {
            let now = ways().face;
            now == face || !own && now == Typeface::Own && face == Typeface::Serif
        };
        segment(key, name, picked, move || pick(Pick::Face(face)))
    });
    let leadings = [
        ("read-leading-tight", "紧", Leading::Tight),
        ("read-leading-normal", "适中", Leading::Normal),
        ("read-leading-loose", "松", Leading::Loose),
    ]
    .map(|(key, name, one)| {
        segment(
            key,
            name,
            move || ways().leading == one,
            move || pick(Pick::Leading(one)),
        )
    });
    let layouts = [
        ("read-text-double", "双页", Layout::Double),
        ("read-text-single", "单页", Layout::Single),
        ("read-text-strip", "往下读", Layout::Strip),
    ]
    .map(|(key, name, one)| {
        segment(
            key,
            name,
            move || ways().layout == one,
            move || pick(Pick::Layout(one)),
        )
    });
    let papers = [
        ("read-paper-theme", "跟主题", PaperPick::Theme),
        ("read-paper-cream", "米黄", PaperPick::Cream),
        ("read-paper-gray", "浅灰", PaperPick::Gray),
        ("read-paper-dark", "深色", PaperPick::Dark),
    ]
    .map(|(key, name, one)| {
        let halves = [false, true].map(|dark| paint(paper_of(one, dark).paper, 1.0));
        let message = move || pick(Pick::Paper(one));
        swatch(key, name, move || ways().paper == one, halves, message)
    });
    menu::sheet(
        "read-type",
        vec![
            menu::titled("字体", segments("字体", faces.collect())),
            menu::titled("字号", size(stage)),
            menu::titled("行距", segments("行距", Vec::from(leadings))),
            menu::titled("纸色", swatches(Vec::from(papers))),
            menu::titled("翻页", segments("翻页", Vec::from(layouts))),
        ],
    )
}

/// 字号：两头是小字和大字，中间一条滑杆，松手才换，免得一路重排。
fn size(stage: Signal<StageView>) -> AnyView {
    let slide = Slide {
        key: "read-size",
        label: "字号",
        least: f64::from(SIZES.0),
        most: f64::from(SIZES.1),
        step: 1.0,
        live: false,
    };
    let value = move || {
        let typing = stage.with(|stage| stage.typing);
        typing.map_or(slide.least, |view| f64::from(view.ways.size(view.full)))
    };
    let ends = [slide_end("字", 13.0), slide_end("字", 22.0)];
    slider(slide, ends, Default::default(), value, |size| {
        read_message(ReadMessage::Pick(Pick::Size(size.round() as u8)))
    })
}
