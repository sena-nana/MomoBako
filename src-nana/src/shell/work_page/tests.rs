//! 音频的预览页：开头写什么、当前那一轨怎么展开、播放按钮管谁，和跟着播放器换轨。

use serde_json::json;

use super::{Spread, WorkView, year_month};
use crate::shell::acceptance_gap_models;
use crate::shell::group_list::{GroupMessage, group_message};
use crate::shell::page_track::{PageTrack, TrackState};
use crate::shell::player::PlayerMessage;
use crate::shell::preview_fixture::asset_id;
use crate::shell::view_harness::ShellHarness;
use crate::shell::{ShellMessage, ShellViewModel};

fn scene(name: &str) -> ShellViewModel {
    acceptance_gap_models()
        .into_iter()
        .find(|(scene, _)| *scene == name)
        .unwrap_or_else(|| panic!("没有场景 {name}"))
        .1
}

fn place(harness: &ShellHarness, key: &str) -> nana_ui::runtime::LayoutBox {
    let id = harness.keyed(key).unwrap_or_else(|| panic!("没有 {key}"));
    harness
        .document()
        .context()
        .world()
        .layout_box(id)
        .unwrap_or_else(|| panic!("{key} 没有排版"))
}

fn text(harness: &ShellHarness, key: &str) -> String {
    let id = harness.keyed(key).unwrap_or_else(|| panic!("没有 {key}"));
    let world = harness.document().context().world();
    world.text(id).unwrap_or_default().to_string()
}

/// 开头写作品名、社团和发售年月、声优；页面底下没有播放条。
#[test]
fn the_head_names_the_work() {
    let harness = ShellHarness::mount(scene("live-asmr"));
    assert_eq!(text(&harness, "work-title"), "雨夜书店");
    assert_eq!(text(&harness, "work-byline"), "檐角工房，2026 年 10 月");
    assert_eq!(text(&harness, "work-people"), "林屿、沈禾");
    assert!(harness.keyed("work-play").is_some());
    assert!(harness.keyed("bottom-player").is_none(), "没有播放条");
}

/// 没有元数据的单个文件也是这一页：文件名当标题，曲目只有它自己。
#[test]
fn a_lone_file_is_a_work_of_one_track() {
    let model = scene("preview-audio");
    let view = WorkView::project(&model);
    assert_eq!(view.title, "track-01");
    assert_eq!((view.byline.as_str(), view.people.as_str()), ("", ""));
    let (head, rows) = crate::shell::group_list::track_list(&model);
    assert!(head.is_none());
    assert_eq!(rows.len(), 1);
    assert!(rows[0].current);
}

#[test]
fn release_dates_read_as_year_and_month() {
    for (value, words) in [
        (json!("2026-10-03"), "2026 年 10 月"),
        (json!("2026/1"), "2026 年 1 月"),
        (json!("2024"), "2024 年"),
        (json!(2024), "2024 年"),
        (json!("2026-13"), ""),
        (json!("去年"), ""),
        (json!(null), ""),
    ] {
        assert_eq!(year_month(&value), words, "{value}");
    }
}

/// 当前那一轨比别的高，进度和时间都在它里面；点它开始播放，再点暂停。
#[test]
fn the_current_track_is_the_player() {
    let mut harness = ShellHarness::mount(scene("live-asmr"));
    let body = place(&harness, super::CURRENT);
    let progress = place(&harness, "work-progress");
    assert!(progress.y >= body.y && progress.y + progress.height <= body.y + body.height);
    assert!(progress.width > 200.0);
    let label = |prefix: &str, harness: &ShellHarness| {
        harness
            .nodes()
            .into_iter()
            .filter_map(|node| node.label.map(|label| label.to_string()))
            .find(|label| label.starts_with(prefix) && label.contains("屋檐下的雨"))
    };
    let play = label("播放", &harness).expect("当前行读作播放");
    harness.click_label(&play);
    assert_eq!(harness.model.player.session.status, "playing");
    let pause = label("暂停", &harness).expect("放着的时候读作暂停");
    harness.click_label(&pause);
    assert_eq!(harness.model.player.session.status, "paused");
}

