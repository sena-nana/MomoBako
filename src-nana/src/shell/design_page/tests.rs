//! 设计稿页：右栏写了什么，点一层、点一块画板、看前几稿以后变成什么样，读不出来时怎么办。

use std::sync::Arc;

use super::look::DesignView;
use super::{DesignEffect, DesignMessage, FIRST_ROWS, design_message};
use crate::backend::services::mutsuki_host::{DesignFile, DesignLayer};
use crate::shell::acceptance::answer_designs;
use crate::shell::image_view::{ImageViewMessage, image_message};
use crate::shell::view_harness::ShellHarness;
use crate::shell::{ShellViewModel, acceptance_gap_models};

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
        answer_designs(&mut harness.model);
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

/// 右栏写着多大、第几稿、有哪些图层和字体。
#[test]
fn the_side_says_what_is_in_the_file() {
    let harness = mounted("live-design");
    for words in [
        "3000 × 4110，CMYK，300 dpi",
        "这是第 3 稿，",
        "图层，点一层只看它",
        "正片叠底",
        "35%",
        "用到的字体",
        "在库里",
        "库里没找到",
    ] {
        assert!(harness.find(words).is_some(), "没写 {words}");
    }
    assert!(harness.find("三稿").is_none(), "前几稿先收着");
}

/// 点一层，舞台上换成那一层；再点一次、或者点「看整张」都换回来。
#[test]
fn a_layer_takes_the_stage_and_gives_it_back() {
    let mut harness = mounted("live-design");
    let pixels = |harness: &ShellHarness| {
        let pixels = harness.model.inspect.preview_pixels.as_ref();
        pixels.expect("有画面").rgba.clone()
    };
    let whole = pixels(&harness);
    click(&mut harness, "落日");
    assert_ne!(pixels(&harness), whole);
    assert!(harness.find("只看着「落日」，").is_some());
    click(&mut harness, "山影");
    assert!(harness.find("只看着「山影」，").is_some());
    click(&mut harness, "看整张");
    assert_eq!(pixels(&harness), whole);
    click(&mut harness, "落日");
    click(&mut harness, "落日");
    assert_eq!(pixels(&harness), whole);
}

/// 晚到的一层不换舞台；画不出来时整张还在。
#[test]
fn a_late_or_broken_layer_leaves_the_whole() {
    let mut model = scene("live-design");
    let whole = model.inspect.preview_pixels.clone().expect("有画面").rgba;
    let ask = |model: &mut ShellViewModel, layer: &str| {
        model.reduce(design_message(DesignMessage::Layer(layer.into())));
        let effects = model.designs.take_effects();
        let ask = effects.into_iter().find_map(|effect| match effect {
            DesignEffect::Layer {
                ask, thumb: None, ..
            } => Some(ask),
            _ => None,
        });
        ask.expect("要这一层")
    };
    let first = ask(&mut model, "2");
    let second = ask(&mut model, "3");
    for (ask, layer) in [(first, "2"), (second, "3")] {
        model.reduce(design_message(DesignMessage::LayerDrawn {
            ask,
            layer: layer.into(),
            result: Err("坏了".into()),
        }));
    }
    let shown = model.inspect.preview_pixels.as_ref().expect("有画面");
    assert_eq!(shown.rgba, whole);
    assert_eq!(DesignView::project(&model).solo, None);
}

/// 点「看前两稿」排出三张，新的在前，点另一稿就去看它。
#[test]
fn earlier_drafts_open_from_the_side() {
    let mut harness = mounted("live-design");
    click(&mut harness, "看前两稿");
    let view = DesignView::project(&harness.model);
    assert_eq!(view.draft_title, "三稿");
    let names = view.drafts.iter().map(|draft| draft.picture.name.as_str());
    assert_eq!(names.collect::<Vec<_>>(), ["第 3 稿", "第 2 稿", "第 1 稿"]);
    assert_eq!(view.drafts[1].day, "6 月 28 日");
    click(&mut harness, "第 2 稿");
    assert_eq!(harness.model.inspect.open_path(), Some("夏日主视觉 v2.psd"));
}

