//! 视频的预览页：控制在画面上、选集和换集、候选写进字段，以及全屏。

use serde_json::json;

use super::{SURFACE, aside::AsideView, rolling, shown};
use crate::shell::completion::CompletionMessage;
use crate::shell::group_list::{GroupMessage, group_message};
use crate::shell::image_view::{ImageViewMessage, image_message, tick};
use crate::shell::player::PlayerMessage;
use crate::shell::preview_fixture::{self, Meta, asset_id};
use crate::shell::view_harness::ShellHarness;
use crate::shell::{ShellMessage, ShellViewModel, acceptance_gap_models};

fn scene(name: &str) -> ShellViewModel {
    acceptance_gap_models()
        .into_iter()
        .find(|(scene, _)| *scene == name)
        .unwrap_or_else(|| panic!("没有场景 {name}"))
        .1
}

fn place(harness: &ShellHarness, key: &str) -> nana_ui::runtime::LayoutBox {
    let id = harness.keyed(key).unwrap_or_else(|| panic!("没有 {key}"));
    let world = harness.document().context().world();
    world.layout_box(id).expect("排版")
}

fn text(harness: &ShellHarness, key: &str) -> String {
    let id = harness.keyed(key).unwrap_or_else(|| panic!("没有 {key}"));
    let world = harness.document().context().world();
    world.text(id).unwrap_or_default().to_string()
}

fn click(harness: &mut ShellHarness, key: &str) {
    let id = harness.keyed(key).unwrap_or_else(|| panic!("没有 {key}"));
    let (x, y) = harness.center(id);
    let messages = harness.click_messages(x, y);
    harness.settle(messages);
}

fn play(harness: &mut ShellHarness, on: bool) {
    harness.apply(ShellMessage::Player(PlayerMessage::SetPlaying(on)));
}

/// 控制带贴着画面底边，在画面里面；页底没有播放条，名字和第几集在画面下面。
#[test]
fn the_controls_sit_on_the_picture() {
    let harness = ShellHarness::mount_at(scene("live-anime"), 1440.0, 900.0);
    let (stage, band) = (place(&harness, super::STAGE), place(&harness, "watch-band"));
    assert!((stage.width / stage.height - 16.0 / 9.0).abs() < 0.01);
    assert!((band.y + band.height - stage.y - stage.height).abs() < 1.0);
    assert_eq!(text(&harness, "watch-clock"), "14:41 / 23:40");
    assert_eq!(text(&harness, "watch-line"), "第 3 集，已看 2 集");
    assert!(place(&harness, "watch-title").y > stage.y + stage.height);
    assert!(place(&harness, "watch-aside").x > stage.x + stage.width);
    assert!(harness.find("未选择播放内容").is_none(), "没有播放条");
}

/// 窗口矮的时候画面让一让，选集的开头露得出来；窄窗口里右栏排到下面。
#[test]
fn a_short_or_narrow_window_keeps_the_episodes_in_reach() {
    let short = ShellHarness::mount_at(scene("live-anime"), 1440.0, 600.0);
    assert!(place(&short, "watch-episodes").y + 60.0 < 600.0);
    let narrow = ShellHarness::mount_at(scene("live-anime"), 860.0, 700.0);
    let episodes = place(&narrow, "watch-episodes");
    assert!(place(&narrow, "watch-aside").y >= episodes.y + episodes.height);
}

/// 点画面开始，再点暂停。
#[test]
fn clicking_the_picture_plays_and_pauses() {
    let mut harness = ShellHarness::mount(scene("live-anime"));
    click(&mut harness, SURFACE);
    assert_eq!(harness.model.player.session.status, "playing");
    assert!(rolling(&harness.model));
    let skipped = crate::shell::page_track::skip(&harness.model, 1);
    assert!(matches!(
        skipped,
        Some(ShellMessage::Player(PlayerMessage::Seek(886_000)))
    ));
    click(&mut harness, SURFACE);
    assert_eq!(harness.model.player.session.status, "paused");
}