/// 点另一轨就换到它，页面不重建：行还是原来那个节点。
#[test]
fn opening_another_track_keeps_the_page() {
    let mut harness = ShellHarness::mount(scene("live-asmr"));
    let before = harness.keyed("work-head").expect("开头");
    let next = asset_id("03 翻书声.mp3");
    harness.apply(group_message(GroupMessage::Open(next)));
    assert_eq!(
        harness.model.inspect.open_path(),
        Some("03 翻书声.mp3"),
        "换到点开的那一轨"
    );
    assert_eq!(harness.keyed("work-head"), Some(before));
    assert_eq!(text(&harness, "work-title"), "雨夜书店");
}

/// 播放器自己换到 `path`，跟着归约一次。
fn play_moves_to(model: &mut ShellViewModel, path: &str) {
    model.reduce(ShellMessage::Player(PlayerMessage::SetVolume(0.5)));
    let id = model.player.current_id.clone().expect("当前项");
    for item in model.player.queue.iter_mut().filter(|item| item.id == id) {
        item.path = path.into();
    }
    model.reduce(ShellMessage::Player(PlayerMessage::SetVolume(0.6)));
}

const PLAYED: &str = "02 屋檐下的雨.mp3";
const NEXT: &str = "03 翻书声.mp3";

/// 正在写备注、开着菜单或者在动文件时先不换页，过后再跟。
#[test]
fn the_page_waits_for_the_reader() {
    use crate::shell::files::FilesMessage;
    use crate::shell::inspect::InspectMessage;
    let writing = |on| ShellMessage::Inspect(InspectMessage::Writing(on));
    let mut model = scene("live-asmr");
    let played = model.inspect.open_path().map(str::to_string);
    assert_eq!(played.as_deref(), Some(PLAYED));
    model.reduce(writing(true));
    play_moves_to(&mut model, NEXT);
    assert_eq!(model.inspect.open_path(), Some(PLAYED), "备注还在写");
    model.reduce(writing(false));
    assert_eq!(model.inspect.open_path(), Some(NEXT));

    let mut model = scene("live-asmr");
    model.files.selected = vec![PLAYED.into()];
    model.reduce(ShellMessage::Files(FilesMessage::OpenEntryMenu {
        path: PLAYED.into(),
        x: 0.0,
        y: 0.0,
    }));
    play_moves_to(&mut model, NEXT);
    assert_eq!(model.inspect.open_path(), Some(PLAYED), "菜单还开着");
    model.reduce(ShellMessage::Files(FilesMessage::CloseEntryMenu));
    assert_eq!(model.inspect.open_path(), Some(NEXT));

    let mut model = scene("live-asmr");
    model.files.mutating = true;
    play_moves_to(&mut model, NEXT);
    assert_eq!(model.inspect.open_path(), Some(PLAYED), "文件变更进行中");
}

/// 播放器换去放别的又放不了时，这一轨不跟着报错，还能再放。
#[test]
fn a_failure_elsewhere_is_not_this_tracks() {
    let mut model = scene("live-asmr");
    model.reduce(ShellMessage::Player(PlayerMessage::SetVolume(0.5)));
    model.player.current_id = None;
    model.player.session.error = Some("解不开".into());
    let track = PageTrack::project(&model);
    assert!(!track.live);
    assert_eq!(track.state, TrackState::Ready);
}

/// 从预览页打开的菜单只管正在看的这一个文件，不带上同组的；回到列表整组又一起选中。
#[test]
fn the_menu_is_for_this_file_only() {
    use crate::shell::files::{DisplayMode, FilesMessage};
    let mut model = scene("live-asmr");
    model.reduce(ShellMessage::Files(FilesMessage::SetDisplayMode(
        DisplayMode::Grid,
    )));
    model.reduce(ShellMessage::Files(FilesMessage::OpenRow(PLAYED.into())));
    assert_eq!(model.files.selected, [PLAYED]);
    model.reduce(ShellMessage::Files(FilesMessage::OpenEntryMenu {
        path: PLAYED.into(),
        x: 0.0,
        y: 0.0,
    }));
    assert_eq!(model.files.selected, [PLAYED]);
}

