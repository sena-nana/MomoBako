//! 流式会话接进播放条和预览页：装载、控制、换画面、自动下一首、停止和失败。

use super::*;
use crate::frame_clock::FrameStep;
use crate::shell::player::{LoadedItem, PlayerEffect, PlayerMessage, QueueItem};
use crate::shell::{FilesEffect, InspectMessage, ShellMessage, ShellViewModel, SourcePrep};

fn queue_item(id: &str, extension: &str) -> QueueItem {
    QueueItem {
        id: id.into(),
        playlist_id: "pl".into(),
        asset_id: format!("asset-{id}"),
        path: format!("{id}.{extension}"),
        filename: format!("{id}.{extension}"),
        extension: extension.into(),
        status: "ready".into(),
        status_reason: None,
        transient: false,
        player_type_id: "momobako.playlist.wav".into(),
        player_label: "WAV".into(),
        file_class: "audio".into(),
        thumbnail_path: None,
        is_virtual: false,
        local_absolute_path: None,
    }
}

fn send(model: &mut ShellViewModel, message: PlayerMessage) {
    model.reduce(ShellMessage::Player(message));
}

/// 点播放一条并把流式会话当作装载结果送回，和 `dispatch::player` 一样。
fn load(model: &mut ShellViewModel, id: &str, stream: &StreamHandle) {
    send(model, PlayerMessage::PlayItem { item_id: id.into() });
    answer(model, id, stream);
}

/// 回答最近一次装载请求。
fn answer(model: &mut ShellViewModel, id: &str, stream: &StreamHandle) {
    let generation = model
        .player
        .take_effects()
        .into_iter()
        .find_map(|effect| match effect {
            PlayerEffect::LoadItem {
                item_id,
                generation,
                ..
            } if item_id == id => Some(generation),
            _ => None,
        })
        .expect("装载请求");
    send(
        model,
        PlayerMessage::ItemLoaded {
            item_id: id.into(),
            generation,
            still: false,
            result: Ok(LoadedItem::Stream(parts(stream))),
            prep: SourcePrep::default(),
        },
    );
}

fn tick(model: &mut ShellViewModel) {
    crate::shell::poll_timers(model, FrameStep::millis(33));
}

fn model_with(items: Vec<QueueItem>) -> ShellViewModel {
    let mut model = ShellViewModel::default();
    model.player.repo_id = Some("repo".into());
    model.player.queue = items;
    model
}

/// 播放条的播放、暂停、跳转和音量都落到流式会话上，进度抄自它的时钟而不是帧步长。
#[test]
fn the_player_bar_drives_the_stream() {
    let script = Arc::new(Script::new(60_000, true, false));
    let card = Arc::new(Card::default());
    let stream = start(&script, Some(&card));
    let mut model = model_with(vec![queue_item("a", "wav")]);
    model.player.session.volume = 0.3;
    load(&mut model, "a", &stream);
    let session = &model.player.session;
    assert_eq!(session.status, "playing");
    assert_eq!(session.duration_ms, Some(60_000));
    assert!(session.can_seek && session.can_volume);
    wait_until("声卡开始放", || card.running.load(Ordering::SeqCst));
    assert_eq!(*card.volumes.lock().expect("音量"), [0.3], "沿用原来的音量");

    for _ in 0..100 {
        tick(&mut model);
    }
    assert!(
        model.player.session.current_time_ms <= 60,
        "声卡没走，进度不跟帧步长走"
    );
    card.played.store(200, Ordering::SeqCst);
    wait_until("进度跟上声卡", || {
        tick(&mut model);
        model.player.session.current_time_ms >= 200
    });

    send(&mut model, PlayerMessage::SetVolume(0.7));
    wait_until("音量送到声卡", || {
        card.volumes.lock().expect("音量").last() == Some(&0.7)
    });
    send(&mut model, PlayerMessage::Seek(30_000));
    assert_eq!(model.player.session.current_time_ms, 30_000);
    wait_until("新位置的声音", || card.first_sample() == Some(0));
    send(&mut model, PlayerMessage::SetPlaying(false));
    assert_eq!(model.player.session.status, "paused");
    wait_until("声卡停下", || !card.running.load(Ordering::SeqCst));
}

