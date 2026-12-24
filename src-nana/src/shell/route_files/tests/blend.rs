//! 融进内容的操作：详情出来时点的那张卡片不动，正在播放的缩在侧栏里，评分、加标签和播放叠在卡片的图上。

use super::*;
use crate::shell::files::{BatchChange, FilesEffect};

/// 没有选中时点一张滚到中间的卡片：右边出现详情，列表变窄、列数变少，那张卡片仍在原来的高度；
/// 取消选择、列表变宽以后，它也还在视口里。
#[test]
fn the_clicked_card_stays_put_when_the_detail_narrows_the_list() {
    for mode in [DisplayMode::Grid, DisplayMode::Masonry, DisplayMode::List] {
        let mut harness = ShellHarness::mount(bulk_model(mode, 2000));
        settle(&mut harness);
        let scroll = list_scroll(&harness);
        harness
            .window
            .document
            .context_mut()
            .scroll_to(scroll, ScrollOffset { x: 0.0, y: 9_000.0 })
            .expect("滚动");
        settle(&mut harness);
        let view = harness
            .document()
            .context()
            .world()
            .layout_box(scroll.stable_id())
            .expect("列表的布局盒");
        let top = |harness: &ShellHarness, key: &str| {
            let id = *built_cards(harness)
                .get(key)
                .unwrap_or_else(|| panic!("{key} 没有建出来"));
            let world = harness.document().context().world();
            world.layout_box(id).expect("卡片的布局盒").y - scrolled(harness, scroll) - view.y
        };
        let mut seen = built_cards(&harness)
            .into_keys()
            .filter(|key| (100.0..view.height - 200.0).contains(&top(&harness, key)))
            .collect::<Vec<_>>();
        seen.sort();
        let card = seen.last().expect("视口里有卡片").clone();
        let before = top(&harness, &card);
        let width = harness.model.files.list_width();
        harness.apply(ShellMessage::Files(FilesMessage::ActivateRow(
            card.trim_start_matches("file:").to_string(),
        )));
        settle(&mut harness);
        assert_ne!(harness.model.files.list_width(), width, "列表变窄了");
        let after = top(&harness, &card);
        assert!(
            (after - before).abs() < 3.0,
            "{mode:?}：{card} 从 {before} 跑到 {after}"
        );
        harness.apply(ShellMessage::Files(FilesMessage::ClearSelection));
        settle(&mut harness);
        let cleared = top(&harness, &card);
        assert!(
            (-200.0..view.height).contains(&cleared),
            "{mode:?}：取消选择后 {card} 在 {cleared}"
        );
    }
}

/// 这个节点画没画出来。
fn shown(harness: &ShellHarness, key: &str) -> bool {
    let id = harness.keyed(key);
    harness.nodes().into_iter().any(|node| Some(node.id) == id)
}

/// 正在播放的内容在侧栏底下占一条，文件页自己不放播放条；侧栏收起时挪到标题栏左边。
#[test]
fn what_is_playing_sits_in_the_sidebar_not_in_the_files_page() {
    let mut harness = ShellHarness::mount_at(scene("files-mixed"), 1200.0, 800.0);
    settle(&mut harness);
    assert!(!shown(&harness, "mini-player-play"), "没在放时不占地方");
    click(&mut harness, "file-play-file:夜航.mp3");
    settle(&mut harness);
    assert!(shown(&harness, "mini-player-play"));
    assert!(harness.keyed("player-card").is_none(), "文件页没有播放条");
    let mini = bounds(&harness, "mini-player");
    let list = bounds(&harness, "file-browser-card");
    assert!(mini.0 + mini.2 <= list.0, "在侧栏里：{mini:?} / {list:?}");
    assert!(!shown(&harness, "title-mini-player-play"), "标题栏不重复");
    harness.apply(ShellMessage::ToggleSidebar);
    harness.finish_motion();
    settle(&mut harness);
    assert!(shown(&harness, "title-mini-player-play"), "侧栏收起");
    harness.assert_same_as_fresh_mount();
}

/// 指针停到这个节点的中心。
fn hover(harness: &mut ShellHarness, key: &str) {
    let (x, y, width, height) = bounds(harness, key);
    harness.pointer(
        nana_ui::PointerPhase::Move,
        x + width / 2.0,
        y + height / 2.0,
        InputModifiers::default(),
    );
    harness.flush();
}

/// 点这个节点的中心，归约发出的消息。
fn click(harness: &mut ShellHarness, key: &str) {
    let (x, y, width, height) = bounds(harness, key);
    let messages = harness.click_messages(x + width / 2.0, y + height / 2.0);
    harness.settle(messages);
}

/// 指针移到卡片上才有评分和圆钮。点星只写这一个文件，不选中它；点「加标签」选中它，
/// 详情读回来时标签菜单自己打开。
#[test]
fn a_card_is_rated_and_tagged_without_leaving_the_grid() {
    let mut model = scene("files-mixed");
    model.files.take_effects();
    let mut harness = ShellHarness::mount(model);
    settle(&mut harness);
    assert!(
        harness.keyed("file-stars-file:海边.png").is_none(),
        "平时没有"
    );
    hover(&mut harness, "file-row-file:海边.png");
    assert!(harness.keyed("file-stars-file:海边.png").is_some());
    click(&mut harness, "file-rate-file:海边.png-4");
    let effects = harness.model.files.take_effects();
    assert!(
        matches!(effects.as_slice(), [FilesEffect::BatchMetadata { asset_ids, change: BatchChange::Rating(4), .. }] if asset_ids.len() == 1),
        "{effects:?}"
    );
    assert!(harness.model.files.selected.is_empty(), "打分不选中");

    hover(&mut harness, "file-row-file:海边.png");
    click(&mut harness, "file-tag-file:海边.png");
    assert_eq!(harness.model.files.selected, ["海边.png"]);
    assert!(!harness.model.inspect.tag_menu_open(), "详情还没读回来");
    assert!(harness.keyed("file-stars-assets").is_none(), "移开的收起来");
}

/// 音频卡片右下角一直有播放按钮，点它直接放，不选中、不打开预览；视频写着时长。
#[test]
fn an_audio_card_plays_in_place() {
    let mut harness = ShellHarness::mount(scene("files-mixed"));
    settle(&mut harness);
    assert!(shown(&harness, "file-play-file:夜航.mp3"));
    assert!(harness.keyed("file-play-file:海边.png").is_none());
    assert!(harness.keyed("file-length-file:片段.mp4").is_some());
    click(&mut harness, "file-play-file:夜航.mp3");
    settle(&mut harness);
    let player = &harness.model.player;
    assert_eq!(
        player.current_item().map(|item| item.path.as_str()),
        Some("夜航.mp3")
    );
    assert!(harness.model.files.selected.is_empty());
}
