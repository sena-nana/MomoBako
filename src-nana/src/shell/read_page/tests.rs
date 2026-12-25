//! 书的预览页：摊开的两页、翻页和换卷、进度线上的小图、连着往下读，以及全屏。

use super::pages::pieces;
use super::place::{open, record};
use super::ways::Direction;
use super::{Layout, Pick, ReadEffect, ReadMessage, SURFACE, read_message, shown, turning};
use crate::shell::acceptance::answer_pages;
use crate::shell::continue_list::ProgressEffect;
use crate::shell::image_view::{ImageViewMessage, image_message, tick};
use crate::shell::view_harness::ShellHarness;
use crate::shell::{ShellMessage, ShellViewModel, acceptance_gap_models};

pub(super) fn scene(name: &str) -> ShellViewModel {
    let mut model = acceptance_gap_models()
        .into_iter()
        .find(|(scene, _)| *scene == name)
        .unwrap_or_else(|| panic!("没有场景 {name}"))
        .1;
    model.reduce(read_message(ReadMessage::Hover(None)));
    model
}

pub(super) fn mounted(name: &str) -> ShellHarness {
    let mut harness = ShellHarness::mount_at(scene(name), 1440.0, 900.0);
    settle(&mut harness);
    harness
}

/// 和 [`settle`] 一样，只是不答复取页：场景的画面都一样大，会把测试定的宽高改掉。
fn still(harness: &mut ShellHarness) {
    for _ in 0..4 {
        let messages = harness.take_messages();
        harness.settle(messages);
        harness.model.read.take_effects();
        harness.frame();
        harness.follow_book();
    }
}

/// 归约视图报来的尺寸，答复取页，再画两帧：像产品里那样滚到位、读回滚到哪。
pub(super) fn settle(harness: &mut ShellHarness) {
    for _ in 0..4 {
        let messages = harness.take_messages();
        harness.settle(messages);
        answer_pages(&mut harness.model);
        harness.frame();
        harness.follow_book();
    }
    answer_pages(&mut harness.model);
    harness.frame();
}

/// 看得见的那一份里键为 `key` 的节点：全屏时页面那一份还在底下，要的是浮层里的。
pub(super) fn found(harness: &ShellHarness, key: &str) -> Option<nana_ui::runtime::StableNodeId> {
    let context = harness.document().context();
    let full = harness.model.image_view.is_full();
    let world = context.world();
    let order = world.document_order(harness.document().document());
    order.into_iter().find(|id| {
        context.assembly_path(*id).is_some_and(|path| {
            path.rsplit('/').next() == Some(key) && path.starts_with("primary-route") != full
        })
    })
}

pub(super) fn place(harness: &ShellHarness, key: &str) -> nana_ui::runtime::LayoutBox {
    let id = found(harness, key).unwrap_or_else(|| panic!("没有 {key}"));
    let world = harness.document().context().world();
    let mut place = world.layout_box(id).expect("排版");
    place.y -= scrolled(harness, id);
    place
}

/// 连着往下读的那一列里的，排版的位置是没滚过的，减去滚过多少才是看见的位置。
fn scrolled(harness: &ShellHarness, id: nana_ui::runtime::StableNodeId) -> f32 {
    let context = harness.document().context();
    let path = context.assembly_path(id).unwrap_or_default();
    let mut keys = super::scroll::KEYS.iter();
    let Some(key) = keys.find(|key| path.contains(&format!("{key}/"))) else {
        return 0.0;
    };
    let strip = found(harness, key).expect("滚动区");
    context.world().scroll_offset(strip).unwrap_or_default().y
}

pub(super) fn text(harness: &ShellHarness, key: &str) -> String {
    let id = found(harness, key).unwrap_or_else(|| panic!("没有 {key}"));
    let world = harness.document().context().world();
    world.text(id).unwrap_or_default().to_string()
}

pub(super) fn send(harness: &mut ShellHarness, message: ReadMessage) {
    harness.apply(read_message(message));
    settle(harness);
}

/// 点画面的左边或右边。
fn click_side(harness: &mut ShellHarness, left: bool) {
    let surface = place(harness, SURFACE);
    let part = if left { 0.25 } else { 0.75 };
    let (x, y) = (
        surface.x + surface.width * part,
        surface.y + surface.height * 0.4,
    );
    let messages = harness.click_messages(x, y);
    harness.settle(messages);
    settle(harness);
}