/// 改名成功以后页面留在这个文件上，换成新路径。
#[test]
fn renaming_keeps_the_page_on_the_file() {
    let mut model = scene("live-asmr");
    let repo = model.inspect.current_repo_id().expect("资源库").to_string();
    let moved = [(PLAYED.to_string(), "02 雨.mp3".to_string())];
    crate::shell::player::yield_files::settled(&mut model, &repo, true, Some(&moved));
    assert_eq!(model.inspect.open_path(), Some("02 雨.mp3"));
    assert!(
        crate::shell::page_track::live(&model),
        "播放器里的也是新路径"
    );
}

/// 播放器自己换到下一轨时页面跟过去；用户点开别的轨时，停在旧一轨上的播放器不把页面拉回来。
#[test]
fn the_page_follows_the_player_to_the_next_track() {
    let mut model = scene("live-asmr");
    let opened = model.inspect.open_path().map(str::to_string);
    model.reduce(group_message(GroupMessage::Open(asset_id("04 热茶.mp3"))));
    model.reduce(ShellMessage::Player(PlayerMessage::SetVolume(0.5)));
    assert_eq!(model.inspect.open_path(), Some("04 热茶.mp3"));
    assert_ne!(opened.as_deref(), Some("04 热茶.mp3"));

    let mut model = scene("live-asmr");
    play_moves_to(&mut model, NEXT);
    assert_eq!(model.inspect.open_path(), Some(NEXT));
}

/// 读不出来时原因写在当前那一轨里，标题和曲目都还在；没有进度可拖。
#[test]
fn failures_are_told_in_the_row() {
    let model = scene("preview-audio-failed");
    assert!(matches!(
        PageTrack::project(&model).state,
        TrackState::Failed { retry: false, .. }
    ));
    let harness = ShellHarness::mount(model);
    assert_eq!(
        text(&harness, "work-note"),
        "无法识别压缩音频，文件可能已损坏"
    );
    assert!(harness.find("重试").is_none());
    assert!(harness.keyed("work-head").is_some());
}

/// 播放器在放别的时，按播放把这一轨重新装上。
#[test]
fn play_takes_the_player_back() {
    let mut model = scene("live-asmr");
    model.player.queue.clear();
    model.player.current_id = None;
    let mut harness = ShellHarness::mount(model);
    let generation = harness.model.inspect.generation;
    let button = harness.keyed("work-play").expect("播放钮");
    let (x, y) = harness.center(button);
    let messages = harness.click_messages(x, y);
    harness.settle(messages);
    assert_eq!(harness.model.inspect.generation, generation + 1);
}

/// 排法跟着窗口宽走；窄窗口里歌词排在曲目下面。
#[test]
fn the_spread_follows_the_window() {
    assert_eq!(Spread::of(1440.0), Spread::Wide);
    assert_eq!(Spread::of(1200.0), Spread::Medium);
    assert_eq!(Spread::of(1000.0), Spread::Stacked);
    assert_eq!(Spread::of(860.0), Spread::Narrow);

    let mut model = scene("live-asmr");
    model.inspect.lyrics =
        crate::shell::inspect_lyrics::parse_lyrics("[00:00.00]雨落下来\n[00:03.00]灯还亮着");
    let wide = ShellHarness::mount_at(model.clone(), 1440.0, 900.0);
    let (list, words) = (place(&wide, "work-tracks"), place(&wide, "work-lyrics"));
    assert!(words.x >= list.x + list.width, "歌词在右边");
    assert!(words.width > 280.0);
    let narrow = ShellHarness::mount_at(model, 860.0, 900.0);
    let (list, words) = (place(&narrow, "work-tracks"), place(&narrow, "work-lyrics"));
    assert!(words.y >= list.y + list.height, "歌词在下面");
}
