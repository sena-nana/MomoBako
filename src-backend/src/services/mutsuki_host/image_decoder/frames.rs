//! 解码插件的「逐帧读取」：清单写了 `imageDecoder.frames` 的扩展名，一批一批地向插件要合成好的帧。
//!
//! 插件把一批帧写成一个动图文件（只有一帧时写成一张图），宿主用自己的逐帧解码读，读完这一批再要下一批。
//! 等插件和读这一批是分开的两步（[`FrameReader::prepare`] 和 [`FrameReader::step`]），等的时候不占宿主的解码名额。

use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::{Decoder, OutputFile, MAX_OUTPUT};
use crate::services::image_codec::{
    self, shrink, AnimationFrame, AnimationInfo, Backdrop, FileFrames, FrameReader, FrameStep,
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
    /// 插件写好了、还没打开的下一批。
    written: Option<Written>,
    /// 透明动图垫的底色，整段定一次，每一批都用它。
    backdrop: Option<Backdrop>,
}

/// 插件写好的一批，还没打开。
struct Written {
    first: usize,
    count: usize,
    reply: FramesReply,
    file: OutputFile,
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
    /// 透明的还没垫底色。
    Single(image::RgbaImage),
}

impl PluginFrames {
    /// 打开一个文件。插件说只有一帧时为空，照静态图显示。
    pub(super) fn open(
        decoder: Decoder,
        path: &Path,
        max_edge: u32,
    ) -> Result<Option<Self>, FileFailure> {
        let written = ask(&decoder, path, 0, FIRST_BATCH, max_edge)?;
        let (frames, plays) = (written.reply.frame_count, written.reply.loop_count);
        let told = (written.reply.width, written.reply.height);
        if frames <= 1 {
            return Ok(None);
        }
        let batch = written
            .open(max_edge, None)
            .map_err(|reason| FileFailure::File(reason, FailedFor::Size(max_edge)))?;
        let (width, height) = batch.size();
        let info = AnimationInfo {
            frames: frames.min(MAX_FRAMES),
            width: told.0.unwrap_or(width).max(width),
            height: told.1.unwrap_or(height).max(height),
            delays: Vec::new(),
            plays: plays.filter(|plays| *plays > 0),
        };
        Ok(Some(Self {
            decoder,
            path: path.to_path_buf(),
            max_edge,
            info,
            batch,
            written: None,
            backdrop: None,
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

    fn prepare(&mut self, index: usize) -> Result<(), String> {
        if index >= self.info.frames {
            return Err("没有这一帧".into());
        }
        let written = self
            .written
            .as_ref()
            .is_some_and(|written| written.first == index);
        if !self.batch.holds(index) && !written {
            let count = self.batch_size().min(self.info.frames - index);
            let written = ask(&self.decoder, &self.path, index, count, self.max_edge)
                .map_err(FileFailure::into_reason)?;
            self.written = Some(written);
        }
        Ok(())
    }

    fn step(&mut self, index: usize) -> Result<FrameStep, String> {
        if let Some(written) = self.written.take() {
            self.batch = written.open(self.max_edge, self.backdrop)?;
        }
        if !self.batch.holds(index) {
            return Err("解码插件还没有交出这一帧".into());
        }
        self.batch.step(index, self.max_edge, &mut self.backdrop)
    }
}

impl Batch {
    fn size(&self) -> (u32, u32) {
        match &self.pictures {
            Pictures::Moving(frames) => (frames.info().width, frames.info().height),
            Pictures::Single(image) => image.dimensions(),
        }
    }

    fn holds(&self, index: usize) -> bool {
        (self.first..self.first + self.delays.len()).contains(&index)
    }

    /// 往第 `index` 帧走一步。`backdrop` 还没定时由这一批里第一张有内容的帧定下。
    fn step(
        &mut self,
        index: usize,
        max_edge: u32,
        backdrop: &mut Option<Backdrop>,
    ) -> Result<FrameStep, String> {
        let at = index - self.first;
        let image = match &mut self.pictures {
            Pictures::Moving(frames) => {
                let step = frames.step(at)?;
                *backdrop = backdrop.or(frames.backdrop());
                match step {
                    FrameStep::Ready(frame) => frame.image,
                    FrameStep::Passed(next) => return Ok(FrameStep::Passed(self.first + next)),
                }
            }
            Pictures::Single(image) => {
                *backdrop = backdrop.or_else(|| Backdrop::of(image));
                let mut image = image.clone();
                backdrop.unwrap_or_default().lay(&mut image);
                shrink(image, max_edge)
            }
        };
        Ok(FrameStep::Ready(AnimationFrame {
            index,
            delay_ms: self.delays.get(at).copied().ok_or("没有这一帧")?,
            image,
        }))
    }
}

/// 向插件要 `first` 起的 `count` 帧，等它写完。
fn ask(
    decoder: &Decoder,
    path: &Path,
    first: usize,
    count: usize,
    max_edge: u32,
) -> Result<Written, FileFailure> {
    let failed = |reason: String| FileFailure::File(reason, FailedFor::Size(max_edge));
    let file = decoder.output()?;
    let mut payload = decoder.payload(path, &file, max_edge)?;
    payload["first"] = first.into();
    payload["count"] = count.into();
    let reply = call_for_file(&decoder.plugin_id, &decoder.action, payload, max_edge)?;
    let reply = serde_json::from_value::<FramesReply>(reply)
        .map_err(|error| failed(format!("解码插件的结果看不懂：{error}")))?;
    file.check(MAX_OUTPUT).map_err(failed)?;
    Ok(Written {
        first,
        count,
        reply,
        file,
    })
}

impl Written {
    /// 打开插件写的文件。写的帧数和时长对不上时，按少的那个算。
    fn open(self, max_edge: u32, backdrop: Option<Backdrop>) -> Result<Batch, String> {
        let failed = |error: String| format!("解码插件写的帧读不出来：{error}");
        let (pictures, written) = match FileFrames::open(&self.file.0, max_edge).map_err(failed)? {
            Some(frames) => {
                let written = frames.info().frames;
                let frames = frames.with_backdrop(backdrop);
                (Pictures::Moving(Box::new(frames)), written)
            }
            None => {
                let image = image_codec::decode_file(&self.file.0, max_edge).map_err(failed)?;
                (Pictures::Single(image.into_rgba8()), 1)
            }
        };
        let mut delays = self.reply.delays_ms;
        delays.truncate(written.min(self.count));
        if delays.is_empty() {
            return Err("解码插件没有写每一帧停多久".into());
        }
        for delay in &mut delays {
            *delay = momobako_motion::shown_delay(*delay);
        }
        Ok(Batch {
            first: self.first,
            delays,
            pictures,
            _file: self.file,
        })
    }
}
