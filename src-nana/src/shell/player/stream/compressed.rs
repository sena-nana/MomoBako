//! 边读边解的压缩音频：symphonia 直接从文件流里取包，一次解一包。
//!
//! 声道换算和整段解码一致（`shell/audio_decode.rs`）：单声道保持单声道，其余换成立体声。

use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use symphonia::core::audio::Channels;
use symphonia::core::codecs::audio::AudioDecoder;
use symphonia::core::errors::{Error as DecodeError, SeekErrorKind};
use symphonia::core::formats::{
    FormatOptions, FormatReader, SeekMode, SeekTo, SeekedTo, TrackType,
};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase};

use super::super::super::audio_decode::{hint_for, make_decoder, pcm, positioned_mask};
use super::decoder::{
    AudioChunk, AudioFormat, AudioRead, FrameWanted, MediaInfo, StreamDecoder, VideoRead,
};
use super::wav::samples_16;

/// 跳转落点晚过目标这么多，就当作没有往回跳。
const LATE_US: u64 = 1_000_000;

struct CompressedStream {
    path: PathBuf,
    reader: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    time_base: TimeBase,
    output: AudioFormat,
    info: MediaInfo,
    /// 流里中途可能换声道布局，换了就重建。
    layout: Option<(Channels, pcm::Mixer)>,
    /// 为了知道格式，打开时已经解出来的第一段。
    first: Option<AudioChunk>,
    ended: bool,
}

/// 打开文件，认出是哪种容器。
fn open_reader(path: &Path) -> Result<Box<dyn FormatReader>, String> {
    let mut file = File::open(path).map_err(|error| format!("读取压缩音频失败：{error}"))?;
    let mut head = Vec::with_capacity(8);
    file.by_ref()
        .take(8)
        .read_to_end(&mut head)
        .and_then(|_| file.seek(SeekFrom::Start(0)))
        .map_err(|error| format!("读取压缩音频失败：{error}"))?;
    if head.is_empty() {
        return Err("压缩音频是空的".into());
    }
    symphonia::default::get_probe()
        .probe(
            &hint_for(&head),
            MediaSourceStream::new(Box::new(file), Default::default()),
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|error| format!("无法识别压缩音频：{error}"))
}

/// 打开压缩音频。采样率和声道数以解出的第一包为准。
pub(super) fn open(path: &Path) -> Result<Box<dyn StreamDecoder>, String> {
    let reader = open_reader(path)?;
    let track = reader.default_track(TrackType::Audio).ok_or("没有音频轨")?;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|params| params.audio())
        .cloned()
        .ok_or("没有音频参数")?;
    let sample_rate = params.sample_rate;
    let decoder = make_decoder(params)?;
    let time_base = track
        .time_base
        .or_else(|| sample_rate.and_then(TimeBase::try_from_recip))
        .ok_or("压缩音频没有时间基准")?;
    let duration_us = track
        .duration
        .map(|duration| micros(time_base.calc_duration_saturating(duration)))
        .filter(|duration| *duration > 0);
    let track_id = track.id;
    let mut stream = CompressedStream {
        path: path.to_path_buf(),
        reader,
        decoder,
        track_id,
        time_base,
        output: AudioFormat {
            sample_rate: 0,
            channels: 0,
        },
        info: MediaInfo {
            duration_us,
            ..MediaInfo::default()
        },
        layout: None,
        first: None,
        ended: false,
    };
    match stream.decode_packet()? {
        Some(chunk) => stream.first = Some(chunk),
        None => return Err("没有解出样本".into()),
    }
    stream.info.audio = Some(stream.output);
    Ok(Box::new(stream))
}

fn micros(time: Time) -> u64 {
    u64::try_from(time.as_micros().max(0)).unwrap_or(u64::MAX)
}

