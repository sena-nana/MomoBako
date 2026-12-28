//! 播放中换字幕和音轨：接着现在的位置放，换字幕时声音不断。

use super::*;

fn script() -> Script {
    let named = |name: &str| TrackName {
        name: name.into(),
        note: String::new(),
    };
    Script {
        tracks: Tracks {
            subtitles: vec![named("简体中文"), named("繁体中文")],
            sounds: vec![named("日语"), named("国语")],
            subtitle: Some(0),
            sound: 0,
        },
        ..Script::new(60_000, true, true)
    }
}

fn report(script: &Script, state: SubtitleState) {
    *script.subtitle.lock().expect("状态") = Some(state);
}

/// 停着换字幕：要从视频里取的先不动，取好了画面在原位重来，不定位、不断声音。
#[test]
fn a_subtitle_repaints_the_paused_picture() {
    let script = Arc::new(script());
    let mut stream = start(&script, None);
    stream.seek(5_020).expect("跳转");
    wait_until("跳过去的画面", || stream.next_frame().is_some());
    assert!(!stream.awaiting_frame());

    report(&script, SubtitleState::Preparing);
    stream.pick(TrackPick::Subtitle(Some(1)));
    assert_eq!(stream.tracks().subtitle, Some(1), "菜单马上跟着变");
    wait_until("解码器知道了", || {
        !script.selected.lock().expect("记录").is_empty()
    });
    assert!(stream.awaiting_frame(), "界面接着要画面");
    assert!(script.repaints.lock().expect("记录").is_empty());
    let reads = script.audio_reads.load(Ordering::SeqCst);

    report(&script, SubtitleState::Ready);
    let mut frame = None;
    wait_until("新的画面", || {
        frame = stream.next_frame();
        frame.is_some()
    });
    assert_eq!(frame.map(|frame| frame.start_us), Some(5_000_000));
    assert!(!stream.awaiting_frame());
    assert_eq!(*script.repaints.lock().expect("记录"), [5_020_000]);
    assert_eq!(script.seeks.lock().expect("记录").len(), 1);
    assert_eq!(script.audio_reads.load(Ordering::SeqCst), reads);
    assert_eq!(stream.status().position_ms, 5_020);
}

/// 放着换字幕：声卡不停、写进去的声音首尾相接。
#[test]
fn a_subtitle_change_keeps_the_sound_going() {
    let script = Arc::new(script());
    let card = Arc::new(Card::default());
    let mut stream = start(&script, Some(&card));
    stream.next_frame();
    stream.play().expect("播放");
    wait_until("声卡开始放", || card.running.load(Ordering::SeqCst));
    report(&script, SubtitleState::Ready);
    stream.pick(TrackPick::Subtitle(None));
    wait_until("画面重来", || {
        !script.repaints.lock().expect("记录").is_empty()
    });
    for played in (100..=600).step_by(100) {
        card.played.store(played, Ordering::SeqCst);
        wait_until("声卡补上数据", || {
            card.written.lock().expect("样本").len() as u64 >= played + 100
        });
    }
    assert_eq!(card.opened.load(Ordering::SeqCst), 1);
    let written = card.written.lock().expect("样本").clone();
    let joined = written.iter().enumerate();
    assert!(joined.clone().all(|(at, sample)| *sample as usize == at));
}

/// 换音轨从现在的位置重新定位；同一条不用动。
#[test]
fn a_sound_change_seeks_in_place() {
    let script = Arc::new(script());
    let mut stream = start(&script, None);
    stream.seek(5_000).expect("跳转");
    wait_until("跳过去的画面", || stream.next_frame().is_some());
    stream.pick(TrackPick::Sound(0));
    stream.pick(TrackPick::Sound(9));
    stream.pick(TrackPick::Sound(1));
    wait_until("重新定位", || {
        *script.seeks.lock().expect("记录") == [5_000_000, 5_000_000]
    });
    wait_until("新的画面", || stream.next_frame().is_some());
    assert_eq!(script.selected.lock().expect("记录").len(), 1);
    assert_eq!(stream.tracks().sound, 1);
    assert_eq!(stream.status().position_ms, 5_000);
}

/// 显示不了的字幕改成不显示，在那一项后面说明。
#[test]
fn a_broken_subtitle_says_so() {
    let script = Arc::new(script());
    let stream = start(&script, None);
    report(&script, SubtitleState::Failed);
    stream.pick(TrackPick::Subtitle(Some(1)));
    wait_until("改成不显示", || stream.tracks().subtitle.is_none());
    assert_eq!(stream.tracks().subtitles[1].note, "读不出来");
}
