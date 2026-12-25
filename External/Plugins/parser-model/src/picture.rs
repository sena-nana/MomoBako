//! 贴图：解码、缩小、按材质的透明方式收拾，最后写成 PNG 或 JPEG。

use std::borrow::Cow;
use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageFormat, ImageReader, Limits, RgbaImage};

/// 源图片的边长上限，解开以后也不能超过 [`MAX_DECODED_BYTES`]。
const MAX_SOURCE_EDGE: u32 = 16_384;
const MAX_DECODED_BYTES: u64 = 300 * 1024 * 1024;
/// 原文件不超过这么大才照原样放进去，再大就重新压。
const MAX_KEPT_BYTES: usize = 4 * 1024 * 1024;
/// 同时解这么多张。
const WORKERS: usize = 4;

/// 材质怎么用贴图的不透明度。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Alpha {
    /// 不看，当成全不透明。
    #[default]
    Ignored,
    /// 达到这个值就不透明，否则全透明。
    Cut(u8),
    /// 半透明。
    Blended,
}

/// 收拾好的一张贴图。
#[derive(Clone, Debug)]
pub struct Picture {
    pub image: RgbaImage,
    /// 没动过的原文件和它的类型，能照原样放进 glTF 的才留。
    original: Option<(&'static str, Vec<u8>)>,
    /// 颜色一点都不能变，不许用 JPEG。
    exact: bool,
}

/// 要解的一张：怎么取字节，按扩展名猜的格式，怎么用不透明度。
pub struct Job<'a> {
    pub bytes: Box<dyn Fn() -> Result<Cow<'a, [u8]>, String> + Send + Sync + 'a>,
    pub hint: Option<ImageFormat>,
    pub alpha: Alpha,
}

/// 几张一起解。解不开的是空的，画的时候只用材质的颜色；到了时限剩下的都不解。
pub fn load(jobs: &[Job], edge: u32, deadline: Instant) -> Vec<Option<Picture>> {
    // 贴图越多每张越小，合起来才放得进一个文件。
    let edge = match jobs.len() {
        0..=40 => edge,
        41..=150 => edge.min(512),
        _ => edge.min(256),
    };
    let next = AtomicUsize::new(0);
    let done = Mutex::new(vec![None; jobs.len()]);
    let work = || {
        while let Some((at, job)) = {
            let at = next.fetch_add(1, Ordering::Relaxed);
            jobs.get(at).map(|job| (at, job))
        } {
            if Instant::now() > deadline {
                eprintln!("model texture {at} skipped, out of time");
                continue;
            }
            // 解码库遇到坏图可能中断，只算这一张没解开。
            let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.read(edge)));
            match read.unwrap_or_else(|_| Err("图片内容异常".into())) {
                Ok(picture) => {
                    if let Ok(mut done) = done.lock() {
                        done[at] = Some(picture);
                    }
                }
                Err(error) => eprintln!("model texture {at} not used: {error}"),
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..WORKERS.min(jobs.len()) {
            scope.spawn(work);
        }
    });
    done.into_inner().unwrap_or_default()
}

impl Job<'_> {
    fn read(&self, edge: u32) -> Result<Picture, String> {
        let bytes = (self.bytes)()?;
        let mut reader = ImageReader::new(Cursor::new(&bytes[..]))
            .with_guessed_format()
            .map_err(|error| error.to_string())?;
        if let (None, Some(hint)) = (reader.format(), self.hint) {
            reader.set_format(hint);
        }
        let mut limits = Limits::default();
        limits.max_image_width = Some(MAX_SOURCE_EDGE);
        limits.max_image_height = Some(MAX_SOURCE_EDGE);
        limits.max_alloc = Some(MAX_DECODED_BYTES);
        reader.limits(limits);
        let format = reader.format();
        let source = reader.decode().map_err(|error| error.to_string())?;
        if source.width() == 0 || source.height() == 0 {
            return Err("图片是空的".into());
        }
        let small = source.width() <= edge && source.height() <= edge;
        let plain = matches!(
            source,
            DynamicImage::ImageRgb8(_) | DynamicImage::ImageLuma8(_)
        );
        let blended = self.alpha == Alpha::Blended && matches!(source, DynamicImage::ImageRgba8(_));
        let usable = small && bytes.len() <= MAX_KEPT_BYTES;
        let kind = match format {
            Some(ImageFormat::Jpeg) if usable => Some("image/jpeg"),
            Some(ImageFormat::Png) if usable && (plain || blended) => Some("image/png"),
            _ => None,
        };
        let sized = if small {
            source
        } else {
            source.thumbnail(edge, edge)
        };
        let mut image = sized.into_rgba8();
        for pixel in image.pixels_mut() {
            pixel[3] = match self.alpha {
                Alpha::Ignored => 255,
                Alpha::Cut(least) => u8::from(pixel[3] >= least) * 255,
                Alpha::Blended => pixel[3],
            };
        }
        Ok(Picture {
            image,
            original: kind.map(|kind| (kind, bytes.into_owned())),
            exact: false,
        })
    }
}

impl Picture {
    /// 一种颜色一个像素的调色板，放在一张正方形的图里。
    pub fn palette(colors: &[[u8; 3]]) -> Self {
        let edge = palette_edge(colors.len());
        let image = RgbaImage::from_fn(edge, edge, |x, y| {
            let color = colors.get((y * edge + x) as usize);
            let [r, g, b] = color.copied().unwrap_or_default();
            image::Rgba([r, g, b, 255])
        });
        Self {
            image,
            original: None,
            exact: true,
        }
    }

    /// 写成 glTF 收的格式：不透明的大图用 JPEG，有透明的、小图和调色板用 PNG。
    pub fn encoded(&self) -> Result<(&'static str, Cow<'_, [u8]>), String> {
        if let Some((kind, bytes)) = &self.original {
            return Ok((kind, Cow::Borrowed(bytes)));
        }
        let mut out = Vec::new();
        let opaque = self.image.pixels().all(|pixel| pixel[3] == 255);
        let failed = |error: image::ImageError| format!("贴图写不出来（{error}）");
        if opaque && !self.exact && self.image.width().max(self.image.height()) > 256 {
            let rgb = DynamicImage::ImageRgba8(self.image.clone()).into_rgb8();
            rgb.write_with_encoder(JpegEncoder::new_with_quality(&mut out, 88))
                .map_err(failed)?;
            return Ok(("image/jpeg", Cow::Owned(out)));
        }
        self.image
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .map_err(failed)?;
        Ok(("image/png", Cow::Owned(out)))
    }
}

/// 放得下这么多颜色的正方形的边长。
fn palette_edge(colors: usize) -> u32 {
    (colors as f64).sqrt().ceil().max(1.0) as u32
}

/// 调色板里第几块颜色的贴图坐标，正对像素中心，插值时不会沾上旁边的颜色。
pub fn palette_spot(at: usize, colors: usize) -> [f32; 2] {
    let edge = palette_edge(colors) as usize;
    [at % edge, at / edge].map(|cell| (cell as f32 + 0.5) / edge as f32)
}
