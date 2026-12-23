//! 会话本身：缓冲上限、主时钟、跳转代次、暂停和结束、没有声卡、线程收尾。

use super::*;

/// 声音队列最多 2 秒，画面队列最多 1 秒且不超过字节上限；一帧就超限的画面也能放进空队。
#[test]
fn queues_never_grow_past_their_limits() {
    let mut state = State::new(MediaInfo {
        audio: Some(FORMAT),
        ..MediaInfo::default()
    });
    let audio: &mut AudioQueue = &mut state.audio;
    assert_eq!(audio.push(&[1; 1_500]), 1_500);
    assert_eq!(audio.push(&[2; 1_500]), 500, "只收到两秒为止");
    assert_eq!(audio.push_silence(1), 0);
    assert_eq!(audio.end_us(), AUDIO_LIMIT_US);
    assert_eq!(audio.take(500), [1; 500]);
    assert_eq!((audio.front_us(), audio.room()), (500_000, 500));

    let mut video = VideoQueue::default();
    let mut at = 0;
    while video.push(frame(at, 8)).is_ok() {
        at += FRAME_US;
    }
    assert_eq!((video.span_us(), video.len()), (VIDEO_LIMIT_US, 20));

    let mut video = VideoQueue::default();
    let half = VIDEO_BYTE_LIMIT / 2 + 1;
    assert!(video.push(frame(0, VIDEO_BYTE_LIMIT + 1)).is_ok());
    assert!(video.push(frame(FRAME_US, 1)).is_err());
    let mut video = VideoQueue::default();
    assert!(video.push(frame(0, half)).is_ok());
    assert!(video.push(frame(FRAME_US, half)).is_err());
    assert_eq!(video.bytes(), half);
}

/// 十小时的文件停在开头：解码线程填满缓冲就停手，不接着往前读。
#[test]
fn a_long_file_only_fills_the_buffers() {
    let script = Arc::new(Script::new(10 * 3_600_000, true, true));
    let stream = start(&script, None);
    assert_eq!(stream.status().duration_ms, Some(10 * 3_600_000));
    wait_until("缓冲填满", || {
        let (audio, video, _) = stream.buffered();
        audio == 2_000 && video >= VIDEO_LIMIT_US
    });
    let reads = script.audio_reads.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(script.audio_reads.load(Ordering::SeqCst), reads);
    assert!(reads <= 21, "两秒的缓冲只该读二十来段：{reads}");
    let (audio, video, _) = stream.buffered();
    assert_eq!((audio, video), (2_000, VIDEO_LIMIT_US));
}

/// 位置跟着声卡报的已播放采样数走，声卡停住时最多往前补 60 毫秒；画面按这个位置换。
#[test]
fn the_sound_card_is_the_master_clock() {
    let script = Arc::new(Script::new(60_000, true, true));
    let card = Arc::new(Card::default());
    let mut stream = start(&script, Some(&card));
    assert_eq!(card.opened.load(Ordering::SeqCst), 0, "没播放时不占用声卡");
    assert_eq!(
        stream.next_frame().map(|frame| frame.start_us),
        Some(0),
        "停着也先给出第一帧"
    );
    assert!(stream.next_frame().is_none(), "没到换画面的时候");
    stream.play().expect("播放");
    wait_until("声卡开始放", || card.running.load(Ordering::SeqCst));
    std::thread::sleep(Duration::from_millis(150));
    let position = stream.status().position_ms;
    assert!(position <= 60, "声卡没往前走，位置不能自己跑：{position}");

    // 一次喂 200 毫秒，像真声卡那样边放边补。
    for played in (100..=1_000).step_by(100) {
        card.played.store(played, Ordering::SeqCst);
        wait_until("声卡补上数据", || {
            card.written.lock().expect("样本").len() as u64 >= played + 100
        });
    }
    wait_until("位置跟上声卡", || {
        stream.status().position_ms >= 1_000
    });
    let position = stream.status().position_ms;
    assert!(position <= 1_060, "{position}");
    let shown = stream.next_frame().expect("换画面");
    assert_eq!(shown.start_us, 1_000_000);
    let written = card.written.lock().expect("样本").clone();
    assert!(
        written
            .iter()
            .enumerate()
            .all(|(at, sample)| *sample as usize == at),
        "声音首尾相接，不丢不重"
    );
}