/// 眼前的页，从左到右：第几页和它的位置。
fn leaves(harness: &ShellHarness) -> Vec<(usize, nana_ui::runtime::LayoutBox)> {
    let context = harness.document().context();
    let world = context.world();
    let mut found = world
        .document_order(harness.document().document())
        .into_iter()
        .filter_map(|id| {
            let path = context.assembly_path(id)?;
            if path.starts_with("primary-route") == harness.model.image_view.is_full() {
                return None;
            }
            let key = path.rsplit('/').next()?.strip_prefix("book-page:")?;
            let index = key.rsplit(':').next()?.parse().ok()?;
            let mut place = world.layout_box(id)?;
            place.y -= scrolled(harness, id);
            Some((index, place))
        })
        .collect::<Vec<_>>();
    found.sort_by(|left, right| left.1.x.total_cmp(&right.1.x));
    found
}

/// 两页在中缝贴着、整体居中，从右往左读时先看的在右边；下面写第几卷。
#[test]
fn two_pages_meet_in_the_middle() {
    let harness = mounted("live-manga");
    let stage = place(&harness, super::STAGE);
    let pages = leaves(&harness);
    assert_eq!(
        pages.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
        [48, 47]
    );
    let (left, right) = (pages[0].1, pages[1].1);
    let middle = stage.x + stage.width / 2.0;
    assert!(
        (left.x + left.width - middle).abs() < 1.0,
        "{left:?} {middle}"
    );
    assert!((right.x - middle).abs() < 1.0);
    assert!((left.height - stage.height).abs() < 1.0, "占满画面的高");
    assert_eq!(text(&harness, "watch-clock"), "第 48、49 页，共 186 页");
    assert_eq!(text(&harness, "watch-title"), "第 2 卷");
    assert_eq!(
        text(&harness, "watch-line"),
        "第 9 话到第 16 话，第 1 卷已读完"
    );
}

/// 从右往左读：点左边往后翻，点右边往前翻；左右方向键一样。换成从左往右就反过来。
#[test]
fn the_sides_follow_the_reading_direction() {
    let mut harness = mounted("live-manga");
    click_side(&mut harness, true);
    assert_eq!(harness.model.read.showing(), (49, 50));
    click_side(&mut harness, false);
    assert_eq!(harness.model.read.showing(), (47, 48));
    harness.shortcut("ArrowLeft", nana_ui::InputModifiers::default());
    assert_eq!(harness.model.read.showing(), (49, 50));
    send(
        &mut harness,
        ReadMessage::Pick(Pick::Direction(Direction::Ltr)),
    );
    let order = leaves(&harness)
        .iter()
        .map(|(index, _)| *index)
        .collect::<Vec<_>>();
    assert_eq!(order, [49, 50]);
    harness.shortcut("ArrowRight", nana_ui::InputModifiers::default());
    assert_eq!(harness.model.read.showing(), (51, 52));
}

/// 一页一页看和第一页单独放。
#[test]
fn pages_pair_up_after_the_cover() {
    let mut harness = mounted("live-manga");
    send(&mut harness, ReadMessage::Go(0));
    assert_eq!(harness.model.read.showing(), (0, 0));
    send(&mut harness, ReadMessage::Pick(Pick::CoverAlone));
    assert_eq!(harness.model.read.showing(), (0, 1));
    send(
        &mut harness,
        ReadMessage::Pick(Pick::Layout(Layout::Single)),
    );
    send(&mut harness, ReadMessage::Step(1));
    assert_eq!(harness.model.read.showing(), (1, 1));
    assert_eq!(text(&harness, "watch-clock"), "第 2 页，共 186 页");
}

/// 翻过最后一页换到下一卷的第一页，往回翻停在上一卷的最后一页；全屏一直留着。
#[test]
fn turning_past_the_end_opens_the_next_volume() {
    let mut harness = mounted("live-manga");
    harness.apply(image_message(ImageViewMessage::EnterFull));
    settle(&mut harness);
    send(&mut harness, ReadMessage::Go(185));
    send(&mut harness, ReadMessage::Step(1));
    assert_eq!(harness.model.inspect.open_path(), Some("潮汐邮局 3.cbz"));
    assert!(harness.model.image_view.is_full());
    assert!(shown(&harness.model));
}

