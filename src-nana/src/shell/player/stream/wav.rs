//! 边读边放的 WAV：打开时只读块头，样本按 50 毫秒一段从文件里取。
//!
//! 支持的编码和换算同整段装载的 WAV（`shell/audio_decode/pcm.rs`）。

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use super::super::super::audio_decode::pcm::WaveFormat;
use super::decoder::{
    AudioChunk, AudioFormat, AudioRead, FrameWanted, MediaInfo, StreamDecoder, VideoRead,
};

/// 一次读的时长（毫秒）。
const READ_MS: u64 = 50;
/// `fmt ` 块最多读这么多，扩展格式只用前 40 字节。
const FORMAT_BYTES: u64 = 64;

struct WavStream {
    file: File,
    format: WaveFormat,
    output: AudioFormat,
    info: MediaInfo,
    data_start: u64,
    frames: u64,
    /// 下一次从哪一帧读。
    next: u64,
}

/// 文件开头是不是 RIFF/WAVE。文件打不开时报错，不够长时不是。
pub(super) fn is_wave(path: &Path) -> Result<bool, String> {
    let mut file = File::open(path).map_err(|error| format!("打开媒体文件失败：{error}"))?;
    let mut head = Vec::with_capacity(12);
    file.by_ref()
        .take(12)
        .read_to_end(&mut head)
        .map_err(|error| format!("读取媒体文件失败：{error}"))?;
    Ok(head.len() == 12 && &head[..4] == b"RIFF" && &head[8..] == b"WAVE")
}

/// 打开 WAV。
///
/// 算法：从第 12 字节起逐块读 8 字节块头，记下 `fmt ` 和第一个 `data` 的位置就停；块按偶数字节对齐。
/// 块比文件剩下的长时按损坏处理，和整段装载的判断一致。
pub(super) fn open(path: &Path) -> Result<Box<dyn StreamDecoder>, String> {
    let read_error = |error: std::io::Error| format!("读取 WAV 失败：{error}");
    let mut file = File::open(path).map_err(read_error)?;
    let length = file.metadata().map_err(read_error)?.len();
    let mut offset = 12u64;
    let mut format = None;
    let mut data = None;
    while offset + 8 <= length && (format.is_none() || data.is_none()) {
        let mut head = [0u8; 8];
        file.seek(SeekFrom::Start(offset)).map_err(read_error)?;
        file.read_exact(&mut head).map_err(read_error)?;
        let size = u64::from(u32::from_le_bytes([head[4], head[5], head[6], head[7]]));
        let start = offset + 8;
        if start + size > length {
            return Err("WAV 块超出文件".into());
        }
        match &head[..4] {
            b"fmt " => {
                let mut chunk = Vec::new();
                file.by_ref()
                    .take(size.min(FORMAT_BYTES))
                    .read_to_end(&mut chunk)
                    .map_err(read_error)?;
                format = Some(WaveFormat::parse(&chunk)?);
            }
            b"data" if data.is_none() => data = Some((start, size)),
            _ => {}
        }
        offset = start + size + size % 2;
    }
    let format = format.ok_or("WAV 缺少 fmt 块")?;
    let (data_start, size) = data.ok_or("WAV 缺少 data 块")?;
    if size % u64::from(format.block_align) != 0 {
        return Err("WAV 数据长度不是整帧".into());
    }
    let output = AudioFormat::checked(format.sample_rate, format.output().0)?;
    let frames = size / u64::from(format.block_align);
    Ok(Box::new(WavStream {
        file,
        info: MediaInfo {
            duration_us: Some(output.frames_to_us(frames)),
            audio: Some(output),
            video: false,
            ..MediaInfo::default()
        },
        format,
        output,
        data_start,
        frames,
        next: 0,
    }))
}

impl StreamDecoder for WavStream {
    fn info(&self) -> &MediaInfo {
        &self.info
    }

    fn read_audio(&mut self) -> Result<AudioRead, String> {
        let step = (u64::from(self.format.sample_rate) * READ_MS / 1000).max(1);
        let frames = step.min(self.frames - self.next);
        if frames == 0 {
            return Ok(AudioRead::End);
        }
        let block = u64::from(self.format.block_align);
        let mut bytes = vec![0u8; (frames * block) as usize];
        self.file
            .seek(SeekFrom::Start(self.data_start + self.next * block))
            .and_then(|_| self.file.read_exact(&mut bytes))
            .map_err(|error| format!("读取 WAV 失败：{error}"))?;
        let mut pcm = Vec::new();
        self.format.convert_into(&bytes, &mut pcm)?;
        let start_us = self.output.frames_to_us(self.next);
        self.next += frames;
        Ok(AudioRead::Chunk(AudioChunk {
            start_us,
            samples: samples_16(&pcm, self.format.output().1),
        }))
    }

    fn read_video(&mut self, _wanted: FrameWanted) -> Result<VideoRead, String> {
        Ok(VideoRead::End)
    }

    fn seek(&mut self, position_us: u64) -> Result<(), String> {
        self.next = self.output.us_to_frames(position_us).min(self.frames);
        Ok(())
    }
}

/// 小端字节换成 16 位样本。8 位样本是无符号的，去掉 128 的偏移再放到高位。
pub(super) fn samples_16(pcm: &[u8], bits: u16) -> Vec<i16> {
    if bits == 8 {
        return pcm
            .iter()
            .map(|byte| (i16::from(*byte) - 128) << 8)
            .collect();
    }
    pcm.chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect()
}