/// 没有声卡和打不开声卡都按系统时间走，声音跟着丢掉，解码能一直走到结尾。
#[test]
fn playback_runs_on_system_time_without_a_sound_card() {
    let missing = Arc::new(Card::default());
    missing.missing.store(true, Ordering::SeqCst);
    for card in [None, Some(&missing)] {
        let script = Arc::new(Script::new(400, true, true));
        let mut stream = start(&script, card);
        let begun = Instant::now();
        stream.play().expect("播放");
        wait_until("放到结尾", || stream.status().finished);
        assert!(begun.elapsed() >= Duration::from_millis(400), "不能跑快");
        assert_eq!(stream.status().position_ms, 400);
        assert_eq!(stream.status().error, None);
    }
    assert_eq!(missing.opened.load(Ordering::SeqCst), 1, "两秒内不反复试");
}

/// 只有画面时按系统时间走。
#[test]
fn a_silent_video_follows_system_time() {
    let script = Arc::new(Script::new(300, false, true));
    let mut stream = start(&script, None);
    assert!(!stream.has_audio());
    stream.play().expect("播放");
    let mut frames = Vec::new();
    wait_until("放到结尾", || {
        frames.extend(stream.next_frame().map(|frame| frame.start_us));
        stream.status().finished
    });
    assert_eq!(frames.first(), Some(&0));
    assert!(frames.is_sorted(), "{frames:?}");
    assert!(frames.len() >= 3, "{frames:?}");
}

/// 播放中拔掉设备：重新打开接着放，位置不倒退，声音从当前位置附近接上。
#[test]
fn a_lost_device_is_reopened() {
    let script = Arc::new(Script::new(60_000, true, false));
    let card = Arc::new(Card::default());
    let mut stream = start(&script, Some(&card));
    stream.play().expect("播放");
    wait_until("声卡开始放", || card.running.load(Ordering::SeqCst));
    card.played.store(200, Ordering::SeqCst);
    wait_until("位置跟上声卡", || stream.status().position_ms >= 200);
    let before = stream.status().position_ms;
    card.unplugged.store(true, Ordering::SeqCst);
    wait_until("重新打开", || card.opened.load(Ordering::SeqCst) == 2);
    wait_until("接着写声音", || card.first_sample().is_some());
    assert_eq!(card.closed.load(Ordering::SeqCst), 1);
    let resumed = card.first_sample().expect("样本") as u64;
    assert!(
        (before..=before + 400).contains(&resumed),
        "从 {resumed} 接上，断开前在 {before}"
    );
    assert!(stream.status().position_ms >= before);
}

/// 旧跳转还没做完时又跳了一次：旧位置解出来的画面和声音一样都不会出现。
#[test]
fn a_newer_seek_wins_over_the_one_in_flight() {
    let script = Arc::new(Script::new(60_000, true, true));
    let card = Arc::new(Card::default());
    let mut stream = start(&script, Some(&card));
    script.hold_seek.store(true, Ordering::SeqCst);
    stream.seek(10_000).expect("第一次跳转");
    assert_eq!(stream.status().position_ms, 10_000, "位置马上到新的地方");
    assert_eq!(stream.buffered(), (0, 0, 0), "旧内容马上清空");
    assert!(stream.awaiting_frame());
    wait_until("解码器开始第一次跳转", || {
        script.seeks.lock().expect("记录").len() == 1
    });
    stream.seek(40_330).expect("第二次跳转");
    script.hold_seek.store(false, Ordering::SeqCst);
    wait_until("新位置的画面", || {
        stream.buffered().1 >= VIDEO_LIMIT_US
    });
    let shown = stream.next_frame().expect("画面");
    assert_eq!(shown.start_us, 40_300_000, "正好盖住目标的那一帧");
    assert!(!stream.awaiting_frame());
    assert_eq!(stream.status().position_ms, 40_330);
    assert_eq!(
        *script.seeks.lock().expect("记录"),
        [10_000_000, 40_330_000]
    );
    stream.play().expect("播放");
    wait_until("声卡收到声音", || card.first_sample().is_some());
    assert_eq!(card.first_sample(), Some(330), "从 40.330 秒的样本开始");
}