/// 指针停在进度线上：小图卡写第几页，从右往左读时线右头是第一页；卡在线的上面，不出画面。
#[test]
fn hovering_the_line_shows_that_page() {
    let mut harness = mounted("live-manga");
    let line = place(&harness, "read-line");
    let none = nana_ui::InputModifiers::default();
    let y = line.y + line.height / 2.0;
    harness.pointer(
        nana_ui::PointerPhase::Move,
        line.x + line.width - 1.0,
        y,
        none,
    );
    settle(&mut harness);
    assert_eq!(harness.model.read.hover, Some(0));
    assert_eq!(text(&harness, "read-card-words"), "第 1 页");
    let (card, stage) = (place(&harness, "read-card"), place(&harness, super::STAGE));
    assert!(card.y + card.height <= y, "{card:?} {line:?}");
    assert!(card.x + card.width <= stage.x + stage.width);
    harness.pointer(nana_ui::PointerPhase::Move, line.x, 5.0, none);
    settle(&mut harness);
    assert_eq!(harness.model.read.hover, None);
}

/// 点进度线翻到那一页。
#[test]
fn clicking_the_line_goes_to_that_page() {
    let mut harness = mounted("live-manga");
    let line = place(&harness, "read-line");
    let messages = harness.click_messages(line.x + 1.0, line.y + line.height / 2.0);
    harness.settle(messages);
    assert_eq!(harness.model.read.showing().1, 185, "线的左头是最后一页");
}

/// 连着往下读：滚到位，两卷之间有一条；再往下滚就换到下一卷，画面不动，往回也一样。
#[test]
fn the_strip_runs_into_the_next_volume() {
    let mut harness = mounted("live-manga-end");
    let between = place(&harness, "read-next");
    assert!(between.y > 0.0 && between.y < 900.0, "{between:?}");
    assert_eq!(text(&harness, "read-done"), "第 2 卷读完了");
    assert_eq!(text(&harness, "read-next"), "往下是第 3 卷");
    let last = leaves(&harness);
    assert!(
        last.iter()
            .any(|(index, page)| *index == 185 && page.width == 720.0)
    );
    harness.wheel(720.0, 300.0, -400.0);
    harness.frame();
    let before = place(&harness, "read-next").y;
    settle(&mut harness);
    assert_eq!(harness.model.inspect.open_path(), Some("潮汐邮局 3.cbz"));
    assert!(harness.model.image_view.is_full());
    assert_eq!(place(&harness, "read-next").y, before, "换过去时画面不动");
    harness.wheel(720.0, 300.0, 600.0);
    settle(&mut harness);
    assert_eq!(harness.model.inspect.open_path(), Some("潮汐邮局 2.cbz"));
}

/// 进出全屏停在同一页同一处。
#[test]
fn the_strip_keeps_its_place_in_full_screen() {
    let mut harness = mounted("live-manga");
    send(&mut harness, ReadMessage::Pick(Pick::Layout(Layout::Strip)));
    assert_eq!(harness.model.read.page, 47);
    harness.apply(image_message(ImageViewMessage::EnterFull));
    settle(&mut harness);
    assert_eq!(harness.model.read.page, 47);
    let top = leaves_at_top(&harness);
    assert_eq!(top, Some(47));
}

/// 视口顶上那一页。
fn leaves_at_top(harness: &ShellHarness) -> Option<usize> {
    let stage = place(harness, super::STAGE);
    leaves(harness)
        .into_iter()
        .find(|(_, page)| page.y <= stage.y + 1.0 && page.y + page.height > stage.y + 1.0)
        .map(|(index, _)| index)
}

/// 停两秒控制隐去；翻页方式的单子开着时留着。
#[test]
fn the_controls_hide_while_reading() {
    let mut harness = mounted("live-manga");
    assert!(turning(&harness.model));
    assert!(tick(&mut harness.model, 2_500));
    assert!(!harness.model.image_view.controls_shown());
    let mut open = mounted("live-manga-full");
    assert!(!tick(&mut open.model, 5_000));
    assert!(open.find("连着往下读").is_some());
}

