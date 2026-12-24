//! 真实文件的边读边解：和整段解码的结果一致，能跳转，坏文件报错。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::super::super::super::audio_decode::{
    decode_compressed, fixture_flac, fixture_mp3, fixture_ogg,
    pcm::{fmt_chunk, wav_file},
};
use super::super::decoder::{MediaSource, open_decoder};
use super::super::{merge_peaks, open, read_peaks};
use super::*;

/// 测试用的临时文件，放掉时删除。
struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str, bytes: &[u8]) -> Self {
        let path =
            std::env::temp_dir().join(format!("momobako-stream-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).expect("写临时文件");
        Self(path)
    }

    fn source(&self) -> MediaSource {
        source(&self.0)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_file(&self.0) {
            eprintln!("删除临时文件失败：{error}");
        }
    }
}

fn source(path: &Path) -> MediaSource {
    MediaSource {
        path: path.to_path_buf(),
        extension: path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
            .into(),
    }
}

/// 从当前位置读到结尾，交回第一段的时间和全部样本。
fn drain(decoder: &mut dyn StreamDecoder) -> (Option<u64>, Vec<i16>) {
    let mut first = None;
    let mut samples = Vec::new();
    loop {
        match decoder.read_audio().expect("读音轨") {
            AudioRead::Chunk(chunk) => {
                first.get_or_insert(chunk.start_us);
                samples.extend(chunk.samples);
            }
            AudioRead::Nothing => {}
            AudioRead::End => return (first, samples),
        }
    }
}

/// mp3、flac、ogg 边读边解出的样本和整段解码逐个相同，跳回开头再读一遍也相同。
#[test]
fn compressed_streams_match_the_whole_file_decode() {
    for (name, bytes) in [
        ("tone.mp3", fixture_mp3()),
        ("tone.flac", fixture_flac()),
        ("tone.ogg", fixture_ogg()),
    ] {
        let whole = decode_compressed(bytes).expect("整段解码");
        let expected: Vec<i16> = whole
            .pcm
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let file = TempFile::new(name, bytes);
        let mut decoder = open_decoder(&file.source()).expect(name);
        let format = decoder.info().audio.expect("有音轨");
        assert_eq!(
            (format.sample_rate, format.channels),
            (whole.sample_rate, whole.channels),
            "{name}"
        );
        assert!(!decoder.info().video);
        let (first, samples) = drain(decoder.as_mut());
        assert_eq!(first, Some(0), "{name} 从零开始");
        assert_eq!(samples, expected, "{name}");
        decoder.seek(0).expect("跳回开头");
        let (first, samples) = drain(decoder.as_mut());
        assert_eq!((first, samples.len()), (Some(0), expected.len()), "{name}");
        decoder.seek(3_600_000_000).expect("跳过结尾");
        assert_eq!(drain(decoder.as_mut()), (None, Vec::new()), "{name}");
    }
}

fn fixture(name: &str) -> MediaSource {
    source(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
}

/// 每种格式都从头放到尾：一秒的 440 Hz 正弦波，时长对得上，过零次数也对得上；跳到中间接着是同一个音。
#[test]
fn every_playable_format_gives_the_same_tone() {
    for name in [
        "tone.m4a",
        "tone-alac.m4a",
        "tone.aac",
        "tone.opus",
        "tone.mka",
        "tone.aiff",
    ] {
        let mut decoder = open_decoder(&fixture(name)).expect(name);
        let format = decoder.info().audio.expect("有音轨");
        let rate = f64::from(format.sample_rate);
        // AAC 的编码器会在尾部补一小段，允许差 60 毫秒。
        let pitch = |samples: &[i16]| {
            let left: Vec<i16> = samples
                .iter()
                .step_by(usize::from(format.channels))
                .copied()
                .collect();
            // 从明显的负到明显的正算一个周期，开头结尾近乎无声的抖动不算。
            let (mut below, mut cycles) = (false, 0.0_f64);
            for sample in &left {
                if *sample < -500 {
                    below = true;
                } else if *sample > 500 && below {
                    (below, cycles) = (false, cycles + 1.0);
                }
            }
            (cycles, left.len() as f64 / rate)
        };
        let (first, samples) = drain(decoder.as_mut());
        let (cycles, seconds) = pitch(&samples);
        assert_eq!(first, Some(0), "{name}");
        assert!((seconds - 1.0).abs() < 0.06, "{name} 长 {seconds}");
        assert!((cycles - 440.0).abs() < 12.0, "{name} 有 {cycles} 个周期");
        if let Some(duration) = decoder.info().duration_us {
            assert!(duration.abs_diff(1_000_000) < 60_000, "{name} {duration}");
        }
        decoder.seek(500_000).expect("跳到中间");
        let (first, samples) = drain(decoder.as_mut());
        let (cycles, _) = pitch(&samples);
        let first = first.expect("跳转后有声音");
        // 从含目标的那一包开头接。Matroska 的时间标在包之间，会晚一包（20 毫秒）。
        assert!(first <= 520_000, "{name} 从 {first} 接");
        let expected = (1.0 - first as f64 / 1_000_000.0) * 440.0;
        assert!(
            (cycles - expected).abs() < 16.0,
            "{name} 剩 {cycles} 个周期"
        );
        decoder.seek(3_600_000_000).expect("跳过结尾");
        assert!(drain(decoder.as_mut()).1.is_empty(), "{name}");
        decoder.seek(0).expect("从结尾回到开头");
        let first = drain(decoder.as_mut()).0.expect("又有声音");
        assert!(first <= 20_000, "{name} 从 {first} 接");
    }
}

/// 六声道 Opus 只有左后在响：下混后只有左边有声，说明声道没有排错。
#[test]
fn surround_opus_keeps_its_channels_in_place() {
    let mut decoder = open_decoder(&fixture("rear-left.opus")).expect("5.1");
    assert_eq!(decoder.info().audio.expect("音轨").channels, 2);
    let (_, samples) = drain(decoder.as_mut());
    let loudest = |side: usize| {
        let side = samples.iter().skip(side).step_by(2);
        side.map(|sample| sample.unsigned_abs()).max().unwrap_or(0)
    };
    assert!(loudest(0) > 3_000, "左 {}", loudest(0));
    assert!(loudest(1) < loudest(0) / 8, "右 {}", loudest(1));
}

/// 没有索引的 Matroska（边录边写的那种）也能往回跳。
#[test]
fn matroska_without_an_index_seeks_back() {
    let mut decoder = open_decoder(&fixture("no-index.mka")).expect("能放");
    decoder.seek(3_000_000).expect("往前跳");
    let AudioRead::Chunk(later) = decoder.read_audio().expect("有声音") else {
        panic!("没有声音");
    };
    assert!(later.start_us >= 2_500_000, "{}", later.start_us);
    decoder.seek(0).expect("往回跳");
    assert!(drain(decoder.as_mut()).0.expect("有声音") <= 20_000);
}

/// 没下完的文件放到断的地方就算放完，不报错。
#[test]
fn cut_files_play_up_to_the_cut() {
    for name in ["tone.aac", "tone.aiff", "no-index.mka"] {
        let whole = std::fs::read(fixture(name).path).expect(name);
        let extension = name.rsplit_once('.').expect("扩展名").1;
        let cut = whole.len() * 6 / 10;
        let file = TempFile::new(&format!("cut.{extension}"), &whole[..cut]);
        let mut decoder = open_decoder(&file.source()).expect(name);
        assert!(!drain(decoder.as_mut()).1.is_empty(), "{name}");
    }
}

/// 截断和改坏的文件要么放一部分，要么报原因，不能 panic，也不能没完没了。
#[test]
fn damaged_files_never_panic() {
    for name in [
        "tone.m4a",
        "tone-alac.m4a",
        "tone.aac",
        "tone.opus",
        "tone.mka",
        "tone.aiff",
    ] {
        let whole = std::fs::read(fixture(name).path).expect(name);
        let extension = name.rsplit_once('.').expect("扩展名").1;
        for step in 1..24 {
            let mut bytes = whole.clone();
            if step % 2 == 0 {
                bytes.truncate(whole.len() * step / 24);
            } else {
                for at in (step * 7..bytes.len()).step_by(97) {
                    bytes[at] ^= 0x5A;
                }
            }
            let file = TempFile::new(&format!("damaged-{step}.{extension}"), &bytes);
            let Ok(mut decoder) = open_decoder(&file.source()) else {
                continue;
            };
            for _ in 0..500 {
                if !matches!(decoder.read_audio(), Ok(AudioRead::Chunk(_))) {
                    break;
                }
            }
        }
    }
}

/// 波形按时间分格：前半段没有声音、后半段最响，读出来就是低和高两截；取消了交回空。
#[test]
fn peaks_follow_the_loud_part() {
    let data: Vec<u8> = (0..4_000u32)
        .flat_map(|frame| (if frame < 2_000 { 0i16 } else { -8_000 }).to_le_bytes())
        .collect();
    let file = TempFile::new(
        "peaks.wav",
        &wav_file(&fmt_chunk(1, 1, 1_000, 16, None), &data),
    );
    let running = AtomicBool::new(false);
    let peaks = read_peaks(&file.source(), 8, &running)
        .expect("读得出")
        .expect("没有取消");
    assert_eq!(peaks, [0, 0, 0, 0, 255, 255, 255, 255]);
    assert_eq!(merge_peaks(&[3, 1, 2], 6), [3, 3, 1, 1, 2, 2]);
    running.store(true, Ordering::Relaxed);
    assert_eq!(read_peaks(&file.source(), 8, &running), Ok(None));
}

/// 压缩音频跳到中间，读出的第一段不晚于目标，而且就在目标附近。
#[test]
fn compressed_streams_seek_near_the_target() {
    for (name, bytes) in [("seek.mp3", fixture_mp3()), ("seek.ogg", fixture_ogg())] {
        let file = TempFile::new(name, bytes);
        let mut decoder = open_decoder(&file.source()).expect(name);
        let duration = decode_compressed(bytes).expect("整段解码").duration_ms * 1_000;
        let target = duration / 2;
        decoder.seek(target).expect("跳转");
        let first = drain(decoder.as_mut()).0.expect("还有内容");
        assert!(first <= target + 1_000, "{name}：{first} 晚于 {target}");
        assert!(
            target - first.min(target) < 200_000,
            "{name}：{first} 离 {target} 太远"
        );
    }
}

/// WAV 按帧定位；8 位、24 位和多声道都换成 16 位，和整段装载一致。
#[test]
fn wav_streams_convert_and_seek_by_frame() {
    let data: Vec<u8> = (0..1_000u32)
        .flat_map(|frame| {
            let sample = (frame as i32 * 256).to_le_bytes();
            [sample[0], sample[1], sample[2]]
        })
        .collect();
    let file = TempFile::new(
        "deep.wav",
        &wav_file(&fmt_chunk(1, 1, 1_000, 24, None), &data),
    );
    let mut decoder = open_decoder(&file.source()).expect("24 位");
    assert_eq!(decoder.info().duration_us, Some(1_000_000));
    decoder.seek(250_000).expect("跳转");
    let (first, samples) = drain(decoder.as_mut());
    assert_eq!(first, Some(250_000));
    assert_eq!(samples, (250..1_000).collect::<Vec<i16>>());

    let file = TempFile::new(
        "small.wav",
        &wav_file(&fmt_chunk(1, 2, 8_000, 8, None), &[0, 128, 255, 128]),
    );
    let mut decoder = open_decoder(&file.source()).expect("8 位");
    assert_eq!(
        drain(decoder.as_mut()).1,
        [i16::MIN, 0, 127 << 8, 0],
        "8 位样本是无符号的"
    );
}

/// 没有扩展名、扩展名写错的文件按内容认。
#[test]
fn files_are_recognised_by_content() {
    let wav = wav_file(&fmt_chunk(1, 1, 8_000, 16, None), &[0; 16]);
    let file = TempFile::new("wrong.mp3", &wav);
    assert!(open_decoder(&file.source()).is_ok());
    let file = TempFile::new("cache", fixture_mp3());
    assert!(open_decoder(&file.source()).is_ok());
}

/// 坏文件、空文件、不存在的文件都打不开，原因可读。
#[test]
fn damaged_files_are_refused() {
    let mut cut = wav_file(&fmt_chunk(1, 1, 8_000, 16, None), &[0; 64]);
    cut.truncate(60);
    for (name, bytes, reason) in [
        ("cut.wav", cut.as_slice(), "WAV 块超出文件"),
        ("empty.mp3", &[][..], "压缩音频是空的"),
        ("noise.flac", &b"not audio at all"[..], "无法识别压缩音频"),
    ] {
        let file = TempFile::new(name, bytes);
        let error = open("repo", file.source()).expect_err(name);
        assert!(error.starts_with(reason), "{name}：{error}");
    }
    assert!(open("repo", source(Path::new("/不存在/a.wav"))).is_err());
}

/// 打开真实文件得到停在开头、能跳转和调音量的会话，按系统时间放得完。
#[test]
fn an_opened_file_plays_to_the_end() {
    let wav = wav_file(&fmt_chunk(1, 1, 1_000, 16, None), &[0; 400]);
    let file = TempFile::new("whole.wav", &wav);
    let mut parts = open("repo", file.source()).expect("打开");
    assert_eq!(parts.session.status, "paused");
    assert_eq!(parts.session.duration_ms, Some(200));
    assert!(parts.session.can_seek && parts.session.can_volume);
    parts.stream.play().expect("播放");
    wait_until("放完", || parts.stream.status().finished);
}

/// 媒体基础按路径边读边解 5.1 声道的音轨：下混成立体声，能跳转。拿 WAV 当容器在真实的源读取器上走一遍；
/// 产品里 WAV 由自有解析接手。
#[cfg(windows)]
#[test]
fn media_foundation_streams_and_seeks_an_audio_track() {
    let frame = [1_000i16, -1_000, 0, 20_000, 0, 0];
    let data: Vec<u8> = (0..8_000 * 3)
        .flat_map(|_| frame)
        .flat_map(i16::to_le_bytes)
        .collect();
    let bytes = wav_file(&fmt_chunk(0, 6, 8_000, 16, Some((1, 0x3F))), &data);
    let file = TempFile::new("surround.wav", &bytes);
    let mut decoder = super::super::media_foundation::open(&file.0).expect("媒体基础打开 WAV");
    let info = decoder.info().clone();
    assert_eq!(info.duration_us, Some(3_000_000));
    assert!(!info.video);
    assert_eq!(
        info.audio.map(|audio| (audio.sample_rate, audio.channels)),
        Some((8_000, 2))
    );
    let (first, samples) = drain(decoder.as_mut());
    assert_eq!((first, samples.len()), (Some(0), 8_000 * 3 * 2));
    let side = (1_000.0 / (1.0 + std::f32::consts::SQRT_2)).round() as i16;
    assert_eq!(&samples[..2], [side, -side]);
    decoder.seek(2_000_000).expect("跳转");
    let first = drain(decoder.as_mut()).0.expect("还有内容");
    assert!((1_500_000..=2_000_000).contains(&first), "{first}");
}

/// 媒体基础按路径取画面：按时间顺序一帧一帧给，缩到要的尺寸，能跳转，太早的帧不换算。
#[cfg(windows)]
#[test]
fn media_foundation_streams_and_seeks_pictures() {
    let bytes = crate::shell::inspect::support::sample_avi(30, 64, 36, 10);
    let file = TempFile::new("shades.avi", &bytes);
    let mut decoder = super::super::media_foundation::open(&file.0).expect("媒体基础打开 AVI");
    assert!(decoder.info().video && decoder.info().audio.is_none());
    let frames = |decoder: &mut dyn StreamDecoder, from_us: u64| {
        let wanted = FrameWanted {
            from_us,
            fit: (32, 32),
        };
        let mut frames = Vec::new();
        loop {
            match decoder.read_video(wanted).expect("读画面") {
                VideoRead::Frame(frame) => frames.push(frame),
                VideoRead::Skipped | VideoRead::Nothing => {}
                VideoRead::End => return frames,
            }
        }
    };
    let whole = frames(decoder.as_mut(), 0);
    assert_eq!(whole.len(), 30);
    assert!(whole.is_sorted_by_key(|frame| frame.start_us));
    assert_eq!((whole[0].width, whole[0].height), (32, 18));
    for (ordinal, frame) in whole.iter().enumerate() {
        let shade = (ordinal * 255 / 30) as u8;
        assert_eq!(
            frame.rgba[..4],
            [shade, shade, shade, 255],
            "第 {ordinal} 帧"
        );
    }
    decoder.seek(2_000_000).expect("跳转");
    let rest = frames(decoder.as_mut(), 2_000_000);
    assert_eq!(rest.len(), 10);
    assert_eq!(rest[0].rgba[0], (20 * 255 / 30) as u8);
}
