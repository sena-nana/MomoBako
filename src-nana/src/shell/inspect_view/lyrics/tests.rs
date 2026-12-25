//! 作品页歌词列的测试：点一行跳过去、唱到的那一行停在正中、上下渐隐。

use nana_ui::runtime::AccessibilityRole;
use nana_ui_core::ScrollEdgeFade;

use super::{ACTIVE, FADE_BOTTOM, FADE_TOP, SCROLL};
use crate::shell::ShellViewModel;
use crate::shell::inspect_lyrics::parse_lyrics;
use crate::shell::view_harness::ShellHarness;

/// 有时间的歌词行点一下，播放头跳到这一行；没有时间的行只是文字。暂停着的会话不被点成播放。
#[test]
fn timed_lyric_click_seeks_playback_and_untimed_lines_do_not() {
    let mut model = scene("preview-audio");
    let duration = model.player.session.duration_ms.expect("音频预览已经装好");
    assert!(duration > 0, "没有时长就分不出点了哪一行");
    assert!(model.player.session.can_seek, "装好的音频要能跳转");
    assert_eq!(model.player.session.status, "paused");
    let target = (duration / 2).max(1).min(duration);
    assert_ne!(target, 0);
    let lrc = format!("[00:00.00]开头\n{}中段\n作词：桃", lrc_tag(target));
    model.inspect.lyrics = parse_lyrics(&lrc);
    let mut harness = show(&model);
    assert_eq!(node_text(&harness, ACTIVE), "开头");
    assert_eq!(
        role_of(&harness, "中段"),
        AccessibilityRole::Button,
        "有时间的行是按钮"
    );
    assert_ne!(
        role_of(&harness, "作词：桃"),
        AccessibilityRole::Button,
        "没有时间的行不是按钮"
    );

    click_lyric(&mut harness, "中段");
    assert_eq!(
        harness.model.player.session.current_time_ms, target,
        "播放头跳到点中的那一行"
    );
    assert_eq!(
        harness.model.player.session.status, "paused",
        "点歌词只跳转，不开始播放"
    );
    assert!(
        harness.model.player.session.error.is_none(),
        "跳转不应把会话标成失败"
    );
    assert_eq!(node_text(&harness, ACTIVE), "中段");

    click_lyric(&mut harness, "作词：桃");
    assert_eq!(
        harness.model.player.session.current_time_ms, target,
        "没有时间的行点不了"
    );
    assert_eq!(node_text(&harness, ACTIVE), "中段");
}

/// 当前行滚到视口正中，第一行也能；没有歌词不留歌词列，还没到第一行时停在顶上。
#[test]
fn the_sung_line_stays_centered() {
    let bare = show(&scene("preview-audio"));
    assert!(bare.keyed("work-lyrics").is_none_or(|id| {
        let world = bare.document().context().world();
        world.layout_box(id).is_none_or(|frame| frame.width <= 0.0)
    }));

    let mut waiting = scene("preview-audio");
    waiting.inspect.lyrics = parse_lyrics("[00:05.00]以后\n没有时间");
    let waiting = show(&waiting);
    assert!(waiting.keyed(ACTIVE).is_none(), "还没到第一行时没有当前行");
    assert_eq!(lyric_scroll(&waiting), 0.0);

    let mut model = long_song();
    place_playhead(&mut model, 15);
    let mut harness = show(&model);
    assert_eq!(node_text(&harness, ACTIVE), "第15行");
    assert_centered(&harness);
    let middle = lyric_scroll(&harness);
    assert!(middle > 100.0, "中间那一行要真正滚开顶部，现在 {middle}");

    click_lyric(&mut harness, "第17行");
    assert_eq!(harness.model.player.session.current_time_ms, 17);
    assert_eq!(node_text(&harness, ACTIVE), "第17行");
    assert_centered(&harness);
    assert!(lyric_scroll(&harness) > middle, "新的当前行更靠下");

    let mut first = long_song();
    place_playhead(&mut first, 0);
    assert_centered(&show(&first));
}

