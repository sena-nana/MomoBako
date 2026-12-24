//! 播放条封面、队列封面和当前队列弹层的测试。

use crate::shell::player::QueueItem;
use crate::shell::view_harness::ShellHarness;

/// 队列封面看条目的 `thumbnailPath`：有可读的本地图时画这张图，
/// 路径空、只有网址、读失败或不是图片时仍写当前播放器的类型字，不编造像素。
#[test]
fn queue_draws_the_real_thumbnail_or_keeps_the_type_word() {
    let dir = std::env::temp_dir().join(format!("momobako-queue-thumb-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("临时目录");
    let red = write_png(&dir, "red.png", [200, 20, 20, 255]);
    let blue = write_png(&dir, "blue.png", [20, 20, 200, 255]);
    let note = dir.join("note.txt");
    std::fs::write(&note, b"not an image").expect("写入非图片");
    let red_url = encoded(&red, [200, 20, 20, 255]);
    let blue_url = encoded(&blue, [20, 20, 200, 255]);
    let missing = dir.join("missing.png");

    let mut harness = ShellHarness::mount(scene());
    settle(&mut harness);
    harness.model.player.contributions.push(
        crate::backend::services::repository::PlaylistPlayerContribution {
            player_type_id: "momobako.playlist.audio".into(),
            label: "音频".into(),
            file_class: "audio".into(),
            supported_extensions: vec!["mp3".into()],
            supports_seek: true,
            supports_volume: true,
            supports_preview_navigation: false,
            description: None,
        },
    );
    harness.model.player.queue = vec![
        item("red", Some(&red), "ready", "audio"),
        item("blue", Some(&blue), "ready", "audio"),
        item("plain", None, "ready", "video"),
        item("blank", Some("  "), "ready", "audio"),
        item("empty", Some(""), "ready", "audio"),
        item(
            "https",
            Some("https://example.com/cover.png"),
            "ready",
            "audio",
        ),
        item(
            "http",
            Some("HTTP://example.com/cover.png"),
            "ready",
            "audio",
        ),
        item(
            "missing",
            Some(&missing.to_string_lossy()),
            "ready",
            "audio",
        ),
        item("note", Some(&note.to_string_lossy()), "ready", "audio"),
        item("held", Some(&red), "blocked", "audio"),
    ];
    harness.model.player.current_id = Some("red".into());
    harness.model.player.queue_open = true;
    harness.model.player.session.status = "paused".into();
    harness.sync();
    harness.flush();

    assert!(
        harness.keyed("player-queue-popover").is_some(),
        "队列应打开"
    );
    assert_image(&harness, "red", &red_url, false);
    assert_image(&harness, "blue", &blue_url, false);
    assert_ne!(red_url, blue_url, "两张图必须能分开");
    assert_image(&harness, "held", &red_url, true);
    for id in [
        "plain", "blank", "empty", "https", "http", "missing", "note",
    ] {
        assert_type_word(&harness, id);
    }
    let images = popover_images(&harness);
    assert_eq!(
        images.iter().filter(|url| url.as_str() == red_url).count(),
        2,
        "红色图应出现两次，实际 {images:?}"
    );
    assert_eq!(
        images.iter().filter(|url| url.as_str() == blue_url).count(),
        1,
        "蓝色图应出现一次，实际 {images:?}"
    );
    assert_eq!(images.len(), 3, "队列里不应出现编造的第三张图：{images:?}");
    assert_eq!(
        painted(&harness, "player-cover").as_deref(),
        Some(red_url.as_str()),
        "当前项有可读本地图时，播放条自己的封面画这张图"
    );
    assert!(
        texts_under(&harness, "player-cover").is_empty(),
        "播放条自己的封面有图时不写类型字"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 播放条自己的 58px 封面看条目的 `thumbnailPath`：可读本地图按 cover 画上，
/// 路径空、只有网址、读失败或不是图片时仍写当前播放器的类型字。没有条目时写「媒体」。
/// 点这张图仍打开预览。队列关着，不把队列封面算进来。
#[test]
fn player_cover_draws_the_real_thumbnail_or_keeps_the_type_word() {
    let dir = std::env::temp_dir().join(format!("momobako-player-cover-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("临时目录");
    let red = write_png(&dir, "red.png", [200, 20, 20, 255]);
    let note = dir.join("note.txt");
    std::fs::write(&note, b"not an image").expect("写入非图片");
    let red_url = encoded(&red, [200, 20, 20, 255]);
    let missing = dir.join("missing.png").to_string_lossy().into_owned();
    let note_path = note.to_string_lossy().into_owned();

    let mut harness = ShellHarness::mount(scene());
    settle(&mut harness);
    harness.model.player.contributions.push(
        crate::backend::services::repository::PlaylistPlayerContribution {
            player_type_id: "momobako.playlist.audio".into(),
            label: "音频".into(),
            file_class: "audio".into(),
            supported_extensions: vec!["mp3".into()],
            supports_seek: true,
            supports_volume: true,
            supports_preview_navigation: false,
            description: None,
        },
    );
    harness.model.player.queue_open = false;
    show_cover(&mut harness, Some(red.as_str()));

    assert!(
        harness.keyed("player-queue-popover").is_none(),
        "队列应关着"
    );
    assert_player_image(&harness, &red_url);
    let id = harness.keyed("player-cover").expect("封面");
    let (x, y) = harness.center(id);
    let messages = harness.click_messages(x, y);
    assert!(
        messages.iter().any(|message| matches!(
            message,
            crate::shell::ShellMessage::Player(crate::shell::player::PlayerMessage::OpenPreview {
                item_id: None
            })
        )),
        "点封面应仍打开预览，实际收到 {} 条别的消息",
        messages.len()
    );

    for path in [
        None,
        Some("  "),
        Some(""),
        Some("https://example.com/cover.png"),
        Some("HTTP://example.com/cover.png"),
    ] {
        show_cover(&mut harness, path);
        assert_player_word(&harness, "音频");
    }
    show_cover(&mut harness, Some(missing.as_str()));
    assert_player_word(&harness, "音频");
    show_cover(&mut harness, Some(note_path.as_str()));
    assert_player_word(&harness, "音频");

    harness.model.player.queue.clear();
    harness.model.player.current_id = Some("gone".into());
    harness.sync();
    harness.flush();
    assert_player_word(&harness, "媒体");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 当前队列是 `Popover`：点触发器发 `QueueToggled(true)`，播放条按开着重建后面板留着、
/// 不因重建自己关上；点外面由框架收起，发 `QueueToggled(false)`。
#[test]
fn the_queue_popover_writes_its_open_state_back() {
    let mut harness = ShellHarness::mount(scene());
    settle(&mut harness);
    show_cover(&mut harness, None);
    let trigger = harness.keyed("player-queue").expect("当前队列");
    let (x, y) = harness.center(trigger);
    let messages = harness.click_messages(x, y);
    let toggled = |messages: &[crate::shell::ShellMessage]| {
        messages
            .iter()
            .filter_map(|message| match message {
                crate::shell::ShellMessage::Player(
                    crate::shell::player::PlayerMessage::QueueToggled(open),
                ) => Some(*open),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(toggled(&messages), vec![true], "点触发器打开队列");
    for message in messages {
        harness.apply(message);
    }
    settle(&mut harness);
    assert!(harness.model.player.queue_open, "重建后队列仍开着");
    let row = harness.keyed("player-queue-now").expect("队列里的当前项");
    let bounds = harness
        .document()
        .context()
        .world()
        .layout_box(row)
        .expect("队列行的布局盒");
    assert!(bounds.width > 0.0 && bounds.height > 0.0, "队列行排出来了");

    let messages = harness.click_messages(4.0, 4.0);
    assert_eq!(toggled(&messages), vec![false], "点外面收起队列");
    for message in messages {
        harness.apply(message);
    }
    settle(&mut harness);
    assert!(!harness.model.player.queue_open);
    assert!(harness.keyed("player-queue-popover").is_none(), "队列关上");
}

/// 队列开着时换当前播放、增减条目：弹层、留下的行和播放条都是原来的节点，只有变了的行增删。
#[test]
fn switching_items_keeps_the_open_queue_and_its_rows() {
    let mut harness = ShellHarness::mount(scene());
    settle(&mut harness);
    let queue = |ids: &[&str]| {
        ids.iter()
            .map(|id| item(id, None, "ready", "audio"))
            .collect::<Vec<_>>()
    };
    harness.model.player.queue = queue(&["a", "b"]);
    harness.model.player.current_id = Some("a".into());
    harness.model.player.queue_open = true;
    harness.sync();
    harness.flush();
    let kept = ["player-card", "player-queue-popover", "player-queue-b"];
    let before = kept.map(|key| harness.keyed(key).unwrap_or_else(|| panic!("没有 {key}")));
    let remounts = harness.view_stats().remounts;

    harness.model.player.queue = queue(&["b", "c"]);
    harness.model.player.current_id = Some("b".into());
    harness.model.player.session.status = "playing".into();
    harness.sync();
    harness.flush();
    assert_eq!(
        kept.map(|key| harness.keyed(key).expect("节点还在")),
        before
    );
    assert!(harness.keyed("player-queue-a").is_none(), "移走的行摘掉");
    assert!(harness.keyed("player-queue-c").is_some(), "新加的行建出来");
    assert_eq!(texts_under(&harness, "player-queue-count"), ["2 项"]);
    assert!(harness.find("暂停").is_some(), "播放按钮换成暂停");
    assert_eq!(harness.view_stats().remounts, remounts, "不重挂任何内容");
    harness.assert_same_as_fresh_mount();
}

/// 换上当前这一条并重画播放条。队列保持关闭。
fn show_cover(harness: &mut ShellHarness, thumb: Option<&str>) {
    harness.model.player.queue = vec![item("now", thumb, "ready", "audio")];
    harness.model.player.current_id = Some("now".into());
    harness.model.player.queue_open = false;
    harness.model.player.session.status = "paused".into();
    harness.sync();
    harness.flush();
}

fn assert_player_image(harness: &ShellHarness, url: &str) {
    assert_player_box(harness);
    assert_eq!(
        painted(harness, "player-cover").as_deref(),
        Some(url),
        "封面应画这张本地图"
    );
    assert!(
        texts_under(harness, "player-cover").is_empty(),
        "有图时不写类型字"
    );
    assert_eq!(
        opacity(harness, "player-cover"),
        None,
        "可播放条目的封面不另淡"
    );
    let path = assembly(harness, "player-cover");
    assert!(
        !path.contains("player-queue-popover"),
        "封面应在播放条上，实际 {path}"
    );
}

fn assert_player_word(harness: &ShellHarness, word: &str) {
    assert_player_box(harness);
    assert!(
        painted(harness, "player-cover").is_none(),
        "没有可读图片时不应出现像素"
    );
    assert_eq!(
        texts_under(harness, "player-cover"),
        vec![word.to_string()],
        "应写类型字 {word}"
    );
}

fn assert_player_box(harness: &ShellHarness) {
    let id = harness.keyed("player-cover").expect("没有 player-cover");
    let box_ = harness
        .document()
        .context()
        .world()
        .layout_box(id)
        .expect("player-cover 没有布局");
    assert!(
        (box_.width - 58.0).abs() < 0.5 && (box_.height - 58.0).abs() < 0.5,
        "播放条封面应是 58px，实际 {}x{}",
        box_.width,
        box_.height
    );
}

fn assembly(harness: &ShellHarness, key: &str) -> String {
    let id = harness.keyed(key).unwrap_or_else(|| panic!("没有 {key}"));
    harness
        .document()
        .context()
        .assembly_path(id)
        .unwrap_or_default()
}

fn cover_key(id: &str) -> String {
    format!(
        "player-queue-cover-{}",
        crate::shell::player_view::key_part(id)
    )
}

fn assert_image(harness: &ShellHarness, id: &str, url: &str, faded: bool) {
    let key = cover_key(id);
    in_queue(harness, &key);
    assert_eq!(
        painted(harness, &key).as_deref(),
        Some(url),
        "{id} 应画这张图"
    );
    assert!(
        texts_under(harness, &key).is_empty(),
        "{id} 有图时不再写类型字"
    );
    assert_side(harness, &key);
    let fade = opacity(harness, &key);
    if faded {
        assert_eq!(
            fade,
            Some(crate::theme_map::tiers::DISABLED_OPACITY),
            "{id} 不可播放时应按停用档把这张图淡一次"
        );
    } else {
        assert_eq!(fade, None, "{id} 可播放的封面不应再淡");
    }
}

fn assert_type_word(harness: &ShellHarness, id: &str) {
    let key = cover_key(id);
    in_queue(harness, &key);
    assert!(
        painted(harness, &key).is_none(),
        "{id} 没有可读图片时不应出现像素"
    );
    assert_eq!(
        texts_under(harness, &key),
        vec!["音频".to_string()],
        "{id} 应仍写类型字"
    );
    assert_side(harness, &key);
}

fn assert_side(harness: &ShellHarness, key: &str) {
    let id = harness.keyed(key).unwrap_or_else(|| panic!("没有 {key}"));
    let box_ = harness
        .document()
        .context()
        .world()
        .layout_box(id)
        .unwrap_or_else(|| panic!("{key} 没有布局"));
    assert!(
        (box_.width - 40.0).abs() < 0.5 && (box_.height - 40.0).abs() < 0.5,
        "{key} 应是 40px，实际 {}x{}",
        box_.width,
        box_.height
    );
}

fn in_queue(harness: &ShellHarness, key: &str) {
    let id = harness.keyed(key).unwrap_or_else(|| panic!("没有 {key}"));
    let path = harness
        .document()
        .context()
        .assembly_path(id)
        .unwrap_or_default();
    assert!(
        path.contains("player-queue-popover"),
        "{key} 应画在队列浮层里，实际 {path}"
    );
}

/// 这一格已经画上的内容图。没有内容图就是没画像素。
fn painted(harness: &ShellHarness, key: &str) -> Option<String> {
    let id = harness.keyed(key).unwrap_or_else(|| panic!("没有 {key}"));
    let style = harness
        .document()
        .context()
        .world()
        .node_style(id)
        .unwrap_or_else(|| panic!("{key} 没有样式"));
    assert!(style.painter.is_none(), "{key} 不应另画一层像素");
    match &style.layout.paint.content_image {
        Some(nana_ui_core::BackgroundImage::Url { url, fit, .. }) => {
            assert_eq!(
                *fit,
                nana_ui_core::BackgroundImageFit::Cover,
                "{key} 应按 cover 铺满"
            );
            Some(url.clone())
        }
        None => None,
        _ => panic!("{key} 的封面不是解码出的本地图"),
    }
}

fn opacity(harness: &ShellHarness, key: &str) -> Option<f32> {
    let id = harness.keyed(key).unwrap_or_else(|| panic!("没有 {key}"));
    harness
        .document()
        .context()
        .world()
        .node_style(id)
        .and_then(|style| style.layout.opacity)
}

fn texts_under(harness: &ShellHarness, key: &str) -> Vec<String> {
    let id = harness.keyed(key).unwrap_or_else(|| panic!("没有 {key}"));
    let world = harness.document().context().world();
    let mut pending = vec![id];
    let mut texts = Vec::new();
    while let Some(current) = pending.pop() {
        if let Some(text) = world.text(current) {
            let text = text.to_string();
            if !text.is_empty() {
                texts.push(text);
            }
        }
        let children = world
            .node(current)
            .map(|node| node.children.to_vec())
            .unwrap_or_default();
        pending.extend(children);
    }
    texts
}

/// 队列浮层里所有内容图，用来确认没有多出来的像素。
fn popover_images(harness: &ShellHarness) -> Vec<String> {
    let root = harness.keyed("player-queue-popover").expect("队列浮层");
    let world = harness.document().context().world();
    let mut pending = vec![root];
    let mut images = Vec::new();
    while let Some(current) = pending.pop() {
        if let Some(style) = world.node_style(current) {
            if let Some(nana_ui_core::BackgroundImage::Url { url, .. }) =
                &style.layout.paint.content_image
            {
                images.push(url.clone());
            }
        }
        let children = world
            .node(current)
            .map(|node| node.children.to_vec())
            .unwrap_or_default();
        pending.extend(children);
    }
    images
}

fn item(id: &str, thumb: Option<&str>, status: &str, class: &str) -> QueueItem {
    QueueItem {
        id: id.into(),
        playlist_id: "list".into(),
        asset_id: "asset".into(),
        path: format!("music/{id}.mp3"),
        filename: format!("{id}.mp3"),
        extension: "mp3".into(),
        status: status.into(),
        status_reason: (status != "ready").then(|| "未就绪".into()),
        transient: true,
        player_type_id: "momobako.playlist.audio".into(),
        player_label: "音频".into(),
        file_class: class.into(),
        thumbnail_path: thumb.map(str::to_string),
        is_virtual: false,
        local_absolute_path: None,
    }
}

fn scene() -> crate::shell::ShellViewModel {
    let mut model = crate::shell::acceptance_gap_models()
        .into_iter()
        .find(|(name, _)| *name == "files-multi-select")
        .expect("没有 files-multi-select")
        .1;
    // 完整的播放条在预览页，有正在播放的条目才放。
    model.reduce(crate::shell::ShellMessage::SelectFile {
        path: "notes/page.pdf".into(),
        asset_id: None,
    });
    model.player.current_id = Some("gone".into());
    model
}

fn settle(harness: &mut ShellHarness) {
    for _ in 0..6 {
        harness.flush();
        for message in harness.take_messages() {
            harness.apply(message);
        }
    }
    harness.flush();
}

/// 写成一张纯色 PNG。颜色要能在解码结果里对上。
fn write_png(dir: &std::path::Path, name: &str, color: [u8; 4]) -> String {
    let path = dir.join(name);
    image::RgbaImage::from_pixel(8, 8, image::Rgba(color))
        .save(&path)
        .unwrap_or_else(|error| panic!("写入 {name}：{error}"));
    path.to_string_lossy().into_owned()
}

/// 用和封面同一套解码、编码，把文件收成 data URL，并核对像素就是写进去的那张。
fn encoded(path: &str, color: [u8; 4]) -> String {
    let frame = crate::shell::decode_thumbnail_file(path)
        .unwrap_or_else(|error| panic!("测试图解不开：{error}"));
    assert_eq!(&frame.rgba[..4], &color, "封面左上角不是写进文件的颜色");
    crate::shell::inspect::rgba_png_data_url(frame.width, frame.height, &frame.rgba)
        .expect("测试图能编码")
}
