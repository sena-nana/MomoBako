#![allow(unsafe_op_in_unsafe_fn)]
//! Windows 媒体基础的边读边解：源读取器按文件路径打开，一次取一段声音或一帧画面，不把文件读进内存。
//!
//! 画面要 RGB32（由源读取器的视频处理从解码器的 YUV 换来），按显示尺寸缩小；声音要 16 位 PCM，给不了时退到浮点。
//! 所有调用都在解码线程里。

use std::path::Path;
use std::ptr;

use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFMediaType, IMFSample, IMFSourceReader, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_CHANNEL_MASK, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_MINIMUM_DISPLAY_APERTURE,
    MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_PD_DURATION, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READER_MEDIASOURCE,
    MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED, MF_SOURCE_READERF_ENDOFSTREAM,
    MF_SOURCE_READERF_ERROR, MF_VERSION, MFAudioFormat_Float, MFAudioFormat_PCM,
    MFCreateAttributes, MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Audio,
    MFMediaType_Video, MFSTARTUP_NOSOCKET, MFShutdown, MFStartup, MFVideoFormat_RGB32,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::core::{GUID, HSTRING};

use super::super::super::audio_decode::pcm::{Encoding, WaveFormat};
use super::apartment::ComApartment;
use super::decoder::{
    AudioChunk, AudioFormat, AudioRead, FrameWanted, MediaInfo, StreamDecoder, StreamFrame,
    VideoRead,
};
use super::picture::{Crop, Picture, fitted, to_rgba};
use super::wav::samples_16;

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
/// 画面没写时长时按 30 帧算。
const FRAME_US: u64 = 33_333;
/// 认为有效的最大画面边长。
const MAX_EDGE: u32 = 16_384;

/// 媒体基础平台。放掉时关闭，必须比读取器活得久。
struct Platform {
    started: bool,
    _apartment: ComApartment,
}

impl Platform {
    fn start() -> Self {
        let apartment = ComApartment::enter();
        let started = unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) };
        if let Err(error) = &started {
            eprintln!("Nana 媒体基础启动失败：{error}");
        }
        Self {
            started: started.is_ok(),
            _apartment: apartment,
        }
    }
}

impl Drop for Platform {
    fn drop(&mut self) {
        if self.started
            && let Err(error) = unsafe { MFShutdown() }
        {
            eprintln!("Nana 媒体基础关闭失败：{error}");
        }
    }
}

/// 画面在缓冲里怎么放。
#[derive(Clone, Copy)]
struct Layout {
    stride: usize,
    bottom_up: bool,
    rows: usize,
    crop: Crop,
    aspect: (u32, u32),
}

struct SystemStream {
    reader: IMFSourceReader,
    info: MediaInfo,
    audio: Option<(WaveFormat, AudioFormat)>,
    video: Option<Layout>,
    _platform: Platform,
}

/// 按路径打开。画面和音轨至少要有一条能解。
pub(super) fn open(path: &Path) -> Result<Box<dyn StreamDecoder>, String> {
    let platform = Platform::start();
    unsafe { open_reader(path, platform) }
        .map(|stream| Box::new(stream) as Box<dyn StreamDecoder>)
        .map_err(|error| format!("媒体基础打不开：{error}"))
}

unsafe fn open_reader(path: &Path, platform: Platform) -> Result<SystemStream, String> {
    let mut attributes: Option<IMFAttributes> = None;
    MFCreateAttributes(&mut attributes, 1).map_err(text)?;
    let attributes = attributes.ok_or("建不了源读取器的属性")?;
    // 解码器只给 YUV，换成 RGB32 要靠源读取器自己的视频处理。
    attributes
        .SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)
        .map_err(text)?;
    let reader = MFCreateSourceReaderFromURL(&url(path), &attributes).map_err(text)?;
    reader
        .SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)
        .map_err(text)?;
    let video = match configure_video(&reader) {
        Ok(layout) => Some(layout),
        Err(error) => {
            eprintln!("Nana {} 没有可解的画面：{error}", path.display());
            None
        }
    };
    let audio = match configure_audio(&reader) {
        Ok(format) => Some(format),
        Err(error) => {
            eprintln!("Nana {} 没有可解的音轨：{error}", path.display());
            None
        }
    };
    if video.is_none() && audio.is_none() {
        return Err("没有可解的画面或音轨".into());
    }
    for (index, wanted) in [(VIDEO, video.is_some()), (AUDIO, audio.is_some())] {
        if wanted {
            reader.SetStreamSelection(index, true).map_err(text)?;
        }
    }
    let info = MediaInfo {
        duration_us: total_duration(&reader),
        audio: audio.as_ref().map(|(_, output)| *output),
        video: video.is_some(),
        ..MediaInfo::default()
    };
    Ok(SystemStream {
        reader,
        info,
        audio,
        video,
        _platform: platform,
    })
}

