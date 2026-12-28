//! 模型页的状态和点得到的操作：拖着转、滚轮放大、单子、贴图，以及打不开的时候。

use super::ways::Back;
use super::{ModelEffect, ModelMessage, Opening, Show, model_message, shot};
use crate::backend::services::mutsuki_host::UpAxis;
use crate::shell::acceptance::{answer_models, preview_scene_with};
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
        answer_models(&mut harness.model);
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

/// 右栏写着多大、用到哪些贴图、少哪张。
#[test]
fn the_side_says_what_the_model_is() {
    let harness = mounted("live-model");
    for words in [
        "宽 77，深 83，高 98 厘米",
        "12,480 个面，2 种材质",
        "没有骨骼和动画",
        "用到的贴图",
        "木纹",
        "少一张 oak_rough.png，文件夹里没找到。",
        "贴图，正常光",
    ] {
        assert!(harness.find(words).is_some(), "没写 {words}");
    }
}

/// 画面排出来多大就按多大画，页面和全屏各是各的；换主题底色跟着换。
#[test]
fn the_picture_follows_the_stage() {
    let mut harness = mounted("live-model");
    let page = shot(&harness.model).expect("页面上画");
    assert!(
        page.stage.0 > 600.0 && page.stage.1 > 600.0,
        "{:?}",
        page.stage
    );
    harness.apply(image_message(ImageViewMessage::EnterFull));
    settle(&mut harness);
    let full = shot(&harness.model).expect("全屏画");
    assert_eq!(full.stage, (1440.0, 900.0));
    let light = full.lights.background_top;
    harness.apply(model_message(ModelMessage::Back(Back::Dark)));
    let dark = shot(&harness.model).expect("还在画").lights.background_top;
    assert!(dark[0] < light[0]);
}

/// 拖动转、滚轮放大、连点两下回去；换朝上的轴也从头看。
#[test]
fn the_model_turns_and_zooms() {
    let mut model = scene("live-model");
    let home = shot(&model).expect("画着").camera;
    model.reduce(model_message(ModelMessage::Turn { dx: 60.0, dy: 0.0 }));
    let turned = shot(&model).expect("画着").camera;
    assert_ne!(turned.yaw, home.yaw);
    let wheel = |delta| ModelMessage::Wheel {
        delta,
        pixels: false,
        x: 0.5,
        y: 0.5,
    };
    model.reduce(model_message(wheel(2.0)));
    let near = shot(&model).expect("画着").camera;
    assert!(near.distance < turned.distance);
    model.reduce(model_message(ModelMessage::Home));
    assert_eq!(shot(&model).expect("画着").camera, home);
    model.reduce(model_message(ModelMessage::Up(UpAxis::Z)));
    assert_eq!(shot(&model).expect("画着").up, UpAxis::Z);
    let harness = ShellHarness::mount_at(model, 1440.0, 900.0);
    assert!(harness.find("宽 77，深 98，高 83 厘米").is_some());
}

/// 单子选了就换，单子留着，记到文件里；尺寸只在全屏画。
#[test]
fn the_full_sheet_changes_the_picture() {
    let mut harness = mounted("live-model-full");
    assert!(harness.find("77 厘米").is_some());
    harness.model.models.take_effects();
    harness.finish_motion();
    click(&mut harness, "线框");
    click(&mut harness, "浅灰");
    assert!(harness.model.image_view.menu_open());
    let ways = harness.model.models.ways();
    assert_eq!((ways.show, ways.back), (Show::Wire, Back::Grey));
    let effects = harness.model.models.take_effects();
    assert!(effects.is_empty() || effects == [ModelEffect::PersistWays]);
    click(&mut harness, "不画");
    assert!(harness.find("77 厘米").is_none());
    harness.apply(image_message(ImageViewMessage::LeaveFull));
    settle(&mut harness);
    assert!(harness.find("线框，正常光").is_some());
}

/// 点一张贴图就去看那个素材，模型跟着放掉。
#[test]
fn a_texture_opens_its_own_page() {
    let mut harness = mounted("live-model");
    click(&mut harness, "坐垫");
    let model = &harness.model;
    assert_eq!(model.inspect.open_path(), Some("坐垫.png"));
    assert!(model.models.model().is_none());
    assert!(shot(model).is_none());
}

/// 打不开时写明原因，能重试；过期的结果不收，也不能全屏。
#[test]
fn a_model_that_fails_says_why() {
    let mut model = scene("live-model");
    let path = model.models.path.clone();
    model.models.opening = None;
    super::settle(&mut model);
    let Some(Opening::Asked(ask)) = model.models.opening else {
        panic!("没有重新打开");
    };
    let refused = |ask| {
        model_message(ModelMessage::Opened {
            ask,
            path: path.clone(),
            result: Err("用了 Draco 压缩".into()),
        })
    };
    model.reduce(refused(ask - 1));
    assert!(matches!(model.models.opening, Some(Opening::Asked(_))));
    model.reduce(refused(ask));
    assert!(!super::can_full(&model));
    let harness = ShellHarness::mount_at(model.clone(), 1440.0, 900.0);
    assert!(harness.find("用了 Draco 压缩").is_some());
    model.models.take_effects();
    model.reduce(model_message(ModelMessage::Retry));
    let effects = model.models.take_effects();
    assert!(matches!(
        effects[..],
        [ModelEffect::Open { retry: true, .. }]
    ));
}

/// 显卡画不出来时也写明，能重试；说的不是现在这个模型就不管。
#[test]
fn a_model_the_card_cannot_draw_says_so() {
    let mut model = scene("live-model");
    let id = super::shot(&model).expect("shot").model.id();
    let undrawn = |model| model_message(ModelMessage::Undrawn { model });
    model.reduce(undrawn(id + 1));
    assert!(super::can_full(&model));
    model.reduce(undrawn(id));
    assert!(super::shot(&model).is_none());
    let harness = ShellHarness::mount_at(model, 1440.0, 900.0);
    assert!(harness.find("这台电脑的显卡画不出这个模型").is_some());
}

/// 认得类型但没有插件能打开的格式，图标下面写明打不开；认不出的类型只画图标。
#[test]
fn a_format_nobody_reads_says_so() {
    for (path, said) in [("城堡.blend", true), ("城堡.xyz", false)] {
        let model = preview_scene_with(path, 100, &[]);
        let harness = ShellHarness::mount_at(model, 1440.0, 900.0);
        let words = "这里还打不开 BLEND，可以用别的软件打开。";
        assert_eq!(harness.find(words).is_some(), said, "{path}");
    }
}