/// 播放中跳转：声卡里还没放的旧声音丢掉，从新位置重新计数。
#[test]
fn seeking_while_playing_restarts_the_sound_card() {
    let script = Arc::new(Script::new(60_000, true, false));
    let card = Arc::new(Card::default());
    let mut stream = start(&script, Some(&card));
    stream.play().expect("播放");
    wait_until("声卡开始放", || card.running.load(Ordering::SeqCst));
    stream.seek(5_000).expect("跳转");
    wait_until("新位置的声音", || card.first_sample() == Some(5_000));
    wait_until("接着放", || card.running.load(Ordering::SeqCst));
    card.played.store(100, Ordering::SeqCst);
    wait_until("位置从新位置往前走", || {
        stream.status().position_ms >= 5_100
    });
    assert!(stream.status().position_ms <= 5_160);
}

/// 暂停停住声卡和位置，接着放不补暂停的时间；音量立刻送到声卡，重新打开时沿用。
#[test]
fn pausing_holds_the_position_and_volume_reaches_the_card() {
    let script = Arc::new(Script::new(60_000, true, false));
    let card = Arc::new(Card::default());
    let mut stream = start(&script, Some(&card));
    stream.set_volume(0.4).expect("音量");
    stream.play().expect("播放");
    wait_until("声卡开始放", || card.running.load(Ordering::SeqCst));
    assert_eq!(*card.volumes.lock().expect("音量"), [0.4]);
    card.played.store(150, Ordering::SeqCst);
    wait_until("位置跟上声卡", || stream.status().position_ms >= 150);
    stream.pause().expect("暂停");
    wait_until("声卡停下", || !card.running.load(Ordering::SeqCst));
    let held = stream.status().position_ms;
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(stream.status().position_ms, held);
    assert!(held <= 210, "{held}");
    stream.set_volume(0.8).expect("暂停时改音量");
    wait_until("音量送到声卡", || {
        card.volumes.lock().expect("音量").last() == Some(&0.8)
    });
    stream.play().expect("接着放");
    wait_until("声卡接着放", || card.running.load(Ordering::SeqCst));
    assert!(stream.status().position_ms <= held + 60);
}

/// 声卡还没把最后一段放完时不算结束；放完了才结束，位置正好在结尾。
#[test]
fn playback_ends_after_the_card_has_played_everything() {
    let script = Arc::new(Script::new(300, true, false));
    let card = Arc::new(Card::default());
    let mut stream = start(&script, Some(&card));
    stream.play().expect("播放");
    wait_until("声卡开始放", || card.running.load(Ordering::SeqCst));
    card.played.store(150, Ordering::SeqCst);
    wait_until("都写进声卡", || {
        card.written.lock().expect("样本").len() == 300
    });
    std::thread::sleep(Duration::from_millis(80));
    assert!(!stream.status().finished, "还有 150 毫秒没放");
    card.played.store(300, Ordering::SeqCst);
    wait_until("结束", || stream.status().finished);
    assert_eq!(stream.status().position_ms, 300);
}

/// 跳到结尾以后直接结束，再跳回来还能放。
#[test]
fn seeking_to_the_end_finishes_and_can_come_back() {
    let script = Arc::new(Script::new(1_000, true, true));
    let mut stream = start(&script, None);
    stream.play().expect("播放");
    stream.seek(9_000).expect("跳过结尾");
    assert_eq!(stream.status().position_ms, 1_000);
    wait_until("结束", || stream.status().finished);
    assert!(!stream.awaiting_frame(), "没有画面可等");
    stream.pause().expect("暂停");
    stream.seek(500).expect("跳回来");
    assert!(!stream.status().finished);
    wait_until("画面", || {
        stream
            .next_frame()
            .is_some_and(|frame| frame.start_us == 500_000)
    });
}