fn text(error: windows::core::Error) -> String {
    error.to_string()
}

/// 源解析器不认 `\\?\` 前缀，去掉它。
fn url(path: &Path) -> HSTRING {
    let shown = path.to_string_lossy();
    let plain = match shown.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => shown.strip_prefix(r"\\?\").unwrap_or(&shown).to_string(),
    };
    HSTRING::from(plain)
}

/// 容器写的全长。读不到时为空，读到结尾才知道。
unsafe fn total_duration(reader: &IMFSourceReader) -> Option<u64> {
    let value = reader
        .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
        .map_err(|error| eprintln!("Nana 媒体没有写全长：{error}"))
        .ok()?;
    u64::try_from(&value)
        .map_err(|error| eprintln!("Nana 媒体全长读不出：{error}"))
        .ok()
        .map(|hundred_ns| hundred_ns / 10)
        .filter(|duration| *duration > 0)
}

unsafe fn media_type(major: &GUID, subtype: &GUID) -> windows::core::Result<IMFMediaType> {
    let media_type = MFCreateMediaType()?;
    media_type.SetGUID(&MF_MT_MAJOR_TYPE, major)?;
    media_type.SetGUID(&MF_MT_SUBTYPE, subtype)?;
    Ok(media_type)
}

unsafe fn configure_video(reader: &IMFSourceReader) -> Result<Layout, String> {
    let wanted = media_type(&MFMediaType_Video, &MFVideoFormat_RGB32).map_err(text)?;
    reader
        .SetCurrentMediaType(VIDEO, None, &wanted)
        .map_err(text)?;
    video_layout(reader)
}

/// 当前画面的行距、可见区域和像素宽高比。
unsafe fn video_layout(reader: &IMFSourceReader) -> Result<Layout, String> {
    let current = reader.GetCurrentMediaType(VIDEO).map_err(text)?;
    let size = current.GetUINT64(&MF_MT_FRAME_SIZE).map_err(text)?;
    let (width, height) = ((size >> 32) as u32, size as u32);
    if width == 0 || height == 0 || width > MAX_EDGE || height > MAX_EDGE {
        return Err(format!("视频尺寸无效：{width}×{height}"));
    }
    let stride = current
        .GetUINT32(&MF_MT_DEFAULT_STRIDE)
        .map(|stride| stride as i32)
        .unwrap_or(width as i32 * 4);
    let aspect = current
        .GetUINT64(&MF_MT_PIXEL_ASPECT_RATIO)
        .map(|ratio| ((ratio >> 32) as u32, ratio as u32))
        .ok()
        .filter(|(wide, tall)| *wide > 0 && *tall > 0)
        .unwrap_or((1, 1));
    let whole = Crop {
        x: 0,
        y: 0,
        width: width as usize,
        height: height as usize,
    };
    Ok(Layout {
        stride: stride.unsigned_abs() as usize,
        bottom_up: stride < 0,
        rows: height as usize,
        crop: visible_area(&current, whole).unwrap_or(whole),
        aspect,
    })
}

/// 可见区域。算法：属性是 16 字节的 MFVideoArea，依次是横、纵偏移（各为 16 位小数加 16 位整数）和宽、高；
/// 超出整帧的不用。
unsafe fn visible_area(current: &IMFMediaType, whole: Crop) -> Option<Crop> {
    let mut area = [0u8; 16];
    // 没写可见区域就是整帧都显示，不算错误。
    current
        .GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut area, None)
        .ok()?;
    let short = |at: usize| i16::from_le_bytes([area[at], area[at + 1]]);
    let long = |at: usize| i32::from_le_bytes([area[at], area[at + 1], area[at + 2], area[at + 3]]);
    let crop = Crop {
        x: usize::try_from(short(2)).ok()?,
        y: usize::try_from(short(6)).ok()?,
        width: usize::try_from(long(8)).ok()?,
        height: usize::try_from(long(12)).ok()?,
    };
    let fits = crop.width > 0
        && crop.height > 0
        && crop.x + crop.width <= whole.width
        && crop.y + crop.height <= whole.height;
    fits.then_some(crop)
}