/// 点画面关掉音量浮层的那一下不开始播放。
#[test]
fn closing_the_volume_does_not_play() {
    let mut harness = ShellHarness::mount_at(scene("live-anime"), 1440.0, 900.0);
    click(&mut harness, "page-volume");
    harness.finish_motion();
    assert!(harness.keyed("page-volume-level").is_some(), "浮层开着");
    click(&mut harness, SURFACE);
    assert_ne!(harness.model.player.session.status, "playing");
    harness.finish_motion();
    click(&mut harness, SURFACE);
    assert_eq!(harness.model.player.session.status, "playing");
}

/// 按着进度线时控制不隐去，松开再重新等。
#[test]
fn holding_the_progress_keeps_the_controls() {
    let mut harness = ShellHarness::mount(scene("live-anime"));
    play(&mut harness, true);
    let line = harness.keyed("watch-progress").expect("进度线");
    let (x, y) = harness.center(line);
    let none = nana_ui::InputModifiers::default();
    harness.pointer(nana_ui::PointerPhase::Down, x, y, none);
    assert!(!tick(&mut harness.model, 5_000));
    harness.pointer(nana_ui::PointerPhase::Up, x, 0.0, none);
    let messages = harness.take_messages();
    harness.settle(messages);
    assert!(tick(&mut harness.model, 2_500));
}

/// 放着的时候停两秒隐去，暂停就回来；隐去只是看不见，按钮还是原来那个节点。
#[test]
fn the_controls_hide_only_while_playing() {
    let mut harness = ShellHarness::mount(scene("live-anime"));
    let button = harness.keyed("watch-play");
    assert!(!tick(&mut harness.model, 5_000), "暂停着不计时");
    assert!(harness.model.image_view.controls_shown());
    play(&mut harness, true);
    assert!(tick(&mut harness.model, 2_500));
    assert!(!harness.model.image_view.controls_shown());
    harness.sync();
    assert_eq!(harness.keyed("watch-play"), button);
    play(&mut harness, false);
    assert!(harness.model.image_view.controls_shown());
}

/// 「下一集」跳过缺的；页面不重建。播到最后一集就没有这个按钮。
#[test]
fn next_skips_the_missing_episodes() {
    let mut harness = ShellHarness::mount(scene("live-anime"));
    let stage = harness.keyed(super::STAGE);
    assert!(harness.find("缺第 4–5 集").is_some());
    click(&mut harness, "watch-next");
    let opened = harness.model.inspect.open_path();
    assert_eq!(opened, Some("潮声车站 - 06.mkv"));
    assert_eq!(harness.keyed(super::STAGE), stage);
    harness.flush();
    assert!(harness.find("下一集").is_none());
}

/// 点缩略图换到那一集。
#[test]
fn a_thumbnail_opens_its_episode() {
    let mut harness = ShellHarness::mount_at(scene("live-anime"), 1440.0, 900.0);
    let first = harness
        .nodes()
        .into_iter()
        .filter_map(|node| node.label.map(|label| label.to_string()))
        .find(|label| label.contains("01") && label.ends_with("已完成"))
        .expect("看完的第一集");
    harness.click_label(&first);
    let opened = harness.model.inspect.open_path();
    assert_eq!(opened, Some("潮声车站 - 01.mkv"));
}

/// 候选写在字段旁边，不列卡片；点「换成这个」只写这一个字段。
#[test]
fn a_suggestion_replaces_one_field() {
    let mut harness = ShellHarness::mount_at(scene("live-anime"), 1440.0, 900.0);
    assert_eq!(text(&harness, "watch-offer-airDate"), "2026-10-08");
    assert_eq!(text(&harness, "watch-offer-title"), "潮声车站");
    assert_eq!(text(&harness, "watch-offer-episodeCount"), "12");
    assert_eq!(text(&harness, "watch-source"), "蓝字来自 Bangumi 412207。");
    let id = harness.keyed("watch-take-airDate").expect("换成这个");
    let (x, y) = harness.center(id);
    let messages = harness.click_messages(x, y);
    assert!(matches!(
        messages.as_slice(),
        [ShellMessage::Completion(CompletionMessage::ApplyField { index: 0, key })] if key == "airDate"
    ));
}