/// 放完自动下一首，旧会话的线程退出；停止也一样。
#[test]
fn the_end_advances_and_switching_releases_the_stream() {
    let first = start(&Arc::new(Script::new(150, true, false)), None);
    let second = start(&Arc::new(Script::new(60_000, true, false)), None);
    let mut model = model_with(vec![queue_item("a", "wav"), queue_item("b", "wav")]);
    load(&mut model, "a", &first);
    let threads = first.threads();
    drop(first);
    wait_until("切到下一首", || {
        tick(&mut model);
        model.player.current_id.as_deref() == Some("b")
    });
    assert_eq!(model.player.session.status, "loading");
    join(threads);

    answer(&mut model, "b", &second);
    assert_eq!(model.player.session.status, "playing");
    let threads = second.threads();
    drop(second);
    send(
        &mut model,
        PlayerMessage::Stop {
            repo_id: None,
            clear_stored: false,
        },
    );
    join(threads);
}

/// 装载期间换了曲：晚到的旧会话不装，直接收尾。
#[test]
fn a_late_stream_is_dropped() {
    let late = start(&Arc::new(Script::new(60_000, true, false)), None);
    let mut model = model_with(vec![queue_item("a", "wav"), queue_item("b", "wav")]);
    send(
        &mut model,
        PlayerMessage::PlayItem {
            item_id: "a".into(),
        },
    );
    let effects = model.player.take_effects();
    send(
        &mut model,
        PlayerMessage::PlayItem {
            item_id: "b".into(),
        },
    );
    model.player.requeue_effects(effects);
    let threads = late.threads();
    answer(&mut model, "a", &late);
    drop(late);
    assert_eq!(model.player.session.status, "loading");
    join(threads);
}

/// 恢复会话时等着的位置，装好以后直接跳过去。
#[test]
fn a_restored_position_is_applied_to_the_stream() {
    let script = Arc::new(Script::new(60_000, true, false));
    let stream = start(&script, None);
    let mut model = model_with(vec![queue_item("a", "wav")]);
    send(
        &mut model,
        PlayerMessage::PlayItem {
            item_id: "a".into(),
        },
    );
    model.player.wants_playing = false;
    model.player.resume = Some(("a".into(), 12_000));
    answer(&mut model, "a", &stream);
    assert_eq!(model.player.session.status, "paused");
    assert_eq!(stream.status().position_ms, 12_000);
}

/// 中途解不下去：放完已经解出的部分以后写明原因，不跳到下一项；再按播放会重新装载。
#[test]
fn a_mid_file_failure_reaches_the_player_bar() {
    let mut script = Script::new(1_000, true, false);
    script.audio_breaks_at = Some(100_000);
    let stream = start(&Arc::new(script), None);
    let mut model = model_with(vec![queue_item("a", "wav"), queue_item("b", "wav")]);
    load(&mut model, "a", &stream);
    wait_until("失败写进会话", || {
        tick(&mut model);
        model.player.session.status == "failed"
    });
    assert_eq!(model.player.session.error.as_deref(), Some("音轨坏了"));
    assert_eq!(model.player.current_id.as_deref(), Some("a"));
    send(&mut model, PlayerMessage::SetPlaying(true));
    assert_eq!(model.player.session.status, "loading");
}

fn preview(model: &mut ShellViewModel, path: &str, stream: &StreamHandle) {
    let generation = model.inspect.generation;
    model.reduce(ShellMessage::Inspect(InspectMessage::StreamLoaded {
        path: path.into(),
        generation,
        parts: parts(stream),
        prep: SourcePrep::default(),
    }));
}

/// 正要预览 `clip.mp4`，有能播它的插件。
fn video_model() -> ShellViewModel {
    let mut model = ShellViewModel::default();
    model.player.candidates = vec![crate::shell::player::PlayerCandidate {
        plugin_id: "test.video".into(),
        player_type_id: "test.video".into(),
        capability_id: None,
        label: "视频".into(),
        file_class: "video".into(),
        extensions: vec!["mp4".into()],
        supports_seek: true,
        supports_volume: true,
    }];
    model.workspace.active_repo_id = Some("repo".into());
    model.inspect.target_path = Some("clip.mp4".into());
    model.inspect.facts.extension = "mp4".into();
    model
}

