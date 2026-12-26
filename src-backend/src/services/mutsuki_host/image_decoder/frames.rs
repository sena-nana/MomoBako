//! 解码插件的「逐帧读取」：清单写了 `imageDecoder.frames` 的扩展名，一批一批地向插件要合成好的帧。
//!
//! 插件把一批帧写成一个动图文件（只有一帧时写成一张图），宿主用自己的逐帧解码读，读完这一批再要下一批。

use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::{Decoder, OutputFile, MAX_OUTPUT};
use crate::services::image_codec::{
    self, shrink, AnimationFrame, AnimationInfo, FileFrames, FrameReader,
};
use crate::services::mutsuki_host::file_call::{call_for_file, FailedFor, FileFailure};

/// 第一批要几帧。还不知道画面多大，先少要。
const FIRST_BATCH: usize = 4;
/// 一批最多几帧，合起来最多多少像素。
const MAX_BATCH: usize = 32;
const MAX_BATCH_PIXELS: u64 = 32 * 1024 * 1024;
/// 插件说的帧数最多认这么多。
const MAX_FRAMES: usize = 100_000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FramesReply {
    frame_count: usize,
    width: Option<u32>,
    height: Option<u32>,
    loop_count: Option<u32>,
    #[serde(default)]
    delays_ms: Vec<u32>,
}

/// 由插件逐帧读的一段动画。
pub(super) struct PluginFrames {
    decoder: Decoder,
    path: PathBuf,
    max_edge: u32,
    info: AnimationInfo,
    batch: Batch,
}

/// 手上这一批。文件跟着它删。
struct Batch {
    first: usize,
    delays: Vec<u32>,
    pictures: Pictures,
    _file: OutputFile,
}

enum Pictures {
    Moving(Box<FileFrames>),
    /// 这一批只有一帧，插件写成了一张图。
    Single(image::RgbaImage),
}

impl PluginFrames {
    /// 打开一个文件。插件说只有一帧时为空，照静态图显示。
    pub(super) fn open(
        decoder: Decoder,
        path: &Path,
        max_edge: u32,
    ) -> Result<Option<Self>, FileFailure> {
        let (reply, batch) = ask(&decoder, path, 0, FIRST_BATCH, max_edge)?;
        if reply.frame_count <= 1 {
            return Ok(None);
        }
        let (width, height) = batch.size();
        let info = AnimationInfo {
            frames: reply.frame_count.min(MAX_FRAMES),
            width: reply.width.unwrap_or(width).max(width),
            height: reply.height.unwrap_or(height).max(height),
            delays: Vec::new(),
            plays: reply.loop_count.filter(|plays| *plays > 0),
        };
        Ok(Some(Self {
            decoder,
            path: path.to_path_buf(),
            max_edge,
            info,
            batch,
        }))
    }

    /// 按画面大小定一批要几帧。
    fn batch_size(&self) -> usize {
        let (width, height) = self.batch.size();
        let pixels = (u64::from(width) * u64::from(height)).max(1);
        usize::try_from(MAX_BATCH_PIXELS / pixels)
            .unwrap_or(MAX_BATCH)
            .clamp(1, MAX_BATCH)
    }
}

impl FrameReader for PluginFrames {
    fn info(&self) -> &AnimationInfo {
        &self.info
    }

    fn read(&mut self, index: usize) -> Result<AnimationFrame, String> {
        if index >= self.info.frames {
            return Err("没有这一帧".into());
        }
        let last = self.batch.first + self.batch.delays.len();
        if !(self.batch.first..last).contains(&index) {
            let count = self.batch_size().min(self.info.frames - index);
            let (_, batch) = ask(&self.decoder, &self.path, index, count, self.max_edge)
                .map_err(FileFailure::into_reason)?;
            self.batch = batch;
        }
        self.batch.read(index, self.max_edge)
    }
}

impl Batch {
    fn size(&self) -> (u32, u32) {
        match &self.pictures {
            Pictures::Moving(frames) => (frames.info().width, frames.info().height),
            Pictures::Single(image) => image.dimensions(),
        }
    }

    fn read(&mut self, index: usize, max_edge: u32) -> Result<AnimationFrame, String> {
        let at = index - self.first;
        let image = match &mut self.pictures {
            Pictures::Moving(frames) => frames.read(at)?.image,
            Pictures::Single(image) => shrink(image.clone(), max_edge),
        };
        Ok(AnimationFrame {
            index,
            delay_ms: self.delays.get(at).copied().ok_or("没有这一帧")?,
            image,
        })
    }
}

/// 向插件要 `first` 起的 `count` 帧。写的帧数和时长对不上时，按少的那个算。
fn ask(
    decoder: &Decoder,
    path: &Path,
    first: usize,
    count: usize,
    max_edge: u32,
) -> Result<(FramesReply, Batch), FileFailure> {
    let file = |reason: String| FileFailure::File(reason, FailedFor::Size(max_edge));
    let output = decoder.output()?;
    let mut payload = decoder.payload(path, &output, max_edge)?;
    payload["first"] = first.into();
    payload["count"] = count.into();
    let reply = call_for_file(&decoder.plugin_id, &decoder.action, payload, max_edge)?;
    let mut reply = serde_json::from_value::<FramesReply>(reply)
        .map_err(|error| file(format!("解码插件的结果看不懂：{error}")))?;
    output.check(MAX_OUTPUT).map_err(file)?;
    let opened = FileFrames::open(&output.0, max_edge)
        .map_err(|error| file(format!("解码插件写的帧读不出来：{error}")))?;
    let (pictures, written) = match opened {
        Some(frames) => {
            let written = frames.info().frames;
            (Pictures::Moving(Box::new(frames)), written)
        }
        None => {
            let image = image_codec::decode_file(&output.0, max_edge)
                .map_err(|error| file(format!("解码插件写的帧读不出来：{error}")))?;
            (
                Pictures::Single(image_codec::flatten(image).into_rgba8()),
                1,
            )
        }
    };
    let mut delays = std::mem::take(&mut reply.delays_ms);
    delays.truncate(written.min(count));
    if delays.is_empty() {
        return Err(file("解码插件没有写每一帧停多久".into()));
    }
    for delay in &mut delays {
        *delay = momobako_motion::shown_delay(*delay);
    }
    let batch = Batch {
        first,
        delays,
        pictures,
        _file: output,
    };
    Ok((reply, batch))
}