/// 点一块画板描边，点空的地方不描；连点两下放大到它，再连点两下回到全部。
#[test]
fn a_board_is_picked_and_enlarged() {
    let mut model = scene("live-design-boards");
    model.reduce(image_message(ImageViewMessage::StageSized {
        full: false,
        width: 832.0,
        height: 864.0,
    }));
    model.reduce(design_message(DesignMessage::Pick { x: 0.99, y: 0.99 }));
    assert_eq!(model.designs.board, None);
    model.reduce(design_message(DesignMessage::Pick { x: 0.1, y: 0.2 }));
    assert_eq!(model.designs.board, Some(0));
    let percent = |model: &ShellViewModel| {
        let look = crate::shell::image_view::StageLook::of(model, false);
        (look.percent.expect("有百分比"), look.area.expect("放好了"))
    };
    let (fit, area) = percent(&model);
    let toggle = |x: f32, y: f32| {
        image_message(ImageViewMessage::Toggle {
            x: area.x + area.width * x,
            y: area.y + area.height * y,
        })
    };
    model.reduce(toggle(0.7, 0.7));
    let (near, place) = percent(&model);
    assert!(near > fit, "{near} {fit}");
    // 吊牌在舞台正中。
    let middle = place.x + place.width * (644.0 + 78.0) / 1000.0;
    assert!((middle - 416.0).abs() < 2.0, "{middle}");
    model.reduce(toggle(0.5, 0.5));
    assert_eq!(percent(&model).0, fit);
}

/// 铺开的画板写着名字，右栏写有几块、缺哪个文件。
#[test]
fn boards_are_spread_with_their_names() {
    let harness = mounted("live-design-boards");
    for words in [
        "6 个画板，AI，RGB",
        "手提袋",
        "三稿",
        "旁边导出的图",
        "茶叶插画.png",
        "少一个 纸纹.tif，文件夹里没找到。",
    ] {
        assert!(harness.find(words).is_some(), "没写 {words}");
    }
}

/// 组里的图层跟着组收展；太多时先列一部分。
#[test]
fn groups_fold_and_long_lists_wait() {
    let mut model = scene("live-design");
    let layer = |index: usize| DesignLayer {
        id: index.to_string(),
        name: format!("图层 {index}"),
        level: usize::from(index > 0),
        kind: if index == 0 { "group" } else { "pixel" }.into(),
        opacity: 100.0,
        visible: true,
        ..DesignLayer::default()
    };
    reopen(
        &mut model,
        Ok(Arc::new(DesignFile {
            layers: (0..60).map(layer).collect(),
            ..DesignFile::default()
        })),
    );
    let rows = |model: &ShellViewModel| model.designs.shown_rows().len();
    assert_eq!(rows(&model), 1, "图层多，组先收着");
    model.reduce(design_message(DesignMessage::Fold("0".into())));
    assert_eq!(rows(&model), FIRST_ROWS);
    assert_eq!(DesignView::project(&model).more, 60 - FIRST_ROWS);
    model.reduce(design_message(DesignMessage::AllLayers));
    assert_eq!(rows(&model), 60);
}

/// 读不出来时写原因，画面照看；点重试再读一次。
#[test]
fn a_broken_file_can_be_tried_again() {
    let mut model = scene("live-design");
    reopen(&mut model, Err("文件坏了".into()));
    let view = DesignView::project(&model);
    assert_eq!(view.note, "图层和字体读不出来：文件坏了");
    assert!(view.retry && model.inspect.preview_pixels.is_some());
    model.reduce(design_message(DesignMessage::Retry));
    let effects = model.designs.take_effects();
    let again = |effect: &DesignEffect| matches!(effect, DesignEffect::Open { retry: true, .. });
    assert!(effects.iter().any(again));
}

/// 文件改过以后重新打开，答成 `result`。
fn reopen(model: &mut ShellViewModel, result: Result<Arc<DesignFile>, String>) {
    model.designs.opening = None;
    super::settle(model);
    let effects = model.designs.take_effects();
    let ask = effects.iter().find_map(|effect| match effect {
        DesignEffect::Open { ask, path, .. } => Some((*ask, path.clone())),
        _ => None,
    });
    let (ask, path) = ask.expect("重新打开");
    model.reduce(design_message(DesignMessage::Opened { ask, path, result }));
}