/// 候选不止一条时分不清写的是哪一条，仍列成卡片。
#[test]
fn several_candidates_stay_on_cards() {
    let candidate = |date: &str| json!({ "source": "bangumi", "confidence": "external-id", "fields": { "airDate": date, "bangumiId": "999" } });
    let mounted = |candidates: serde_json::Value| {
        let metadata = Meta::from([
            ("libraryKind".into(), json!("anime")),
            ("airDate".into(), json!("2026-10-22")),
            ("bangumiId".into(), json!("412207")),
            ("providerCandidates".into(), candidates),
        ]);
        ShellHarness::mount(preview_fixture::scene(
            &[("一集.mkv", metadata)],
            "一集.mkv",
        ))
    };
    let one = mounted(json!([candidate("2026-10-08")]));
    assert!(one.keyed("watch-offer-airDate").is_some());
    let source = text(&one, "watch-source");
    assert_eq!(source, "蓝字来自 Bangumi 999。", "写候选自己的编号");
    let two = mounted(json!([candidate("2026-10-08"), candidate("2026-10-09")]));
    assert!(two.keyed("watch-offer-airDate").is_none());
    assert!(two.find("替换放送日期").is_some());
}

/// 没有另选过封面时不重复放这一帧。
#[test]
fn the_series_cover_is_only_a_chosen_one() {
    let model = scene("live-anime");
    assert!(shown(&model));
    assert_eq!(super::aside::cover(&model), None);
    let view = AsideView::project(&model);
    assert_ne!(view, AsideView::default());
}

/// 没有播放插件：原因在画面上，没有「重试」；单个文件没有选集。
#[test]
fn failures_are_told_on_the_picture() {
    let harness = ShellHarness::mount(scene("preview-no-player"));
    assert_eq!(text(&harness, "watch-note"), "没有可用于播放此媒体的插件");
    assert!(harness.find("重试").is_none());
    assert_eq!(text(&harness, "watch-title"), "clip");
}

/// 全屏打开时焦点在播放钮，换下一集留在全屏，Esc 退出。
#[test]
fn full_view_keeps_the_controls_and_survives_the_next_episode() {
    let mut harness = ShellHarness::mount(scene("live-anime"));
    harness.apply(image_message(ImageViewMessage::EnterFull));
    harness.finish_motion();
    assert!(harness.model.image_view.is_full());
    assert_eq!(harness.focused_label().as_deref(), Some("播放"));
    assert!(harness.find("退出全屏").is_some());
    let next = asset_id("潮声车站 - 06.mkv");
    harness.apply(group_message(GroupMessage::Open(next)));
    assert!(harness.model.image_view.is_full());
    assert!(harness.press_escape());
    assert!(!harness.model.image_view.is_full());
    assert!(shown(&harness.model), "还在预览页");
}

/// 名字末尾已经写了集号时不重复写；中间的数字不算。
#[test]
fn the_number_is_written_once() {
    let model = scene("live-anime");
    let (_, rows) = crate::shell::group_list::episode_list(&model);
    let words = |title: &str, number: &str| {
        let mut row = rows[0].clone();
        (row.title, row.number) = (title.into(), number.into());
        super::episodes::caption(&row, Some("集"))
    };
    assert_eq!(words("潮声车站 - 03", "3"), "潮声车站 - 03");
    assert_eq!(words("潮声车站 - 00", "0"), "潮声车站 - 00");
    assert_eq!(words("某某 第2季 特别篇 5", "2"), "2 某某 第2季 特别篇 5");
    assert_eq!(words("潮位表", "4"), "4 潮位表");
}

/// 同一份成员在归约收尾时排过一次生成，不重复排。
#[test]
fn members_are_offered_once() {
    let mut model = scene("live-anime");
    assert!(!model.group_list.take_fresh(), "归约收尾时排过了");
}