/// 中途解不下去：前面解出来的放完，再给出原因。视频只坏了音轨时画面接着放完，不算失败。
#[test]
fn a_broken_track_plays_what_was_decoded_first() {
    let mut script = Script::new(1_000, true, false);
    script.audio_breaks_at = Some(200_000);
    let mut stream = start(&Arc::new(script), None);
    stream.play().expect("播放");
    assert_eq!(stream.status().error, None);
    wait_until("放完已经解出的", || stream.status().finished);
    let status = stream.status();
    assert_eq!(status.position_ms, 200);
    assert_eq!(status.error.as_deref(), Some("音轨坏了"));

    let mut script = Script::new(400, true, true);
    script.audio_breaks_at = Some(100_000);
    let mut stream = start(&Arc::new(script), None);
    stream.play().expect("播放");
    wait_until("画面放完", || stream.status().finished);
    let status = stream.status();
    assert_eq!((status.position_ms, status.error), (400, None));
}

/// 一开头就解不出东西时打开失败，由后备播放器接手；解码器 panic 也只是打开失败。
#[test]
fn opening_fails_when_nothing_decodes() {
    let mut script = Script::new(1_000, true, false);
    script.audio_breaks_at = Some(0);
    let script = Arc::new(script);
    let error = StreamHandle::start(
        Box::new({
            let script = script.clone();
            move || Ok(Box::new(FakeDecoder::new(script)) as Box<dyn StreamDecoder>)
        }),
        None,
    )
    .expect_err("解不出");
    assert_eq!(error, "音轨坏了");
    wait_until("解码器放掉", || script.dropped.load(Ordering::SeqCst));

    let error =
        StreamHandle::start(Box::new(|| panic!("解码器内部错误")), None).expect_err("panic");
    assert_eq!(error, "解码器中途出错");
}

/// 放掉最后一个句柄：不等线程就返回，声卡关掉，两个线程随后都退出。解码器正卡在慢速读取里也一样。
#[test]
fn dropping_the_handle_ends_both_threads_without_waiting() {
    let script = Arc::new(Script::new(60_000, true, true));
    let card = Arc::new(Card::default());
    let mut stream = start(&script, Some(&card));
    stream.play().expect("播放");
    wait_until("声卡开始放", || card.running.load(Ordering::SeqCst));
    let threads = stream.threads();
    assert_eq!(threads.len(), 2);
    script.hold_seek.store(true, Ordering::SeqCst);
    stream.seek(30_000).expect("跳转");
    wait_until("解码器卡在跳转里", || {
        !script.seeks.lock().expect("记录").is_empty()
    });
    let other = stream.clone();
    drop(stream);
    assert!(!threads[1].is_finished(), "还有一个句柄时不停");
    let begun = Instant::now();
    drop(other);
    assert!(begun.elapsed() < Duration::from_millis(100), "不等线程");
    wait_until("声卡关掉", || card.closed.load(Ordering::SeqCst) == 1);
    script.hold_seek.store(false, Ordering::SeqCst);
    join(threads);
    assert!(script.dropped.load(Ordering::SeqCst));
}

/// 暂停、放完以后线程都在等，放掉时照样退出。
#[test]
fn idle_threads_end_too() {
    for length in [60_000, 100] {
        let script = Arc::new(Script::new(length, true, true));
        let mut stream = start(&script, None);
        if length == 100 {
            stream.play().expect("播放");
            wait_until("放完", || stream.status().finished);
        }
        let threads = stream.threads();
        drop(stream);
        join(threads);
    }
}

/// 声卡少报最后几帧、停住不动时，过一会儿也算放完，不会永远停在最后一首。
#[test]
fn a_card_that_under_reports_the_tail_still_ends() {
    let script = Arc::new(Script::new(300, true, false));
    let card = Arc::new(Card::default());
    let mut stream = start(&script, Some(&card));
    stream.play().expect("播放");
    wait_until("声卡开始放", || card.running.load(Ordering::SeqCst));
    card.played.store(150, Ordering::SeqCst);
    wait_until("都写进声卡", || {
        card.written.lock().expect("样本").len() == 300
    });
    card.played.store(299, Ordering::SeqCst);
    wait_until("结束", || stream.status().finished);
}
