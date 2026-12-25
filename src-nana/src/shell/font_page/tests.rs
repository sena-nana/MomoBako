//! 字体页的状态和点得到的操作：换字重、改样张、开关字表、在字表里找字、全屏的单子，以及一族分在几个文件里。

use super::ways::SIZES;
use super::{FontEffect, FontMessage, PaperPick, SAMPLE, font_message};
use crate::shell::acceptance::{answer_fonts, family_scene};
use crate::shell::image_view::{ImageViewMessage, image_message};
use crate::shell::inspect::search::finder::FinderMessage;
use crate::shell::view_harness::ShellHarness;
use crate::shell::{ShellMessage, ShellViewModel, acceptance_gap_models};

fn scene(name: &str) -> ShellViewModel {
    let scenes = acceptance_gap_models();
    let found = scenes.into_iter().find(|(scene, _)| *scene == name);
    found.unwrap_or_else(|| panic!("没有场景 {name}")).1
}

fn mounted(name: &str) -> ShellHarness {
    let mut harness = ShellHarness::mount_at(scene(name), 1440.0, 900.0);
    settle(&mut harness);
    harness
}

fn settle(harness: &mut ShellHarness) {
    for _ in 0..3 {
        let messages = harness.take_messages();
        harness.settle(messages);
        answer_fonts(&mut harness.model);
        harness.frame();
    }
}

fn click(harness: &mut ShellHarness, name: &str) {
    let node = harness
        .find(name)
        .unwrap_or_else(|| panic!("找不到 {name}"));
    let bounds = harness.document().context().world().layout_box(node);
    let bounds = bounds.expect("排过版");
    let (x, y) = (
        bounds.x + bounds.width / 2.0,
        bounds.y + bounds.height / 2.0,
    );
    let messages = harness.click_messages(x, y);
    harness.settle(messages);
    settle(harness);
}

/// 点一档字重，样张换成那一档；再点「收了多少个字」换成字表，点一个字右边写着它，Esc 先关字表。
#[test]
fn a_weight_and_a_glyph_can_be_picked() {
    let mut harness = mounted("live-font");
    assert_eq!(harness.model.fonts.words, SAMPLE);
    click(&mut harness, "粗 700");
    assert_eq!(harness.model.fonts.face().expect("打开了").1, 700.0);
    click(&mut harness, "21,284 个字");
    assert!(super::table_open(&harness.model));
    assert!(harness.find("样张，可以改").is_none());
    harness.apply(font_message(FontMessage::Set("汉字".into())));
    settle(&mut harness);
    click(&mut harness, "万，U+4E07");
    let table = harness.model.fonts.table.as_ref().expect("开着");
    assert_eq!(table.at, Some('万'));
    assert!(harness.find("复制这个字").is_some());
    assert!(harness.press_escape());
    settle(&mut harness);
    assert!(harness.find("样张，可以改").is_some());
}

/// 样张输入框排字和画字用同一个字号，铺满撑高它的那一段。
#[test]
fn the_sample_is_drawn_at_its_size() {
    let mut harness = mounted("live-font");
    harness.apply(font_message(FontMessage::Size(64)));
    settle(&mut harness);
    let node = harness.find("样张，可以改").expect("样张");
    let world = harness.document().context().world();
    let style = world.computed_style(node).expect("有样式");
    assert_eq!(style.inherited.font_size, 64.0);
    assert_eq!(world.node_theme(node).typography().body, 64.0);
    // 只换字重、行距时也要落到输入框上。
    let before = style.inherited.line_height;
    harness.apply(font_message(FontMessage::Leading(
        crate::book_text::Leading::Loose,
    )));
    settle(&mut harness);
    let world = harness.document().context().world();
    let style = world.computed_style(node).expect("有样式");
    assert_eq!(style.inherited.font_size, 64.0);
    assert_ne!(style.inherited.line_height, before);
    harness.apply(font_message(FontMessage::Size(9_999)));
    assert_eq!(harness.model.fonts.ways.sizes[0], SIZES.1);
}