/// 音轨先要 16 位 PCM，有的解码器只出浮点，再退到 32 位浮点。
unsafe fn configure_audio(reader: &IMFSourceReader) -> Result<(WaveFormat, AudioFormat), String> {
    reader.GetNativeMediaType(AUDIO, 0).map_err(text)?;
    let mut refused = String::new();
    for (subtype, bits) in [(MFAudioFormat_PCM, 16), (MFAudioFormat_Float, 32)] {
        let set = media_type(&MFMediaType_Audio, &subtype).and_then(|wanted| {
            wanted.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, bits)?;
            reader.SetCurrentMediaType(AUDIO, None, &wanted)
        });
        match set {
            Ok(()) => return audio_format(reader),
            Err(error) => refused = format!("音轨不能输出 {bits} 位样本：{error}"),
        }
    }
    Err(refused)
}

unsafe fn audio_format(reader: &IMFSourceReader) -> Result<(WaveFormat, AudioFormat), String> {
    let current = reader.GetCurrentMediaType(AUDIO).map_err(text)?;
    let subtype = current.GetGUID(&MF_MT_SUBTYPE).map_err(text)?;
    let encoding = if subtype == MFAudioFormat_PCM {
        Encoding::Integer
    } else if subtype == MFAudioFormat_Float {
        Encoding::Float
    } else {
        return Err("音轨输出的不是 PCM 或浮点".into());
    };
    let short = |key: &GUID| -> Result<u16, String> {
        u16::try_from(current.GetUINT32(key).map_err(text)?).map_err(|error| error.to_string())
    };
    let mask = current.GetUINT32(&MF_MT_AUDIO_CHANNEL_MASK).ok();
    let format = WaveFormat::interleaved(
        encoding,
        short(&MF_MT_AUDIO_NUM_CHANNELS)?,
        current
            .GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
            .map_err(text)?,
        short(&MF_MT_AUDIO_BITS_PER_SAMPLE)?,
        mask.map(u64::from),
    )?;
    let output = AudioFormat::checked(format.sample_rate, format.output().0)?;
    Ok((format, output))
}

/// 读一次源读取器的结果。
enum Read {
    End,
    Nothing {
        changed: bool,
    },
    Sample {
        sample: IMFSample,
        start_us: u64,
        changed: bool,
    },
}

unsafe fn read_sample(reader: &IMFSourceReader, index: u32) -> Result<Read, String> {
    let (mut flags, mut time, mut sample) = (0u32, 0i64, None);
    reader
        .ReadSample(
            index,
            0,
            None,
            Some(&mut flags),
            Some(&mut time),
            Some(&mut sample),
        )
        .map_err(text)?;
    let flagged = |flag: i32| flags & flag as u32 != 0;
    if flagged(MF_SOURCE_READERF_ERROR.0) {
        return Err("读取媒体样本失败".into());
    }
    let changed = flagged(MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0);
    if let Some(sample) = sample {
        return Ok(Read::Sample {
            sample,
            start_us: micros(time),
            changed,
        });
    }
    if flagged(MF_SOURCE_READERF_ENDOFSTREAM.0) {
        return Ok(Read::End);
    }
    Ok(Read::Nothing { changed })
}

/// 媒体基础的时间以 100 纳秒为单位，开头之前的算作开头。
fn micros(time: i64) -> u64 {
    u64::try_from(time / 10).unwrap_or(0)
}

/// 锁住样本的连续缓冲，交给 `read` 用完再解锁。
unsafe fn with_bytes<T>(
    sample: &IMFSample,
    read: impl FnOnce(&[u8]) -> Result<T, String>,
) -> Result<T, String> {
    let buffer = sample.ConvertToContiguousBuffer().map_err(text)?;
    let (mut data, mut length) = (ptr::null_mut(), 0u32);
    buffer
        .Lock(&mut data, None, Some(&mut length))
        .map_err(text)?;
    let bytes = if data.is_null() {
        &[][..]
    } else {
        std::slice::from_raw_parts(data.cast_const(), length as usize)
    };
    let result = read(bytes);
    if let Err(error) = buffer.Unlock() {
        eprintln!("Nana 媒体缓冲解锁失败：{error}");
    }
    result
}