/// 预览视频：装好就有第一帧；暂停着跳转时旧画面留到新画面解出来，期间一直要帧；离开预览页时没有声音的视频停下。
#[test]
fn a_previewed_video_shows_frames_from_the_stream() {
    let stream = start(&Arc::new(Script::new(60_000, false, true)), None);
    let mut model = video_model();
    preview(&mut model, "clip.mp4", &stream);
    assert!(
        model
            .player
            .video_stream()
            .is_some_and(|shown| shown.same_session(&stream)),
        "预览接管播放条"
    );
    assert_eq!(
        model.inspect.preview_token.as_deref(),
        Some("video:clip.mp4:0:2")
    );
    assert!(!crate::shell::awaiting_stream_frame(&model));

    send(&mut model, PlayerMessage::Seek(20_000));
    assert!(model.inspect.preview_pixels.is_some(), "旧画面留着");
    wait_until("新位置的画面", || {
        tick(&mut model);
        model.inspect.preview_token.as_deref() == Some("video:clip.mp4:20000:2")
    });
    assert!(!crate::shell::awaiting_stream_frame(&model));

    // 藏起画面再回来：没到换帧的时候也要画出当前这一帧。
    model.inspect.preview_pixels = None;
    model.inspect.preview_token = None;
    crate::shell::inspect::sync_preview_frame(&mut model);
    assert_eq!(
        model.inspect.preview_token.as_deref(),
        Some("video:clip.mp4:20000:2")
    );

    send(&mut model, PlayerMessage::SetPlaying(true));
    model.player.disarm_preview_audio();
    assert_eq!(model.player.session.status, "paused");
    let held = stream.status().position_ms;
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(stream.status().position_ms, held);
}

/// 没有能播放它的插件：播放条不接管，会话收尾，预览仍画出第一帧。
#[test]
fn a_video_without_a_player_still_shows_its_first_frame() {
    let stream = start(&Arc::new(Script::new(60_000, false, true)), None);
    let mut model = ShellViewModel::default();
    model.player.candidates.clear();
    model.workspace.active_repo_id = Some("repo".into());
    model.inspect.target_path = Some("clip.mp4".into());
    model.inspect.facts.extension = "mp4".into();
    let threads = stream.threads();
    preview(&mut model, "clip.mp4", &stream);
    drop(stream);
    assert!(model.player.video_stream().is_none());
    assert!(model.inspect.preview_pixels.is_some());
    join(threads);
}

/// 排着的进度写入：位置和算不算看完。
fn progress(model: &mut ShellViewModel) -> Vec<(Option<u64>, bool)> {
    use crate::shell::continue_list::ProgressEffect;
    model
        .continues
        .take_effects()
        .into_iter()
        .filter_map(|effect| match effect {
            ProgressEffect::Record(request) => Some((request.position_ms, request.finished)),
            _ => None,
        })
        .collect()
}

/// 坏在中间的文件不算看完。
#[test]
fn a_broken_file_is_not_recorded_as_finished() {
    let mut script = Script::new(60_000, true, false);
    script.audio_breaks_at = Some(200_000);
    let stream = start(&Arc::new(script), None);
    let mut model = model_with(vec![queue_item("a", "wav")]);
    load(&mut model, "a", &stream);
    let mut written = Vec::new();
    wait_until("失败写进会话", || {
        tick(&mut model);
        written.extend(progress(&mut model));
        model.player.session.status == "failed"
    });
    written.extend(progress(&mut model));
    assert!(written.iter().all(|(_, finished)| !finished), "{written:?}");
}

/// 改名、移动、删除正在放的文件（或它所在的文件夹）之前先放开它；成功以后路径跟着换，从原位置接着放。
#[test]
fn renaming_the_playing_file_lets_go_of_it_first() {
    let script = Arc::new(Script::new(60_000, true, false));
    let stream = start(&script, None);
    let mut item = queue_item("a", "wav");
    item.path = "歌/a.wav".into();
    let mut model = model_with(vec![item]);
    load(&mut model, "a", &stream);
    let threads = stream.threads();
    drop(stream);
    send(&mut model, PlayerMessage::Seek(12_000));

    // 不相干的变更不打断。
    let delete = |path: &str| FilesEffect::Delete {
        repo_id: "repo".into(),
        paths: vec![path.into()],
        mode: None,
        expected: Vec::new(),
    };
    model.files.enqueue(delete("歌/a.wav2"));
    tick_reduce(&mut model);
    assert_eq!(model.player.session.status, "playing");
    model.files.take_effects();

    model.files.enqueue(FilesEffect::Rename {
        repo_id: "repo".into(),
        path: "歌".into(),
        new_name: "音乐".into(),
        expected: Vec::new(),
    });
    tick_reduce(&mut model);
    assert_eq!(model.player.session.status, "paused");
    assert!(script.dropped.load(Ordering::SeqCst), "文件已经关上");
    join(threads);

    model.files.take_effects();

    // 变更途中拖进度、按播放：记着，不装载，也不去开文件。
    send(&mut model, PlayerMessage::Seek(20_000));
    send(&mut model, PlayerMessage::SetPlaying(true));
    assert_eq!(model.player.session.status, "loading");
    assert_eq!(model.player.session.current_time_ms, 20_000);
    let effects = model.player.take_effects();
    let opens = |effect: &PlayerEffect| matches!(effect, PlayerEffect::LoadItem { .. });
    assert!(!effects.iter().any(opens), "变更还没结束");

    crate::shell::player::yield_files::settled(&mut model, "repo", true, None);
    assert_eq!(model.player.queue[0].path, "音乐/a.wav");
    let again = start(&script, None);
    answer(&mut model, "a", &again);
    assert_eq!(model.player.session.status, "playing");
    assert!(again.status().position_ms >= 20_000);
}