/// 开着字表时搜索框在这一款里找字；没有收的字说出来，展开筛选先关上字表。
#[test]
fn the_finder_looks_inside_the_font() {
    let mut model = scene("live-font");
    model.reduce(font_message(FontMessage::Table(true)));
    assert!(!super::found(
        &mut model,
        &FinderMessage::SetText("U+4E08 潮😀".into())
    ));
    super::settle(&mut model);
    let table = model.fonts.table.as_ref().expect("开着");
    assert_eq!(*table.glyphs, vec!['丈', '潮']);
    assert_eq!(table.lacks, ['😀']);
    assert!(super::found(&mut model, &FinderMessage::OpenMore));
    assert!(!super::table_open(&model));
}

/// 写过的样张换一款字还在，删空离开后回到默认的一句。
#[test]
fn the_words_are_remembered() {
    let mut model = scene("live-font");
    model.fonts.take_effects();
    model.reduce(font_message(FontMessage::Write("潮水".into())));
    assert!(model.fonts.take_effects().is_empty(), "写着的时候不存");
    model.reduce(font_message(FontMessage::Written));
    assert_eq!(model.fonts.take_effects(), [FontEffect::PersistWays]);
    model.reduce(font_message(FontMessage::Write("  ".into())));
    model.reduce(font_message(FontMessage::Written));
    assert_eq!(model.fonts.words, SAMPLE);
}

/// 全屏的单子选了就换，单子留着；页面上的字号不跟着变。
#[test]
fn the_full_sheet_changes_the_page() {
    let mut harness = mounted("live-font-full");
    click(&mut harness, "竖排");
    click(&mut harness, "深色");
    assert!(harness.model.image_view.menu_open());
    let ways = &harness.model.fonts.ways;
    assert!(ways.upright);
    assert_eq!(ways.paper, PaperPick::Dark);
    let size = ways.sizes[0];
    harness.apply(font_message(FontMessage::Size(200)));
    assert_eq!(harness.model.fonts.ways.sizes, [size, 200]);
    harness.apply(image_message(ImageViewMessage::LeaveFull));
    settle(&mut harness);
    assert!(harness.find("样张，可以改").is_some());
}

/// 打不开时写明原因，能重试；过期的结果不收。
#[test]
fn a_font_that_fails_says_why() {
    let mut model = scene("live-font");
    let path = model.fonts.path.clone();
    model.fonts.files.clear();
    super::settle(&mut model);
    let ask = asked(&mut model).pop().expect("重新打开").0;
    let refused = |ask| {
        font_message(FontMessage::Opened {
            ask,
            path: path.clone(),
            result: Err("文件坏了".into()),
        })
    };
    model.reduce(refused(ask - 1));
    assert!(model.fonts.font().is_none());
    model.reduce(refused(ask));
    assert!(!super::can_full(&model));
    let harness = ShellHarness::mount_at(model.clone(), 1440.0, 900.0);
    assert!(harness.find("文件坏了").is_some());
    model.reduce(font_message(FontMessage::Retry));
    assert_eq!(asked(&mut model).len(), 1);
}

/// 一族分在几个文件里时一个一个打开，点别的文件那一行就看那个素材；右栏写一共几个文件、多大。
#[test]
fn a_family_in_several_files_is_one_page() {
    let mut model = family_scene();
    assert_eq!(super::family_size(&model), Some((3, 27_000_000)));
    for opened in 0..3 {
        assert_eq!(model.fonts.effects.len(), 1, "一次只打开一个");
        assert_eq!(model.fonts.files.len(), opened + 1);
        answer_fonts(&mut model);
    }
    assert!(model.fonts.effects.is_empty());
    let mut harness = ShellHarness::mount_at(model, 1440.0, 900.0);
    assert!(harness.find("3 个文件，共 26 MB，OTF").is_some());
    click(&mut harness, "粗 700");
    assert_eq!(harness.model.inspect.open_path(), Some("灯塔黑体-Bold.otf"));
    assert_eq!(harness.model.fonts.face().expect("早就打开了").1, 700.0);
}

fn asked(model: &mut ShellViewModel) -> Vec<(u64, String)> {
    let effects = model.fonts.take_effects().into_iter();
    effects
        .filter_map(|effect| match effect {
            FontEffect::Open { ask, path, .. } => Some((ask, path)),
            FontEffect::PersistWays => None,
        })
        .collect()
}
