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
