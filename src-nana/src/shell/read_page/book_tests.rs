//! 看电子书：跳到一章、换字号停在原处、排版的单子、目录，以及记到第几段。

use super::outline::{Mark, current};
use super::place::{open, record};
use super::tests::{found, mounted, place, recorded_request, scene, send, settle, text};
use super::{Layout, PaperPick, Pick, ReadEffect, ReadMessage, STAGE, Start, read_message};
use crate::book_text::{Leading, Place};
use crate::shell::image_view::{ImageViewMessage, image_message};

/// 名字、读了多少、这一章还剩几页；舞台下面列着各章，右边列着同系列的几本。
#[test]
fn a_book_shows_its_chapters_and_its_series() {
    let mut harness = mounted("live-ebook");
    let outline = harness.model.read.outline();
    assert_eq!(outline.len(), 10);
    assert_eq!(harness.model.read.chapter(), "第三章　灯塔");
    let clock = harness.model.read.read_percent();
    assert_eq!(text(&harness, "watch-title"), "潮汐邮局");
    let line = text(&harness, "watch-line");
    assert!(
        line.starts_with(&format!("读了 {clock}%，这一章还剩 ")),
        "{line}"
    );
    assert!(
        harness
            .find(&format!("目录，现在是第三章　灯塔，全书 {clock}%"))
            .is_some()
    );
    assert!(found(&harness, "read-all-chapters").is_none() || harness.find("全部 0 章").is_none());
    let stage = place(&harness, STAGE);
    let first = place(&harness, "read-chapter-0");
    let last = place(&harness, "read-chapter-9");
    assert!(first.y > stage.y + stage.height, "章节在画面下面");
    assert!(last.x > first.x, "一栏一栏往下排");
    assert_eq!(place(&harness, "read-chapter-4").y, first.y);
    assert_eq!(place(&harness, "read-chapter-8").y, first.y);
    let series = place(&harness, "read-series");
    assert!(series.x > stage.x + stage.width, "同系列的在右栏");
    let chapter = place(&harness, "read-chapter-6");
    let messages = harness.click_messages(chapter.x + 20.0, chapter.y + 10.0);
    harness.settle(messages);
    settle(&mut harness);
    assert_eq!(harness.model.read.chapter(), "第六章　回信");
}

/// 换了字号、行距、翻法或窗口大小，页数变了，还停在原来那一段。
#[test]
fn changing_the_type_keeps_the_place() {
    let mut harness = mounted("live-ebook");
    send(&mut harness, ReadMessage::Step(1));
    send(&mut harness, ReadMessage::Step(1));
    let kept = harness.model.read.place.expect("记着位置");
    let pages = harness.model.read.sizes().len();
    for pick in [
        Pick::Size(24),
        Pick::Leading(Leading::Loose),
        Pick::Layout(Layout::Single),
        Pick::Layout(Layout::Strip),
        Pick::Layout(Layout::Double),
        Pick::Leading(Leading::Normal),
        Pick::Size(16),
    ] {
        send(&mut harness, ReadMessage::Pick(pick));
        let state = &harness.model.read;
        assert_eq!(state.place, Some(kept), "{pick:?}");
        let (first, last) = state.showing();
        let page = state
            .book()
            .and_then(|book| book.typeset())
            .expect("排好了")
            .find(kept)
            .0;
        assert!(
            (first..=last).contains(&page),
            "{pick:?} {page} {first} {last}"
        );
    }
    assert_eq!(harness.model.read.sizes().len(), pages);
    harness.apply(image_message(ImageViewMessage::EnterFull));
    settle(&mut harness);
    assert_ne!(harness.model.read.sizes().len(), pages, "全屏有自己的字号");
    assert_eq!(harness.model.read.place, Some(kept));
}

/// 单子里没带字体时没有「书里的」；选纸色只重画，不重新分页；纸「跟主题」时跟着深浅换。
#[test]
fn the_type_menu_changes_paper_without_setting_again() {
    let mut harness = mounted("live-ebook-full");
    assert!(found(&harness, "read-face-serif").is_some());
    assert!(found(&harness, "read-face-own").is_none());
    harness.finish_motion();
    let disc = place(&harness, "read-paper-gray");
    let messages = harness.click_messages(disc.x + disc.width / 2.0, disc.y + disc.height / 2.0);
    harness.settle(messages);
    let sheets = harness.model.read.take_effects();
    assert!(
        !sheets
            .iter()
            .any(|one| matches!(one, ReadEffect::Set { .. }))
    );
    let taken = sheets
        .iter()
        .any(|one| matches!(one, ReadEffect::Take { sheet: Some(_), .. }));
    assert!(taken, "换了纸要重画");
    assert_eq!(harness.model.read.ways.text.paper, PaperPick::Gray);
    let mut model = scene("live-ebook");
    let light = model.read.paper();
    model.reduce(read_message(ReadMessage::Dark(true)));
    assert_ne!(model.read.paper(), light);
}

