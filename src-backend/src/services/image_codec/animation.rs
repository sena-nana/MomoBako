//! 动图逐帧解码：GIF、APNG、动态 WebP。
//!
//! 帧表（位置、时长、怎么合成、放几遍）来自 `momobako-motion`，像素由各格式的解码库给，合成在 [`canvas`]。
//! 一次只留一张画布，要哪一帧就解到哪一帧；往回要时从头再来。整段动画从不一次解进内存，留几帧由播放的一方定。

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use image::RgbaImage;
use momobako_motion::{Format, Frame, Motion};

use super::{guarded, Backdrop};

mod canvas;
#[cfg(test)]
pub(crate) mod samples;
#[cfg(test)]
mod tests;

use canvas::Canvas;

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

/// 逐帧读一段动画。挨着往后读最省，往回读要重来。
pub trait FrameReader: Send {
    fn info(&self) -> &AnimationInfo;
    /// 读第几帧（从 0 数）。失败时更后面的也读不出来。
    fn read(&mut self, index: usize) -> Result<AnimationFrame, String>;
}

/// 宿主自己解的动图文件。
pub struct FileFrames {
    path: PathBuf,
    max_edge: u32,
    motion: Motion,
    info: AnimationInfo,
    running: Option<Running>,
}

/// 解到一半的状态。
struct Running {
    pixels: Pixels,
    canvas: Canvas,
    /// 下一个要解的帧。
    next: usize,
    /// 全程用一种底色，跟第一张有内容的帧定；逐帧各选各的会一闪一闪。
    backdrop: Option<Backdrop>,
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
        }))
    }

    /// 解到 `index`，把合成好的画面交回。
    fn compose(&mut self, index: usize) -> Result<RgbaImage, String> {
        let restart = self
            .running
            .as_ref()
            .is_none_or(|running| running.next > index);
        if restart {
            self.running = Some(Running {
                pixels: Pixels::open(&self.path, &self.motion)?,
                canvas: Canvas::new(self.motion.width, self.motion.height),
                next: 0,
                backdrop: None,
            });
        }
        let Some(running) = self.running.as_mut() else {
            return Err("动图没有打开".into());
        };
        while running.next <= index {
            let frame = &self.motion.frames[running.next];
            let patch = running.pixels.next(frame)?;
            running.canvas.draw(frame, &patch)?;
            if running.backdrop.is_none() {
                running.backdrop = Backdrop::of(running.canvas.rgba());
            }
            running.next += 1;
        }
        let mut rgba = running.canvas.rgba().to_vec();
        running.backdrop.unwrap_or_default().lay(&mut rgba);
        let image = RgbaImage::from_raw(self.motion.width, self.motion.height, rgba)
            .ok_or("动图的画面大小不对")?;
        Ok(shrink(image, self.max_edge))
    }
}

impl FrameReader for FileFrames {
    fn info(&self) -> &AnimationInfo {
        &self.info
    }

    fn read(&mut self, index: usize) -> Result<AnimationFrame, String> {
        let delay_ms = *self.info.delays.get(index).ok_or("没有这一帧")?;
        let composed = guarded(|| self.compose(index));
        // 出过错的解码库停在半路，下次从头来。
        let image = composed.inspect_err(|_| self.running = None)?;
        Ok(AnimationFrame {
            index,
            delay_ms,
            image,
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
    Webp(BufReader<File>),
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
            Format::Webp => Ok(Self::Webp(reader)),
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
            Self::Webp(reader) => {
                let image = webp_frame(reader, frame)?;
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

/// 解 WebP 的一帧：把它的图像数据装成一张单独的 WebP 再解。
///
/// `image` 自带的动画合成不清理放完的帧，局部帧也会错位，所以只用它解单张。
fn webp_frame(reader: &mut BufReader<File>, frame: &Frame) -> Result<RgbaImage, String> {
    let length = usize::try_from(frame.data.end - frame.data.start)
        .ok()
        .filter(|length| *length <= MAX_DECODER_BYTES)
        .ok_or("这一帧的数据太大")?;
    let mut data = vec![0; length];
    reader
        .seek(SeekFrom::Start(frame.data.start))
        .and_then(|_| reader.read_exact(&mut data))
        .map_err(|error| error.to_string())?;
    let mut body = b"WEBP".to_vec();
    // 透明度单独存的，前面要有写明带透明的头。
    if data.starts_with(b"ALPH") {
        body.extend(b"VP8X\x0A\0\0\0\x10\0\0\0");
        for side in [frame.width, frame.height] {
            body.extend(&(side - 1).to_le_bytes()[..3]);
        }
    }
    body.extend(data);
    let mut file = b"RIFF".to_vec();
    let size = u32::try_from(body.len()).map_err(|error| error.to_string())?;
    file.extend(size.to_le_bytes());
    file.extend(body);
    image::load_from_memory_with_format(&file, image::ImageFormat::WebP)
        .map(|image| image.into_rgba8())
        .map_err(|error| error.to_string())
}