impl SystemStream {
    /// 解码器中途换了画面尺寸时重新读取布局。
    fn refresh_layout(&mut self) -> Result<(), String> {
        self.video = Some(unsafe { video_layout(&self.reader) }?);
        Ok(())
    }

    /// 音轨中途换了位深可以接着换算；采样率或声道数变了，声卡和时钟都对不上，报错。
    fn refresh_audio(&mut self) -> Result<(), String> {
        let (format, output) = unsafe { audio_format(&self.reader) }?;
        if self
            .audio
            .as_ref()
            .is_some_and(|(_, known)| *known != output)
        {
            return Err("音轨中途改变了采样率或声道数".into());
        }
        self.audio = Some((format, output));
        Ok(())
    }
}

impl StreamDecoder for SystemStream {
    fn info(&self) -> &MediaInfo {
        &self.info
    }

    fn read_audio(&mut self) -> Result<AudioRead, String> {
        if self.audio.is_none() {
            return Ok(AudioRead::End);
        }
        let (sample, start_us) = match unsafe { read_sample(&self.reader, AUDIO) }? {
            Read::End => return Ok(AudioRead::End),
            Read::Nothing { changed } => {
                if changed {
                    self.refresh_audio()?;
                }
                return Ok(AudioRead::Nothing);
            }
            Read::Sample {
                sample,
                start_us,
                changed,
            } => {
                if changed {
                    self.refresh_audio()?;
                }
                (sample, start_us)
            }
        };
        let Some((format, _)) = &self.audio else {
            return Ok(AudioRead::End);
        };
        let samples = unsafe {
            with_bytes(&sample, |bytes| {
                let mut pcm = Vec::new();
                format.convert_into(bytes, &mut pcm)?;
                Ok(samples_16(&pcm, format.output().1))
            })
        }?;
        if samples.is_empty() {
            return Ok(AudioRead::Nothing);
        }
        Ok(AudioRead::Chunk(AudioChunk { start_us, samples }))
    }

    fn read_video(&mut self, wanted: FrameWanted) -> Result<VideoRead, String> {
        let (sample, start_us) = match unsafe { read_sample(&self.reader, VIDEO) }? {
            Read::End => return Ok(VideoRead::End),
            Read::Nothing { changed } => {
                if changed {
                    self.refresh_layout()?;
                }
                return Ok(VideoRead::Nothing);
            }
            Read::Sample {
                sample,
                start_us,
                changed,
            } => {
                if changed {
                    self.refresh_layout()?;
                }
                (sample, start_us)
            }
        };
        let Some(layout) = self.video else {
            return Ok(VideoRead::End);
        };
        let length = unsafe { sample.GetSampleDuration() }
            .map(micros)
            .ok()
            .filter(|length| *length > 0)
            .unwrap_or(FRAME_US);
        let end_us = start_us.saturating_add(length);
        if end_us <= wanted.from_us {
            return Ok(VideoRead::Skipped);
        }
        let (width, height) = fitted(layout.crop, layout.aspect, wanted.fit);
        let rgba = unsafe {
            with_bytes(&sample, |bytes| {
                to_rgba(
                    &Picture {
                        bytes,
                        stride: layout.stride,
                        bottom_up: layout.bottom_up,
                        rows: layout.rows,
                        crop: layout.crop,
                    },
                    (width, height),
                )
            })
        }?;
        Ok(VideoRead::Frame(StreamFrame {
            edition: 0,
            start_us,
            end_us,
            width,
            height,
            rgba,
        }))
    }

    fn seek(&mut self, position_us: u64) -> Result<(), String> {
        let position = i64::try_from(position_us.saturating_mul(10)).unwrap_or(i64::MAX);
        let position = PROPVARIANT::from(position);
        // 时间格式填全零的 GUID，表示 100 纳秒。
        unsafe {
            self.reader
                .SetCurrentPosition(&GUID::zeroed(), &position)
                .map_err(text)
        }
    }
}