/// 上下渐隐写在滚动区样式上，跟着量出来的视口高走；行自己不写不透明度。
#[test]
fn the_column_fades_at_its_edges() {
    let mut model = long_song();
    place_playhead(&mut model, 15);
    let harness = show(&model);
    let scroll = harness.keyed(SCROLL).expect("歌词滚动");
    let world = harness.document().context().world();
    let height = world
        .scroll_metrics(scroll)
        .expect("视口尺寸")
        .viewport_height;
    let style = world.node_style(scroll).expect("滚动区样式");
    assert_eq!(
        style.layout.paint.scroll_edge_fade,
        Some(ScrollEdgeFade::new(
            (height * FADE_TOP).round(),
            (height * FADE_BOTTOM).round()
        ))
    );
    let line = harness.keyed("inspect-audio-lyric-0").expect("第一行");
    assert_eq!(world.node_style(line).expect("行样式").layout.opacity, None);
}

/// 三十行，一毫秒一行，末尾一行没有时间。
fn long_song() -> ShellViewModel {
    let mut model = scene("preview-audio");
    let mut lines = (0..30)
        .map(|index| format!("{}第{index}行", lrc_tag(index)))
        .collect::<Vec<_>>();
    lines.push("没有时间".into());
    model.inspect.lyrics = parse_lyrics(&lines.join("\n"));
    model
}

/// 把预览会话的播放头拨到 `ms`。歌词当前行读的是这份会话。
fn place_playhead(model: &mut ShellViewModel, ms: u64) {
    let mut session = model.inspect.media_session().cloned().expect("预览会话");
    session.current_time_ms = ms;
    model.inspect.replace_shared_media(session);
}

fn lyric_scroll(harness: &ShellHarness) -> f32 {
    let id = harness.keyed(SCROLL).expect("歌词滚动");
    harness
        .document()
        .context()
        .world()
        .scroll_offset(id)
        .unwrap_or_default()
        .y
}

/// 当前行的布局盒中心落在视口中心；超出可滚范围时停在滚动区的两端。
fn assert_centered(harness: &ShellHarness) {
    let scroll = harness.keyed(SCROLL).expect("歌词滚动");
    let active = harness.keyed(ACTIVE).expect("当前行");
    let world = harness.document().context().world();
    let item = world.layout_box(active).expect("当前行布局");
    let view = world.layout_box(scroll).expect("视口布局");
    let metrics = world.scroll_metrics(scroll).expect("滚动尺寸");
    let offset = world.scroll_offset(scroll).unwrap_or_default().y;
    let raw = item.y - view.y - view.height / 2.0 + item.height / 2.0;
    let expected = raw.max(metrics.origin_y).min(metrics.max_offset().y);
    assert!(
        (offset - expected).abs() < 1.0,
        "当前行应在视口正中：偏移 {offset}，期望 {expected}，行 {:?}，视口 {:?}",
        item,
        view
    );
}

/// 点歌词行的视觉位置。布局盒不含滚动，得点在滚过以后的那一处。
fn click_lyric(harness: &mut ShellHarness, label: &str) {
    let id = harness.node(label);
    let world = harness.document().context().world();
    let line = world.layout_box(id).expect("这一行");
    let y = line.y + line.height / 2.0 - lyric_scroll(harness);
    let messages = harness.click_messages(line.x + 20.0, y);
    harness.settle(messages);
}

/// `[分:秒.毫秒]`。
fn lrc_tag(ms: u64) -> String {
    let minutes = ms / 60_000;
    let seconds = (ms % 60_000) / 1000;
    let fraction = ms % 1000;
    format!("[{minutes:02}:{seconds:02}.{fraction:03}]")
}

fn role_of(harness: &ShellHarness, label: &str) -> AccessibilityRole {
    let id = harness
        .find(label)
        .unwrap_or_else(|| panic!("没有 {label}"));
    harness
        .nodes()
        .into_iter()
        .find(|node| node.id == id)
        .unwrap_or_else(|| panic!("{label} 不在无障碍树里"))
        .role
}

fn scene(name: &str) -> ShellViewModel {
    crate::shell::acceptance_gap_models()
        .into_iter()
        .find(|(scene, _)| *scene == name)
        .unwrap_or_else(|| panic!("没有场景 {name}"))
        .1
}

fn show(model: &ShellViewModel) -> ShellHarness {
    ShellHarness::mount(model.clone())
}

fn node_text(harness: &ShellHarness, key: &str) -> String {
    let id = harness.keyed(key).unwrap_or_else(|| panic!("没有 {key}"));
    harness
        .document()
        .context()
        .world()
        .text(id)
        .unwrap_or_default()
        .to_string()
}
