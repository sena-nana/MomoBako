//! 看图的测试：切换、缩放、全屏、键盘和输入路由。

use std::collections::BTreeMap;

use super::*;
use crate::shell::preview_fixture::{REPO, detail, row};
use crate::shell::view_harness::ShellHarness;
use crate::shell::{PreviewPixels, ShellPage};

/// 打开 `path`，图片读回来是 `size`。
fn open(model: &mut ShellViewModel, path: &str, size: (u32, u32)) {
    model.reduce(ShellMessage::Files(FilesMessage::OpenRow(path.into())));
    loaded(model, path, size);
}

fn loaded(model: &mut ShellViewModel, path: &str, (width, height): (u32, u32)) {
    model.reduce(ShellMessage::AssetDetailLoaded(Ok(detail(
        path,
        &BTreeMap::new(),
        1,
    ))));
    model.reduce(ShellMessage::PreviewPixelsLoaded {
        source: crate::backend::services::repository::FilePreviewSourceResponse {
            repo_id: REPO.into(),
            path: path.into(),
            token: "token".into(),
            local_path: None,
            media_type: "image/png".into(),
            size_bytes: 1,
            modified_at: None,
        },
        pixels: Ok(PreviewPixels {
            width,
            height,
            rgba: vec![200; (width * height * 4) as usize],
        }),
    });
    model.inspect.preview_token = None;
}

fn scene() -> ShellViewModel {
    let mut model = ShellViewModel::for_page(ShellPage::FileList);
    let metadata = BTreeMap::new();
    model.files.rows = ["一.png", "二.png", "三.mp3", "四.png"]
        .into_iter()
        .map(|path| row(path, &metadata))
        .collect();
    model.files.has_more = false;
    open(&mut model, "二.png", (1200, 1200));
    model
}

fn send(model: &mut ShellViewModel, message: ImageViewMessage) {
    model.reduce(image_message(message));
}

fn sized(model: &mut ShellViewModel, full: bool) {
    let stage = ImageViewMessage::StageSized {
        full,
        width: 632.0,
        height: 432.0,
    };
    send(model, stage);
}

/// 前后素材照列表的顺序，各种类型都在，文件夹不算；两头没有再往外的。
#[test]
fn neighbors_follow_the_list() {
    let mut model = scene();
    let mut folder = row("素材", &BTreeMap::new());
    folder.kind = "directory".into();
    model.files.rows.insert(0, folder);
    let strip = StripView::of(&model);
    assert_eq!(strip.position, "2 / 4");
    assert_eq!(strip.items.len(), 4);
    assert_eq!(strip.items[2].badge, Some(neighbors::Badge::Audio));
    assert!(strip.items[1].current);

    send(&mut model, ImageViewMessage::Step(-1));
    assert_eq!(model.inspect.open_path(), Some("一.png"));
    assert!(!StripView::of(&model).previous);
    send(&mut model, ImageViewMessage::Step(-1));
    assert_eq!(model.inspect.open_path(), Some("一.png"), "到头不动");

    model.files.rows.clear();
    assert_eq!(
        StripView::of(&model),
        StripView::default(),
        "不在列表里就没有前后项"
    );
}

/// 适合窗口四周留边；放大后能拖，出小地图；换素材回到适合窗口。
#[test]
fn zoom_resets_when_the_asset_changes() {
    let mut model = scene();
    assert_eq!(StageLook::of(&model, false).area, None, "舞台还没排版");
    sized(&mut model, false);
    let fit = StageLook::of(&model, false);
    assert_eq!(fit.area.unwrap().height, 400.0);
    assert!(fit.fits && !fit.draggable && fit.map.is_none());
    send(&mut model, ImageViewMessage::Actual);
    let actual = StageLook::of(&model, false);
    assert_eq!(actual.percent, Some(100));
    assert!(actual.actual && actual.draggable && actual.map.is_some());

    open(&mut model, "四.png", (100, 100));
    let small = StageLook::of(&model, false);
    assert!(small.fits, "换了素材回到适合窗口");
    assert_eq!(small.percent, Some(100), "小图不拉大");
}

/// 全屏用自己的舞台；方向键在全屏里照样切，切到音频时退出；系统窗口跟着进出。
#[test]
fn full_screen_leaves_when_the_asset_is_not_an_image() {
    let mut model = scene();
    sized(&mut model, false);
    send(&mut model, ImageViewMessage::Actual);
    send(&mut model, ImageViewMessage::EnterFull);
    assert!(model.image_view.is_full());
    sized(&mut model, true);
    let height = StageLook::of(&model, true).area.unwrap().height;
    assert!((height - 432.0).abs() < 0.1, "{height}");
    assert!(StageLook::of(&model, true).fits, "进全屏回到适合窗口");
    assert_eq!(StageLook::of(&model, false).area, None);

    send(&mut model, ImageViewMessage::Step(1));
    assert_eq!(model.inspect.open_path(), Some("三.mp3"));
    assert!(!model.image_view.is_full());

    open(&mut model, "二.png", (1200, 1200));
    send(&mut model, ImageViewMessage::EnterFull);
    model.reduce(ShellMessage::Files(FilesMessage::ExitPreview));
    assert!(!model.image_view.is_full(), "离开预览也退出全屏");
}

