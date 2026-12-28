//! 动图逐帧解码：GIF、APNG、动态 WebP。
//!
//! 帧表（位置、时长、怎么合成、放几遍）来自 `momobako-motion`，像素由各格式的解码库给，合成在 [`canvas`]。
//! 一次只留一张画布，一步只解一帧，路过的帧只合成、不往外拷；往回要时从头再来。整段动画从不一次解进内存，
//! 留几帧由播放的一方定。

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use image::RgbaImage;
use momobako_motion::{Format, Frame, Motion};

use super::{guarded, Backdrop};

mod canvas;
#[cfg(test)]
pub(crate) mod samples;
#[cfg(test)]
mod tests;
mod webp;

use canvas::Canvas;
use webp::webp_frame;

/// 画布最多这么多像素（合成时占 64 MB）。更大的动图只显示第一帧。
const MAX_CANVAS_PIXELS: u64 = 16 * 1024 * 1024;
/// 解码库自己最多用多少内存。
const MAX_DECODER_BYTES: usize = 128 * 1024 * 1024;

/// 一段动画的样子。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AnimationInfo {
    pub frames: usize,
    /// 原来的宽高，不是缩小以后的。
    pub width: u32,
    pub height: u32,
    /// 每帧停多久（毫秒）。解码插件给的动画要取到那一帧才知道，这里是空的。
    pub delays: Vec<u32>,
    /// 放几遍，没有值时一直循环。
    pub plays: Option<u32>,
}

/// 合成好、垫了底色的一帧。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnimationFrame {
    pub index: usize,
    pub delay_ms: u32,
    pub image: RgbaImage,
}

/// 往要的那一帧走一步的结果。
#[derive(Debug)]
pub enum FrameStep {
    /// 就是要的那一帧。
    Ready(AnimationFrame),
    /// 路过了一帧，没有往外拷。接下来解第几帧。
    Passed(usize),
}

/// 逐帧读一段动画。挨着往后读最省，往回读要重来。失败时更后面的也读不出来。
pub trait FrameReader: Send {
    fn info(&self) -> &AnimationInfo;
    /// 往第 `index` 帧（从 0 数）走一步，最多解一帧。往后跳很多帧时要走很多步，两步之间可以停下或改主意。
    fn step(&mut self, index: usize) -> Result<FrameStep, String>;
    /// 走这一步以前要等别的进程的事，例如让解码插件写出下一批。宿主自己解的没有。
    fn prepare(&mut self, _index: usize) -> Result<(), String> {
        Ok(())
    }
    /// 一直走到第 `index` 帧。
    fn read(&mut self, index: usize) -> Result<AnimationFrame, String> {
        loop {
            self.prepare(index)?;
            if let FrameStep::Ready(frame) = self.step(index)? {
                return Ok(frame);
            }
        }
    }
}

/// 宿主自己解的动图文件。
pub struct FileFrames {
    path: PathBuf,
    max_edge: u32,
    motion: Motion,
    info: AnimationInfo,
    running: Option<Running>,
    /// 全程用一种底色，跟第一张有内容的帧定；逐帧各选各的会一闪一闪。
    backdrop: Option<Backdrop>,
}

/// 解到一半的状态。
struct Running {
    pixels: Pixels,
    canvas: Canvas,
    /// 下一个要解的帧。
    next: usize,
}

impl FileFrames {
    /// 打开一个文件，画面最长边不超过 `max_edge`。不是动图、画布太大时为空，照静态图显示。
    pub fn open(path: &Path, max_edge: u32) -> Result<Option<Self>, String> {
        let file = File::open(path).map_err(|error| format!("动图打不开：{error}"))?;
        let motion = momobako_motion::read(&mut BufReader::new(file))
            .map_err(|error| format!("动图读不出来：{error}"))?;
        let Some(motion) = motion.filter(Motion::animated) else {
            return Ok(None);
        };
        let pixels = u64::from(motion.width) * u64::from(motion.height);
        if pixels == 0 || pixels > MAX_CANVAS_PIXELS {
            crate::app_log!(
                "warn",
                "image",
                "animationTooLarge",
                "动图的画布太大，只显示第一帧。",
                serde_json::json!({
                    "path": path.display().to_string(),
                    "width": motion.width,
                    "height": motion.height,
                })
            );
            return Ok(None);
        }
        let info = AnimationInfo {
            frames: motion.frames.len(),
            width: motion.width,
            height: motion.height,
            delays: motion.frames.iter().map(|frame| frame.delay_ms).collect(),
            plays: motion.plays,
        };
        Ok(Some(Self {
            path: path.to_path_buf(),
            max_edge: max_edge.max(1),
            motion,
            info,
            running: None,
            backdrop: None,
        }))
    }

    /// 整段定下的底色。还没解到有内容的帧时没有。
    pub(crate) fn backdrop(&self) -> Option<Backdrop> {
        self.backdrop
    }

    /// 用已经定好的底色，几批帧拼成一段时各批用同一种。
    pub(crate) fn with_backdrop(mut self, backdrop: Option<Backdrop>) -> Self {
        self.backdrop = backdrop;
        self
    }

    /// 往 `index` 解一帧；解到它时把合成好的画面交回。
    fn compose(&mut self, index: usize) -> Result<Option<RgbaImage>, String> {
        let restart = self
            .running
            .as_ref()
            .is_none_or(|running| running.next > index);
        if restart {
            self.running = Some(Running {
                pixels: Pixels::open(&self.path, &self.motion)?,
                canvas: Canvas::new(self.motion.width, self.motion.height),
                next: 0,
            });
        }
        let Some(running) = self.running.as_mut() else {
            return Err("动图没有打开".into());
        };
        let frame = &self.motion.frames[running.next];
        let patch = running.pixels.next(frame)?;
        running.canvas.draw(frame, &patch)?;
        if self.backdrop.is_none() {
            self.backdrop = Backdrop::of(running.canvas.rgba());
        }
        running.next += 1;
        if running.next <= index {
            return Ok(None);
        }
        let mut rgba = running.canvas.rgba().to_vec();
        self.backdrop.unwrap_or_default().lay(&mut rgba);
        let image = RgbaImage::from_raw(self.motion.width, self.motion.height, rgba)
            .ok_or("动图的画面大小不对")?;
        Ok(Some(shrink(image, self.max_edge)))
    }
}

