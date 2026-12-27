//! 看图的测试：切换、缩放、全屏、键盘和输入路由。

use std::collections::BTreeMap;

use super::*;
use crate::shell::preview_fixture::{REPO, detail, row};
use crate::shell::view_harness::ShellHarness;
use crate::shell::{PreviewPixels, ShellPage};

/// 打开 `path`，图片读回来是 `size`。
pub(in crate::shell) fn open(model: &mut ShellViewModel, path: &str, size: (u32, u32)) {
    model.reduce(ShellMessage::Files(FilesMessage::OpenRow(path.into())));
    loaded(model, path, size);
}

pub(in crate::shell) fn loaded(
    model: &mut ShellViewModel,
    path: &str,
    (width, height): (u32, u32),
) {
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
            natural: None,
            width,
            height,
            rgba: vec![200; (width * height * 4) as usize],
        }),
    });
    model.inspect.preview_token = None;
}

pub(in crate::shell) fn scene() -> ShellViewModel {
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

pub(in crate::shell) fn sized(model: &mut ShellViewModel, full: bool) {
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
    assert_eq!(StripView::of(&model).previous, None);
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
    assert_eq!(fit.area.unwrap().height, 332.0, "上留 36、下留 64");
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
    assert_eq!(super::due_in(&model), None);
    send(&mut model, ImageViewMessage::EnterFull);
    assert_eq!(super::due_in(&model), Some(2_000));
    assert!(!super::tick(&mut model, 1_500));
    assert!(!model.image_view.wake(), "露着时动一下只重新等");
    assert_eq!(super::due_in(&model), Some(2_000));
    assert!(super::tick(&mut model, 2_000));
    assert!(!model.image_view.controls_shown());
    assert_eq!(super::due_in(&model), None);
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

/// 连按方向键时详情乱序回来：只用最后要的那一份，先要的成功或失败都不用。
#[test]
fn late_details_of_an_earlier_asset_are_dropped() {
    let mut model = scene();
    let first = model.detail_asks.ask();
    send(&mut model, ImageViewMessage::Step(-1));
    let last = model.detail_asks.ask();
    let read = |ask, path: &str| ShellMessage::AssetDetailRead {
        ask,
        result: Ok(detail(path, &BTreeMap::new(), 1)),
    };
    assert!(model.detail_asks.pending());
    model.reduce(read(last, "一.png"));
    assert!(!model.detail_asks.pending());
    model.reduce(read(first, "二.png"));
    assert_eq!(model.inspect.open_path(), Some("一.png"));
    model.reduce(ShellMessage::AssetDetailRead {
        ask: first,
        result: Err("读不出".into()),
    });
    assert_eq!(
        model.page,
        ShellPage::SelectedFile,
        "过期的失败不换成错误页"
    );
}

/// 切到日志这些面板后，方向键和 Esc 不动看不见的预览。
#[test]
fn keys_leave_a_hidden_preview_alone() {
    let mut harness = ShellHarness::mount_at(scene(), 1440.0, 900.0);
    let plain = nana_ui::InputModifiers::default();
    harness.apply(ShellMessage::SetWorkspacePanel(
        crate::shell::WorkspacePanel::Logs,
    ));
    harness.shortcut("ArrowLeft", plain);
    harness.shortcut("Escape", plain);
    assert_eq!(harness.model.inspect.open_path(), Some("二.png"));
    assert!(files_view::previewing(&harness.model));
}

/// 排着的窗口命令有几条。
fn window_commands(model: &mut ShellViewModel) -> usize {
    let id = nana_ui_platform::WindowId(1);
    model.input.take_platform_commands(id, false).len()
}

/// 系统把窗口退出全屏时看图跟着退出；窗口本来就全屏时，看图不动它。
#[test]
fn the_window_and_full_view_stay_in_step() {
    let mut model = scene();
    window_commands(&mut model);
    send(&mut model, ImageViewMessage::EnterFull);
    assert_eq!(window_commands(&mut model), 1);
    note_window_full(&mut model, true);
    note_window_full(&mut model, false);
    assert!(!model.image_view.is_full());
    assert_eq!(window_commands(&mut model), 0);

    note_window_full(&mut model, true);
    send(&mut model, ImageViewMessage::EnterFull);
    send(&mut model, ImageViewMessage::LeaveFull);
    assert_eq!(window_commands(&mut model), 0);
}

/// 窗口过一会儿才生效时，退出又马上再进：迟到的退出不把看图弹出来，之后仍由看图还原窗口。
#[test]
fn a_late_window_report_does_not_end_full_view() {
    let mut model = scene();
    send(&mut model, ImageViewMessage::EnterFull);
    note_window_full(&mut model, true);
    send(&mut model, ImageViewMessage::LeaveFull);
    send(&mut model, ImageViewMessage::EnterFull);
    assert_eq!(window_commands(&mut model), 3);
    note_window_full(&mut model, false);
    assert!(model.image_view.is_full());
    note_window_full(&mut model, true);
    send(&mut model, ImageViewMessage::LeaveFull);
    assert_eq!(window_commands(&mut model), 1);
}

/// 详情还在路上时离开预览：回来后只写右侧详情，预览不自己弹回来。
#[test]
fn a_detail_in_flight_does_not_reopen_the_preview() {
    let mut model = scene();
    send(&mut model, ImageViewMessage::Step(-1));
    let ask = model.detail_asks.ask();
    model.reduce(ShellMessage::Files(FilesMessage::ExitPreview));
    assert!(!files_view::previewing(&model));
    model.reduce(ShellMessage::AssetDetailRead {
        ask,
        result: Ok(detail("一.png", &BTreeMap::new(), 1)),
    });
    assert!(!files_view::previewing(&model), "预览自己弹回来了");

    let ask = model.detail_asks.ask();
    model.reduce(ShellMessage::OpenDirectory("子目录".into()));
    model.reduce(ShellMessage::AssetDetailRead {
        ask,
        result: Ok(detail("一.png", &BTreeMap::new(), 1)),
    });
    assert_eq!(model.page, ShellPage::FileList, "进了别的目录又跳回去");
}

/// 读取没能派出去也算答过，按住方向键还能接着切。
#[test]
fn an_unsent_read_does_not_block_stepping() {
    let mut model = scene();
    let ask = model.detail_asks.ask();
    model.reduce(ShellMessage::AssetDetailUnsent {
        ask,
        error: "服务没有启动".into(),
    });
    assert!(!model.detail_asks.pending());
    assert_ne!(model.page, ShellPage::Error);
}

/// 小的矢量图解码时画大了，适合窗口和百分比仍按原来的大小。
#[test]
fn a_small_vector_image_keeps_its_size() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><rect width="24" height="24"/></svg>"#;
    let pixels = crate::decode_preview_pixels(svg).expect("解码");
    assert!(pixels.width > 24);
    assert_eq!(pixels.natural_size(), (24, 24));
    let mut model = scene();
    model.inspect.preview_pixels = Some(pixels);
    sized(&mut model, false);
    let look = StageLook::of(&model, false);
    assert_eq!(look.percent, Some(100));
    assert_eq!(look.area.expect("舞台").width, 24.0);
}

/// 目录没读完时按目录的总数算；分类里只数列出来的。
#[test]
fn categories_count_only_what_they_list() {
    let mut model = scene();
    model.files.has_more = true;
    model.files.total_entries = 1000;
    assert_eq!(StripView::of(&model).position, "2 / 1000");
    model.files.category_rows = model.files.rows.clone().into();
    model
        .files
        .set_library_rows(crate::shell::files::LibraryRows::Files);
    assert_eq!(StripView::of(&model).position, "2 / 4");
}

/// 图片右下角的百分比：一半压在图上，点开能换成原始大小；两边露出来的点一下就换过去；没有页头。
#[test]
fn the_page_carries_its_controls_on_the_picture() {
    let mut harness = ShellHarness::mount_at(scene(), 1440.0, 900.0);
    settle_all(&mut harness);
    let bounds = |harness: &ShellHarness, key: &str| {
        let id = harness.keyed(key).unwrap_or_else(|| panic!("{key}"));
        let node = harness.document().context().world().layout_box(id);
        node.unwrap_or_else(|| panic!("{key} 没有排版"))
    };
    let area = StageLook::of(&harness.model, false).area.expect("舞台");
    let stage = bounds(&harness, "inspect-preview-box");
    let chip = bounds(&harness, "image-chip");
    assert!(
        (chip.x + chip.width - (stage.x + area.x + area.width - 12.0)).abs() < 1.0,
        "{chip:?} {area:?}"
    );
    assert!(chip.y < stage.y + area.y + area.height);
    assert!(
        harness.keyed("inspect-preview-bar-row").is_none(),
        "看图时不放播放条"
    );

    let before = harness.model.inspect.target_path.clone();
    let (x, y) = harness.center(harness.keyed("image-peek-next").expect("后一张"));
    let messages = harness.click_messages(x, y);
    harness.settle(messages);
    assert_ne!(
        harness.model.inspect.target_path, before,
        "点露出来的边换到那一张"
    );
    let mut harness = ShellHarness::mount_at(scene(), 1440.0, 900.0);
    settle_all(&mut harness);

    let (x, y) = harness.center(harness.keyed("image-chip").expect("百分比"));
    let messages = harness.click_messages(x, y);
    harness.settle(messages);
    harness.finish_motion();
    harness.click_label("原始大小");
    settle_all(&mut harness);
    assert_eq!(StageLook::of(&harness.model, false).percent, Some(100));
}

fn settle_all(harness: &mut ShellHarness) {
    for _ in 0..3 {
        harness.flush();
        let messages = harness.take_messages();
        harness.settle(messages);
    }
    harness.flush();
}

/// 类型声明了编号、文件也有编号的视频写成一集；没有编号的、类型不编号的和不是视频的不算。
#[test]
fn a_numbered_episode_has_its_own_badge() {
    let mut model = scene();
    model.admin.plugins = ["library-anime", "library-video", "library-manga"]
        .map(|name| {
            let root = env!("CARGO_MANIFEST_DIR");
            let path = format!("{root}/../External/Plugins/{name}/manifest.json");
            serde_json::from_str(&std::fs::read_to_string(path).expect("清单")).expect("清单 JSON")
        })
        .to_vec();
    let cases = [
        (
            "1.mkv",
            "anime",
            "episodeNumber",
            Some(neighbors::Badge::Series),
        ),
        (
            "2.mkv",
            "video",
            "episodeNumber",
            Some(neighbors::Badge::Series),
        ),
        ("3.mkv", "video", "year", Some(neighbors::Badge::Video)),
        (
            "4.mkv",
            "别的",
            "episodeNumber",
            Some(neighbors::Badge::Video),
        ),
        ("5.cbz", "manga", "chapterNumber", None),
    ];
    for (path, kind, field, _) in cases {
        let metadata = BTreeMap::from([(field.to_string(), 1.into())]);
        let mut episode = row(path, &metadata);
        episode.asset_kind = Some(kind.into());
        model.files.rows.push(episode);
    }
    let strip = StripView::of(&model);
    for (item, (path, _, _, badge)) in strip.items[4..].iter().zip(cases) {
        assert_eq!(item.badge, badge, "{path}");
    }
}