/// 选集里没有图的排去生成，生成好了写回那一格。
#[test]
fn a_generated_thumbnail_lands_on_its_episode() {
    let mut model = scene("live-anime");
    let repo = model.inspect.current_repo_id().expect("资源库").to_string();
    assert!(super::pictures(&model).is_empty());
    let path = "潮声车站 - 06.mkv";
    model
        .group_list
        .note_thumbnail(&repo, path, Some("/缩略图/06.webp"));
    assert_eq!(super::pictures(&model), ["/缩略图/06.webp"]);
}

/// 控制条上写着现在的字幕；点开选一条，单子留着，放着的时候控制不隐去；Escape 收起再重新等。
#[test]
fn subtitles_and_sounds_switch_from_the_controls() {
    let mut harness = ShellHarness::mount_at(scene("live-anime"), 1440.0, 900.0);
    assert_eq!(text(&harness, "watch-tracks-now"), "简体中文");
    play(&mut harness, true);
    click(&mut harness, "watch-tracks");
    harness.finish_motion();
    assert!(harness.keyed("watch-sound-2").is_some(), "单子开着");
    assert!(!tick(&mut harness.model, 5_000), "开着时不隐去");
    click(&mut harness, "watch-subtitle-1");
    assert_eq!(harness.model.player.tracks().subtitle, Some(1));
    assert_eq!(text(&harness, "watch-tracks-now"), "繁体中文");
    click(&mut harness, "watch-sound-1");
    assert_eq!(harness.model.player.tracks().sound, 1);
    click(&mut harness, "watch-subtitle-none");
    assert_eq!(text(&harness, "watch-tracks-now"), "不显示字幕");
    assert_eq!(harness.model.player.session.status, "playing");
    assert!(harness.press_escape());
    harness.finish_motion();
    assert!(harness.keyed("watch-sound-2").is_none(), "收起了");
    assert!(shown(&harness.model), "还在预览页");
    assert!(tick(&mut harness.model, 2_500));
}

/// 全屏里同一个单子，Escape 先收起它；进出全屏、换一集时收起。
#[test]
fn the_track_list_works_in_full_view() {
    let mut harness = ShellHarness::mount_at(scene("live-anime"), 1440.0, 900.0);
    click(&mut harness, "watch-tracks");
    harness.apply(image_message(ImageViewMessage::EnterFull));
    harness.finish_motion();
    assert!(harness.keyed("watch-subtitle-1").is_none(), "进全屏时收起");
    harness.apply(image_message(ImageViewMessage::MenuToggled(true)));
    harness.finish_motion();
    let full = |harness: &ShellHarness| {
        let nodes = harness.nodes();
        let rows = nodes.iter().filter(|node| {
            let label = node.label.as_deref();
            label.is_some_and(|label| label.starts_with("繁体中文"))
        });
        rows.count()
    };
    assert_eq!(full(&harness), 1, "只开看得见的那一张");
    assert!(harness.press_escape());
    assert!(harness.model.image_view.is_full(), "先收起单子");
    assert!(!harness.model.image_view.menu_open());
    harness.apply(image_message(ImageViewMessage::MenuToggled(true)));
    let next = asset_id("潮声车站 - 06.mkv");
    harness.apply(group_message(GroupMessage::Open(next)));
    assert!(!harness.model.image_view.menu_open());
}

/// 没有字幕：两条音轨时写音轨，只有一条时不出现。
#[test]
fn nothing_to_switch_means_no_button() {
    let mut model = scene("live-anime");
    let mut tracks = model.player.tracks().clone();
    tracks.subtitles.clear();
    tracks.subtitle = None;
    model.player.show_tracks(tracks.clone());
    let mut harness = ShellHarness::mount_at(model, 1440.0, 900.0);
    assert_eq!(text(&harness, "watch-tracks-now"), "日语");
    tracks.sounds.truncate(1);
    harness.model.player.show_tracks(tracks);
    harness.sync();
    harness.flush();
    assert!(!super::switchable(&harness.model));
    assert_eq!(text(&harness, "watch-tracks-now"), "");
}