/// 走一遍归约收尾。
fn tick_reduce(model: &mut ShellViewModel) {
    send(model, PlayerMessage::SetVolume(0.5));
}

/// 选过的字幕和音轨在同一个文件夹里接着用，没有一样的就用默认的；别的文件夹不受影响。
#[test]
fn picked_tracks_carry_to_the_next_episode() {
    let stream = |subtitles: &[&str]| {
        let named = |name: &&str| TrackName {
            name: name.to_string(),
            note: String::new(),
        };
        let tracks = Tracks {
            subtitles: subtitles.iter().map(named).collect(),
            sounds: ["日语", "国语"].iter().map(named).collect(),
            subtitle: Some(0),
            sound: 0,
        };
        let script = Script {
            tracks,
            ..Script::new(60_000, true, true)
        };
        start(&Arc::new(script), None)
    };
    let item = |id: &str, folder: &str| QueueItem {
        path: format!("{folder}/{id}.mkv"),
        ..queue_item(id, "mkv")
    };
    let mut model = model_with(vec![
        item("a", "季一"),
        item("b", "季一"),
        item("c", "季一"),
        item("d", "季二"),
    ]);
    let chosen = |model: &ShellViewModel| {
        let tracks = model.player.tracks();
        (tracks.subtitle, tracks.sound)
    };

    load(&mut model, "a", &stream(&["简体中文", "繁体中文"]));
    assert_eq!(chosen(&model), (Some(0), 0));
    let picks = [TrackPick::Subtitle(Some(1)), TrackPick::Sound(1)];
    for pick in picks {
        send(&mut model, PlayerMessage::PickTrack(pick));
    }
    assert_eq!(chosen(&model), (Some(1), 1));

    // 次序不同也认得出；会话真的换了，不只是界面上。
    let next = stream(&["繁体中文", "简体中文", "英语"]);
    load(&mut model, "b", &next);
    assert_eq!(chosen(&model), (Some(0), 1));
    assert_eq!(next.tracks().sound, 1);
    load(&mut model, "c", &stream(&["英语"]));
    assert_eq!(chosen(&model), (Some(0), 1));
    load(&mut model, "d", &stream(&["简体中文", "繁体中文"]));
    assert_eq!(chosen(&model), (Some(0), 0));

    send(
        &mut model,
        PlayerMessage::PickTrack(TrackPick::Subtitle(None)),
    );
    load(&mut model, "a", &stream(&["简体中文"]));
    assert_eq!(chosen(&model), (Some(0), 0), "只记最近这个文件夹");
}

/// 停着换字幕：时刻没变，预览上的画面也要跟着换，连换几次都一样。
#[test]
fn a_paused_preview_repaints_for_every_subtitle() {
    let named = |name: &str| TrackName {
        name: name.into(),
        note: String::new(),
    };
    let script = Arc::new(Script {
        ready_at_once: true,
        tracks: Tracks {
            subtitles: vec![named("简体中文"), named("繁体中文")],
            subtitle: Some(0),
            ..Tracks::default()
        },
        ..Script::new(60_000, false, true)
    });
    let stream = start(&script, None);
    let mut model = video_model();
    preview(&mut model, "clip.mp4", &stream);
    let shown = |model: &ShellViewModel| {
        let pixels = model.inspect.preview_pixels.as_ref();
        pixels.map(|pixels| pixels.rgba[1])
    };
    wait_until("第一帧", || {
        tick(&mut model);
        shown(&model).is_some()
    });
    send(&mut model, PlayerMessage::SetPlaying(false));
    for (times, pick) in [(1, Some(1)), (2, None), (3, Some(0))] {
        send(
            &mut model,
            PlayerMessage::PickTrack(TrackPick::Subtitle(pick)),
        );
        wait_until("画面换了", || {
            tick(&mut model);
            shown(&model) == Some(times)
        });
    }
}