/// 列不出页时把原因写在画面上，能重试，不能进全屏。
#[test]
fn a_book_that_cannot_be_opened_says_why() {
    let mut model = scene("live-manga");
    let book = model.read.book().expect("开着的书").serial;
    model.reduce(read_message(ReadMessage::Listed {
        book,
        result: Err("压缩包坏了".into()),
    }));
    let mut harness = ShellHarness::mount_at(model, 1440.0, 900.0);
    assert!(harness.find("压缩包坏了").is_some());
    assert!(!super::can_full(&harness.model));
    harness.model.read.take_effects();
    harness.apply(read_message(ReadMessage::Retry));
    let asked = harness.model.read.take_effects();
    assert!(matches!(
        asked.as_slice(),
        [ReadEffect::List { retry: true, .. }]
    ));
}

/// 记到第几页；没到最后一页不算读完，到了才算。再打开时从记下的那一页接着看。
#[test]
fn progress_is_kept_by_page() {
    let mut model = scene("live-manga");
    model.acceptance_scene = false;
    recorded_request(&mut model);
    model.reduce(read_message(ReadMessage::Go(183)));
    let request = recorded_request(&mut model).expect("翻页就记");
    assert_eq!(request.position_label.as_deref(), Some("第 184 页"));
    assert!(request.percent < 95.0 && !request.finished);
    let id = request.asset_id.clone();
    assert!(!id.is_empty());
    record(&mut model, 0, true);
    open(&mut model);
    assert_eq!(model.read.page, 183, "没换书就不动");
}

/// 滚轮在全屏时翻页，页面上归整页滚动。
#[test]
fn the_wheel_turns_pages_only_in_full_screen() {
    let mut harness = mounted("live-manga");
    let stage = place(&harness, SURFACE);
    let at = (stage.x + 200.0, stage.y + 200.0);
    harness.wheel(at.0, at.1, -120.0);
    settle(&mut harness);
    assert_eq!(harness.model.read.page, 47);
    harness.apply(image_message(ImageViewMessage::EnterFull));
    settle(&mut harness);
    harness.wheel(at.0, at.1, -120.0);
    settle(&mut harness);
    assert_eq!(harness.model.read.page, 49);
    click_side(&mut harness, true);
    assert_eq!(harness.model.read.page, 51, "全屏时点左边一样翻");
}

/// 别的消息不碰翻页方式的文件。
#[test]
fn choosing_a_way_is_remembered() {
    let mut model = scene("live-manga");
    model.read.take_effects();
    model.reduce(ShellMessage::Read(ReadMessage::Pick(Pick::Layout(
        Layout::Single,
    ))));
    let asked = model.read.take_effects();
    assert!(asked.contains(&ReadEffect::PersistWays));
}

/// 记下的最后一条进度。
pub(super) fn recorded_request(
    model: &mut ShellViewModel,
) -> Option<crate::backend::services::repository::ProgressRecordRequest> {
    let effects = model.continues.take_effects().into_iter();
    effects.fold(None, |_, effect| match effect {
        ProgressEffect::Record(request) => Some(request),
        _ => None,
    })
}

/// 记下的进度，只要最后一条。
fn recorded(model: &mut ShellViewModel) -> Option<(f64, bool)> {
    let effects = model.continues.take_effects().into_iter();
    effects.fold(None, |last, effect| match effect {
        ProgressEffect::Record(request) => Some((request.percent, request.finished)),
        _ => last,
    })
}

/// 双页时点过进度线再按方向键：往回翻到前一开，不会停在这一开里。
#[test]
fn keys_on_the_line_turn_back_a_whole_spread() {
    let mut harness = mounted("live-manga");
    let line = place(&harness, "read-line");
    let messages = harness.click_messages(line.x + line.width * 0.5, line.y + line.height / 2.0);
    harness.settle(messages);
    settle(&mut harness);
    let (first, last) = harness.model.read.showing();
    assert_eq!(last, first + 1);
    // 从右往左读，右边是前一开。
    for turned in 1..=3 {
        harness.shortcut("ArrowRight", nana_ui::InputModifiers::default());
        settle(&mut harness);
        assert_eq!(harness.model.read.showing().0, first - 2 * turned);
    }
    harness.shortcut("ArrowLeft", nana_ui::InputModifiers::default());
    settle(&mut harness);
    assert_eq!(harness.model.read.showing().0, first - 4);
}