impl CompressedStream {
    /// 解到下一段有样本的包。坏包跳过，读到结尾时为空。
    fn decode_packet(&mut self) -> Result<Option<AudioChunk>, String> {
        loop {
            let packet = match self.reader.next_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) | Err(DecodeError::ResetRequired) => return Ok(None),
                // 没下完或者被截断的文件，放到断的地方为止。
                Err(DecodeError::IoError(error)) if error.kind() == ErrorKind::UnexpectedEof => {
                    eprintln!("Nana 压缩音频在结尾处不完整：{}", self.path.display());
                    return Ok(None);
                }
                Err(error) => return Err(format!("读取压缩音频失败：{error}")),
            };
            if packet.track_id != self.track_id {
                continue;
            }
            let decoded = match self.decoder.decode(&packet) {
                Ok(decoded) => decoded,
                Err(DecodeError::DecodeError(_) | DecodeError::IoError(_)) => continue,
                Err(DecodeError::ResetRequired) => return Ok(None),
                Err(error) => return Err(format!("压缩音频包无法解码：{error}")),
            };
            if decoded.frames() == 0 {
                continue;
            }
            let spec = decoded.spec();
            let planes =
                u16::try_from(spec.channels().count()).map_err(|_| "声道数无效".to_string())?;
            if self.output.sample_rate == 0 {
                self.output = AudioFormat::checked(spec.rate(), planes.min(2))?;
            } else if self.output.sample_rate != spec.rate() {
                return Err("压缩音频中途改变了采样率".into());
            }
            if self
                .layout
                .as_ref()
                .is_none_or(|(known, _)| known != spec.channels())
            {
                let positions = pcm::positions(planes, positioned_mask(spec.channels()));
                self.layout = Some((
                    spec.channels().clone(),
                    pcm::Mixer::new(&positions, self.output.channels),
                ));
            }
            let mut interleaved = vec![0i16; decoded.samples_interleaved()];
            decoded.copy_to_slice_interleaved(&mut interleaved);
            let mut mixed = Vec::new();
            if let Some((_, mixer)) = &self.layout {
                for frame in interleaved.chunks_exact(usize::from(planes.max(1))) {
                    mixer.push(frame, &mut mixed);
                }
            }
            // 包的时间从裁掉编码器延迟之后算。
            let start = packet.pts.saturating_add(packet.trim_start);
            return Ok(Some(AudioChunk {
                start_us: micros(self.time_base.calc_time_saturating(start)),
                samples: samples_16(&mixed, 16),
            }));
        }
    }
}

impl StreamDecoder for CompressedStream {
    fn info(&self) -> &MediaInfo {
        &self.info
    }

    fn read_audio(&mut self) -> Result<AudioRead, String> {
        if let Some(chunk) = self.first.take() {
            return Ok(AudioRead::Chunk(chunk));
        }
        if self.ended {
            return Ok(AudioRead::End);
        }
        match self.decode_packet()? {
            Some(chunk) => Ok(AudioRead::Chunk(chunk)),
            None => {
                self.ended = true;
                Ok(AudioRead::End)
            }
        }
    }

    fn read_video(&mut self, _wanted: FrameWanted) -> Result<VideoRead, String> {
        Ok(VideoRead::End)
    }

    /// 用精确定位：按比例估位置的粗略定位在可变码率的 mp3 上会偏，进度条和声音就对不上了。
    fn seek(&mut self, position_us: u64) -> Result<(), String> {
        self.first = None;
        // MP4 的读取器读到过结尾就再也读不出包，所以从结尾往回跳要重新打开。
        if self.ended {
            self.reader = open_reader(&self.path)?;
            self.ended = false;
        }
        let time = Time::try_from_nanos_u128(u128::from(position_us) * 1_000)
            .ok_or("跳转的位置超出范围")?;
        let target = || SeekTo::Time {
            time,
            track_id: Some(self.track_id),
        };
        // 没有索引的 Matroska 只会往前找，往回跳时停在原处：明显晚过目标就重新打开，从头找。
        let mut sought = self.reader.seek(SeekMode::Accurate, target());
        let late = |to: &SeekedTo| {
            let landed = micros(self.time_base.calc_time_saturating(to.actual_ts));
            landed > position_us.saturating_add(LATE_US)
        };
        if sought.as_ref().is_ok_and(late) {
            self.reader = open_reader(&self.path)?;
            sought = self.reader.seek(SeekMode::Accurate, target());
        }
        match sought {
            Ok(_) => {}
            // 比实际内容还靠后：停在结尾。
            Err(DecodeError::SeekError(SeekErrorKind::OutOfRange)) => self.ended = true,
            Err(error) => return Err(error.to_string()),
        }
        self.decoder.reset();
        Ok(())
    }
}