/// 切到下一张图片时还在读，全屏留着；读不出来才退出。
#[test]
fn full_screen_waits_for_the_next_image() {
    let mut model = scene();
    send(&mut model, ImageViewMessage::EnterFull);
    send(&mut model, ImageViewMessage::Step(-1));
    assert!(model.image_view.is_full(), "还在读");
    loaded(&mut model, "一.png", (10, 10));
    assert!(model.image_view.is_full());
    model.inspect.body = crate::shell::inspect::PreviewBody::Failed("坏图".into());
    settle(&mut model);
    assert!(!model.image_view.is_full());
}

/// 两秒不动浮条隐去，动一下回来重新等；不在全屏时不计时。
#[test]
fn controls_hide_after_two_idle_seconds() {
    let mut model = scene();
    assert_eq!(model.image_view.due_in(), None);
    send(&mut model, ImageViewMessage::EnterFull);
    assert_eq!(model.image_view.due_in(), Some(2_000));
    assert!(!model.image_view.tick(1_500));
    assert!(!model.image_view.wake(), "露着时动一下只重新等");
    assert_eq!(model.image_view.due_in(), Some(2_000));
    assert!(model.image_view.tick(2_000));
    assert!(!model.image_view.controls_shown());
    assert_eq!(model.image_view.due_in(), None);
    assert!(model.image_view.wake());
    send(&mut model, ImageViewMessage::Wake);
    assert!(model.image_view.controls_shown());
}

/// 方向键切素材，Escape 从预览回到列表；全屏时 Escape 先退出全屏。
#[test]
fn keys_move_between_assets_and_leave() {
    let mut harness = ShellHarness::mount_at(scene(), 1440.0, 900.0);
    harness.flush();
    harness.shortcut("ArrowLeft", nana_ui::InputModifiers::default());
    assert_eq!(harness.model.inspect.open_path(), Some("一.png"));
    harness.shortcut("ArrowRight", nana_ui::InputModifiers::default());
    loaded(&mut harness.model, "二.png", (1200, 1200));
    harness.sync();
    harness.flush();

    harness.click_label("全屏");
    harness.flush();
    assert!(harness.model.image_view.is_full());
    assert_eq!(harness.focused_label().as_deref(), Some("退出全屏"));
    harness.shortcut("ArrowLeft", nana_ui::InputModifiers::default());
    assert_eq!(harness.model.inspect.open_path(), Some("一.png"));
    assert!(harness.press_escape(), "Escape 先退出全屏");
    harness.flush();
    assert!(!harness.model.image_view.is_full());
    assert!(files_view::previewing(&harness.model));
    harness.shortcut("Escape", nana_ui::InputModifiers::default());
    assert!(!files_view::previewing(&harness.model));
}

/// 舞台自己报尺寸；滚轮在图片上缩放，双击切到原始大小，拖动和小地图都挪得动画面。
#[test]
fn the_stage_zooms_and_pans() {
    let mut harness = ShellHarness::mount_at(scene(), 1440.0, 900.0);
    settle_all(&mut harness);
    let area = |harness: &ShellHarness| StageLook::of(&harness.model, false).area.expect("舞台");
    let first = area(&harness);
    let stage = harness.keyed(STAGE).expect("舞台");
    let (x, y) = harness.center(stage);

    harness.wheel(x, y, 120.0);
    settle_all(&mut harness);
    assert!(area(&harness).width > first.width, "往上滚放大");

    let plain = nana_ui::InputModifiers::default();
    let double = nana_ui::InputPayload::Pointer(nana_ui::PointerInput {
        click_count: 2,
        modifiers: plain,
        ..nana_ui::PointerInput::mouse(nana_ui::PointerPhase::Down, x, y)
    });
    send(&mut harness.model, ImageViewMessage::Fit);
    for expected in [Some(100), None] {
        let messages = note_input(&mut harness.model.clone(), harness.document(), &double);
        assert_eq!(messages.len(), 1, "双击舞台");
        harness.settle(messages);
        harness.flush();
        let look = StageLook::of(&harness.model, false);
        match expected {
            Some(percent) => assert_eq!(look.percent, Some(percent)),
            None => assert!(look.fits),
        }
    }

    harness.apply(image_message(ImageViewMessage::Actual));
    settle_all(&mut harness);
    let before = area(&harness);
    let messages = harness.drag_messages((x, y), (x - 40.0, y - 30.0));
    harness.settle(messages);
    settle_all(&mut harness);
    let after = area(&harness);
    assert!(
        (after.x - before.x + 40.0).abs() < 1.0,
        "{before:?} {after:?}"
    );
    assert!(
        (after.y - before.y + 30.0).abs() < 1.0,
        "{before:?} {after:?}"
    );

    let map = harness.keyed(MAP).expect("小地图");
    let (mx, my) = harness.center(map);
    let messages = harness.click_messages(mx, my);
    assert!(!messages.is_empty(), "点小地图");
    harness.settle(messages);
    let centered = area(&harness);
    let look = StageLook::of(&harness.model, false);
    let middle = (look.stage[0] - centered.width) / 2.0;
    assert!(
        (centered.x - middle).abs() < 2.0,
        "点小地图中间就看中间：{centered:?} {middle}"
    );
}

fn settle_all(harness: &mut ShellHarness) {
    for _ in 0..3 {
        harness.flush();
        let messages = harness.take_messages();
        harness.settle(messages);
    }
    harness.flush();
}