/// 目录从左下那行字打开，点一条就过去并收起；和翻页方式的单子不会同时开着。
#[test]
fn the_outline_jumps_to_a_page() {
    let mut harness = mounted("live-pdf");
    assert_eq!(harness.model.read.showing(), (11, 11));
    // 单子弹出的动画走完，行才在排版说的位置上。
    harness.finish_motion();
    let entry = place(&harness, "read-mark-6");
    let messages = harness.click_messages(entry.x + 30.0, entry.y + 10.0);
    harness.settle(messages);
    settle(&mut harness);
    assert_eq!(harness.model.read.showing().0, 20);
    assert!(!harness.model.read.outline_open);
    assert!(!harness.model.image_view.menu_open());
    send(&mut harness, ReadMessage::Outline(true));
    harness.apply(image_message(ImageViewMessage::MenuToggled(true)));
    settle(&mut harness);
    assert!(!harness.model.read.outline_open);
    assert!(harness.model.image_view.menu_open());
}

/// 文字书记第几节第几段，百分比照字数算；再打开时停回那一段。
#[test]
fn a_text_book_keeps_its_place_by_paragraph() {
    let mut model = scene("live-ebook");
    model.acceptance_scene = false;
    recorded_request(&mut model);
    model.reduce(read_message(ReadMessage::Step(1)));
    let request = recorded_request(&mut model).expect("翻页就记");
    let label = request.position_label.expect("记着位置");
    assert_eq!(Place::parse(&label), model.read.place);
    let percent = f64::from(model.read.read_percent());
    assert!(
        (request.percent - percent).abs() < 1.0,
        "{} {percent}",
        request.percent
    );
    let page = model.read.page;
    record(&mut model, 0, true);
    open(&mut model);
    assert_eq!(model.read.page, page);
}

/// 画面又矮又宽时一页的宽超过高，双页还是双页。
#[test]
fn a_wide_page_of_text_still_pairs() {
    let mut harness = mounted("live-ebook");
    harness.model.read.stages[0] = Some((1000.0, 400.0));
    settle(&mut harness);
    let state = &mut harness.model.read;
    let pages = state.sizes().len();
    let book = &mut state.books[0];
    book.pages = Some(Ok(vec![Some((500, 400)); pages]));
    let (first, last) = state.showing();
    assert_eq!(last, first + 1);
}

/// 往下读：慢慢滚也记得到位置；重新打开停回那一行，不是那一页的顶上。
#[test]
fn the_strip_returns_to_the_same_line() {
    let mut harness = mounted("live-ebook-full");
    send(&mut harness, ReadMessage::Pick(Pick::Layout(Layout::Strip)));
    let start = harness.model.read.place;
    for _ in 0..300 {
        harness.wheel(720.0, 300.0, -0.8);
        harness.frame();
        harness.follow_book();
    }
    settle(&mut harness);
    let state = &mut harness.model.read;
    let kept = state.place.expect("记着位置");
    assert_ne!(Some(kept), start, "一帧不到一个点也算滚过");
    let spot = state.spot;
    assert!(spot.within > 0.0);
    state.start = Some(Start::Place(kept));
    state.laid = None;
    state.spot = Default::default();
    state.page = 0;
    harness.apply(read_message(ReadMessage::Dark(true)));
    settle(&mut harness);
    let state = &harness.model.read;
    assert_eq!(state.place, Some(kept));
    assert_eq!(state.spot.row, spot.row);
    assert!((state.spot.within - spot.within).abs() < 0.05);
}

/// 换到下一本时视口顶上还是前一本：记的是这一本的开头，不是前一本里的位置。
#[test]
fn the_next_book_starts_from_its_own_beginning() {
    let mut model = scene("live-ebook");
    let state = &mut model.read;
    state.way.layout = Layout::Strip;
    let before = state.books[0].clone();
    state.books.insert(0, before);
    state.at = 1;
    state.spot = super::scroll::spot_of(state, 0);
    state.spot.row -= 1;
    state.place = Some(Place {
        section: 30,
        block: 110,
        char: 0,
    });
    state.note_place();
    let first = state.place.expect("记着位置");
    assert_eq!((first.section, first.block), (0, 0));
}

/// 目录末尾有一条指着书的开头时，现在这一章还是离得最近的那一条。
#[test]
fn the_current_chapter_is_the_nearest_one() {
    let mark = |page: usize| Mark {
        title: page.to_string(),
        level: 1,
        page,
        place: None,
        percent: 0,
    };
    let marks = [mark(3), mark(9), mark(9), mark(20), mark(0)];
    assert_eq!(current(&marks, 12), Some(2));
    assert_eq!(current(&marks, 1), Some(4));
    assert_eq!(current(&marks[..4], 1), None);
}