/// 连着往下读：很长的最后一页露出开头不算读完，滚到它的底边才算。
#[test]
fn a_long_last_page_is_read_only_at_its_end() {
    let mut model = scene("live-manga-end");
    let state = &mut model.read;
    state.books.truncate(1);
    let sizes = vec![Some((800, 1200)), Some((800, 10_000))];
    state.books[0].pages = Some(Ok(sizes));
    state.page = 0;
    model.reduce(read_message(ReadMessage::Go(1)));
    model.acceptance_scene = false;
    recorded(&mut model);
    let mut harness = ShellHarness::mount_at(model, 1440.0, 900.0);
    still(&mut harness);
    harness.wheel(720.0, 300.0, -600.0);
    still(&mut harness);
    assert_eq!(harness.model.read.page, 1);
    let finished = recorded(&mut harness.model).is_some_and(|(_, finished)| finished);
    assert!(!finished, "才看了开头");
    for _ in 0..20 {
        harness.wheel(720.0, 300.0, -1000.0);
        still(&mut harness);
    }
    let finished = recorded(&mut harness.model).is_some_and(|(_, finished)| finished);
    assert!(finished, "滚到了底边");
}

/// 点重试时，这本书没取成的页都再取一次，并且叫后端忘掉以前的失败；手上有小图的重取失败时接着用小图。
#[test]
fn a_failed_page_is_taken_again() {
    let mut model = scene("live-manga");
    let serial = model.read.book().expect("开着的书").serial;
    let slot = super::pages::slot(serial, 47);
    model.read.shelf.fail(slot, "写不出来".into());
    model.read.take_effects();
    model.reduce(read_message(ReadMessage::Retry));
    let asked = model.read.take_effects();
    let [ReadEffect::Take { ask, .. }] = asked.as_slice() else {
        panic!("{asked:?}");
    };
    assert!(ask.retry && ask.pages[0].0 == 47);
    let id = ask.id;
    model.reduce(read_message(ReadMessage::Taken {
        ask: id,
        pages: vec![(47, Err("还是写不出来".into()))],
    }));
    assert!(matches!(
        model.read.shelf.face(slot),
        super::pages::Face::Failed(_)
    ));
}

/// 进全屏要更大的图没取成，手上的小图接着用。
#[test]
fn a_page_in_hand_survives_a_failed_retake() {
    let mut model = scene("live-manga");
    let serial = model.read.book().expect("开着的书").serial;
    let slot = super::pages::slot(serial, 47);
    let shown = model.read.shelf.face(slot);
    assert!(matches!(shown, super::pages::Face::Pixels(_)));
    super::pages::expect(&mut model.read, 900, slot);
    super::pages::taken(&mut model.read, 900, vec![(47, Err("解不开".into()))]);
    assert!(model.read.shelf.face(slot) == shown);
}

/// 下一卷打不开时，两卷之间那一条写上原因。
#[test]
fn a_next_volume_that_fails_says_why() {
    let mut model = scene("live-manga-end");
    let next = model.read.books[1].serial;
    model.reduce(read_message(ReadMessage::Listed {
        book: next,
        result: Err("需要密码".into()),
    }));
    let harness = {
        let mut harness = ShellHarness::mount_at(model, 1440.0, 900.0);
        settle(&mut harness);
        harness
    };
    assert_eq!(text(&harness, "read-next"), "第 3 卷打不开");
    assert_eq!(text(&harness, "read-next-reason"), "需要密码");
}

/// 一般的页是一整张；超过纹理上限的切开，每段多带一行，合起来正好是整张。
#[test]
fn a_very_tall_page_is_cut_into_pieces() {
    assert_eq!(pieces(1183).collect::<Vec<_>>(), [(0, 1183)]);
    let cut = pieces(20_250).collect::<Vec<_>>();
    assert_eq!(cut, [(0, 8192), (8191, 8192), (16_382, 3868)]);
    assert_eq!(pieces(8192).collect::<Vec<_>>(), [(0, 8192), (8191, 1)]);
}

/// 窗口窄、画面矮时小图缩小，卡的顶不出画面。
#[test]
fn the_card_stays_inside_a_short_stage() {
    let mut harness = ShellHarness::mount_at(scene("live-manga"), 960.0, 700.0);
    settle(&mut harness);
    send(&mut harness, ReadMessage::Hover(Some(61)));
    let (card, stage) = (place(&harness, "read-card"), place(&harness, super::STAGE));
    assert!(stage.height < 260.0, "{stage:?}");
    assert!(card.y >= stage.y, "{card:?} {stage:?}");
}