impl FrameReader for FileFrames {
    fn info(&self) -> &AnimationInfo {
        &self.info
    }

    fn step(&mut self, index: usize) -> Result<FrameStep, String> {
        let delay_ms = *self.info.delays.get(index).ok_or("没有这一帧")?;
        let composed = guarded(|| self.compose(index));
        // 出过错的解码库停在半路，下次从头来。
        let composed = composed.inspect_err(|_| self.running = None)?;
        Ok(match composed {
            Some(image) => FrameStep::Ready(AnimationFrame {
                index,
                delay_ms,
                image,
            }),
            None => FrameStep::Passed(self.running.as_ref().map_or(0, |running| running.next)),
        })
    }
}

/// 最长边缩到不超过 `max_edge`，本来就小的不动。
pub(crate) fn shrink(image: RgbaImage, max_edge: u32) -> RgbaImage {
    let edge = image.width().max(image.height());
    if edge <= max_edge {
        return image;
    }
    let side = |side: u32| {
        let scaled = u64::from(side) * u64::from(max_edge) / u64::from(edge);
        u32::try_from(scaled).unwrap_or(max_edge).max(1)
    };
    image::imageops::thumbnail(&image, side(image.width()), side(image.height()))
}

/// 按顺序给出每一帧自己那一块的像素（直通 alpha 的 RGBA）。
enum Pixels {
    Gif(Box<gif::Decoder<BufReader<File>>>),
    Png(Box<png::Reader<BufReader<File>>>, Vec<u8>),
    /// 后面是画布的宽高。
    Webp(BufReader<File>, (u32, u32)),
}

impl Pixels {
    fn open(path: &Path, motion: &Motion) -> Result<Self, String> {
        let file = File::open(path).map_err(|error| error.to_string())?;
        let reader = BufReader::new(file);
        match motion.format {
            Format::Gif => {
                let mut options = gif::DecodeOptions::new();
                options.set_color_output(gif::ColorOutput::RGBA);
                let limit = std::num::NonZeroU64::new(MAX_DECODER_BYTES as u64);
                if let Some(limit) = limit {
                    options.set_memory_limit(gif::MemoryLimit::Bytes(limit));
                }
                let decoder = options.read_info(reader).map_err(|error| error.to_string());
                Ok(Self::Gif(Box::new(decoder?)))
            }
            Format::Png => {
                let limits = png::Limits {
                    bytes: MAX_DECODER_BYTES,
                };
                let mut decoder = png::Decoder::new_with_limits(reader, limits);
                decoder.set_transformations(
                    png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
                );
                let mut reader = decoder.read_info().map_err(|error| error.to_string())?;
                let size = reader.output_buffer_size().ok_or("画面太大")?;
                let mut buffer = vec![0; size];
                if motion.hidden_still {
                    reader
                        .next_frame(&mut buffer)
                        .map_err(|error| error.to_string())?;
                }
                Ok(Self::Png(Box::new(reader), buffer))
            }
            Format::Webp => Ok(Self::Webp(reader, (motion.width, motion.height))),
        }
    }

    fn next(&mut self, frame: &Frame) -> Result<Vec<u8>, String> {
        let (width, height, rgba) = match self {
            Self::Gif(decoder) => {
                let picture = decoder
                    .read_next_frame()
                    .map_err(|error| error.to_string())?
                    .ok_or("动图提前结束了")?;
                (
                    u32::from(picture.width),
                    u32::from(picture.height),
                    picture.buffer.to_vec(),
                )
            }
            Self::Png(reader, buffer) => {
                let info = reader
                    .next_frame(buffer)
                    .map_err(|error| error.to_string())?;
                if reader.info().interlaced {
                    close_rows(reader, buffer, &info)?;
                }
                let pixels = &buffer[..info.buffer_size()];
                let rgba = match info.color_type {
                    png::ColorType::Rgba => pixels.to_vec(),
                    png::ColorType::GrayscaleAlpha => pixels
                        .chunks_exact(2)
                        .flat_map(|pixel| [pixel[0], pixel[0], pixel[0], pixel[1]])
                        .collect(),
                    other => return Err(format!("不认得的颜色格式：{other:?}")),
                };
                (info.width, info.height, rgba)
            }
            Self::Webp(reader, canvas) => {
                let image = webp_frame(reader, frame, *canvas)?;
                (image.width(), image.height(), image.into_raw())
            }
        };
        if (width, height) != (frame.width, frame.height) {
            return Err(format!(
                "这一帧写的是 {} × {}，解出来是 {width} × {height}",
                frame.width, frame.height
            ));
        }
        Ok(rgba)
    }
}

/// 隔行的局部帧，`png` 按整张画布的宽度一行行放，行与行之间有空隙；收紧成挨着的。
fn close_rows(
    reader: &png::Reader<BufReader<File>>,
    buffer: &mut [u8],
    info: &png::OutputInfo,
) -> Result<(), String> {
    let stride = reader
        .output_line_size(reader.info().width)
        .ok_or("画面太大")?;
    let line = info.line_size;
    if line < stride {
        for row in 1..info.height as usize {
            buffer.copy_within(row * stride..row * stride + line, row * line);
        }
    }
    Ok(())
}
