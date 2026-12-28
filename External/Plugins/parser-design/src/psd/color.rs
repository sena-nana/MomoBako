//! 把几个通道的一行换成 RGBA。文件里嵌着色彩配置的照配置换，没有的按常见的算法。

use std::path::Path;
use std::sync::Arc;

use moxcms::{ColorProfile, Layout, TransformExecutor, TransformOptions};

use super::plane::{Packed, Plane};
use crate::canvas::Rows;

/// 色彩模式，数字是文件里写的。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Bitmap,
    Gray,
    Indexed,
    Rgb,
    Cmyk,
    Multichannel,
    Duotone,
    Lab,
}

impl Mode {
    pub fn from_code(code: u16) -> Option<Self> {
        Some(match code {
            0 => Self::Bitmap,
            1 => Self::Gray,
            2 => Self::Indexed,
            3 => Self::Rgb,
            4 => Self::Cmyk,
            7 => Self::Multichannel,
            8 => Self::Duotone,
            9 => Self::Lab,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Bitmap => "位图",
            Self::Gray => "灰度",
            Self::Indexed => "索引",
            Self::Rgb => "RGB",
            Self::Cmyk => "CMYK",
            Self::Multichannel => "多通道",
            Self::Duotone => "双色调",
            Self::Lab => "Lab",
        }
    }

    /// 颜色占几个通道，再多的是透明度或选区。多通道的每个通道是一种油墨，前四个当青洋黄黑画。
    pub fn channels(self, stored: u16) -> u16 {
        match self {
            Self::Bitmap | Self::Gray | Self::Indexed | Self::Duotone => 1,
            Self::Rgb | Self::Lab => 3,
            Self::Cmyk => 4,
            Self::Multichannel => stored.clamp(1, 4),
        }
    }
}

type Transform = Arc<dyn TransformExecutor<u8> + Send + Sync>;

/// 怎么换颜色，整个文件一份。
#[derive(Clone)]
pub struct Converter {
    pub mode: Mode,
    /// 索引色的 256 个颜色，先全部红，再绿，再蓝。
    palette: Vec<u8>,
    profile: Option<Transform>,
}

impl Converter {
    pub fn new(mode: Mode, depth: u16, table: &[u8], profile: Option<&[u8]>) -> Self {
        // 32 位的按线性光换过了，配置里写的也是线性的，不能再换一次。
        let profile = profile.filter(|_| depth < 32);
        let profile = profile.and_then(|bytes| match transform(mode, bytes) {
            Ok(transform) => transform,
            Err(error) => {
                eprintln!("design colour profile not used: {error}");
                None
            }
        });
        Self {
            mode,
            palette: if mode == Mode::Indexed && table.len() >= 768 {
                table[..768].to_vec()
            } else {
                Vec::new()
            },
            profile,
        }
    }

    /// 一行颜色写进 `rgba`，透明度不动。
    fn convert(&self, planes: &[Vec<u8>], joined: &mut Vec<u8>, rgba: &mut [u8]) {
        let one = &planes[0];
        let pixels = rgba.chunks_exact_mut(4);
        if let Some(profile) = &self.profile {
            let width = one.len();
            joined.resize(width * planes.len() + width * 3, 0);
            let (from, to) = joined.split_at_mut(width * planes.len());
            for (channel, plane) in planes.iter().enumerate() {
                for (pixel, value) in from.chunks_exact_mut(planes.len()).zip(plane) {
                    // 文件里 255 是没有墨，配置里 0 是。
                    pixel[channel] = if self.mode == Mode::Cmyk {
                        255 - value
                    } else {
                        *value
                    };
                }
            }
            if profile.transform(from, to).is_ok() {
                for (pixel, color) in pixels.zip(to.chunks_exact(3)) {
                    pixel[..3].copy_from_slice(color);
                }
                return;
            }
        }
        let pixels = rgba.chunks_exact_mut(4).enumerate();
        match (self.mode, planes) {
            (Mode::Indexed, _) if !self.palette.is_empty() => {
                for (at, pixel) in pixels {
                    let index = usize::from(one[at]);
                    for channel in 0..3 {
                        pixel[channel] = self.palette[channel * 256 + index];
                    }
                }
            }
            (Mode::Lab, [l, a, b]) => {
                for (at, pixel) in pixels {
                    pixel[..3].copy_from_slice(&lab(l[at], a[at], b[at]));
                }
            }
            (Mode::Rgb, [r, g, b]) => {
                for (at, pixel) in pixels {
                    pixel[..3].copy_from_slice(&[r[at], g[at], b[at]]);
                }
            }
            (Mode::Cmyk, [c, m, y, k]) | (Mode::Multichannel, [c, m, y, k]) => {
                for (at, pixel) in pixels {
                    let dark = u32::from(k[at]);
                    let ink = |value: u8| ((u32::from(value) * dark + 127) / 255) as u8;
                    pixel[..3].copy_from_slice(&[ink(c[at]), ink(m[at]), ink(y[at])]);
                }
            }
            (Mode::Multichannel, [c, m, rest @ ..]) => {
                for (at, pixel) in pixels {
                    let yellow = rest.first().map_or(255, |y| y[at]);
                    pixel[..3].copy_from_slice(&[c[at], m[at], yellow]);
                }
            }
            _ => {
                for (at, pixel) in pixels {
                    pixel[..3].fill(one[at]);
                }
            }
        }
    }
}

/// 照文件里的色彩配置换成 sRGB。本来就是 sRGB 的不用换。
fn transform(mode: Mode, bytes: &[u8]) -> Result<Option<Transform>, String> {
    let layout = match mode {
        Mode::Rgb => Layout::Rgb,
        Mode::Gray | Mode::Duotone => Layout::Gray,
        // 库里四个通道的都叫 Rgba，按配置的种类当成 CMYK。
        Mode::Cmyk => Layout::Rgba,
        _ => return Ok(None),
    };
    // 名字里带 sRGB 又带 Linear 的是线性的，要换。
    let named = |word: &[u8]| memchr::memmem::find(bytes, word).is_some();
    if mode == Mode::Rgb && named(b"sRGB") && !named(b"inear") {
        return Ok(None);
    }
    let profile = ColorProfile::new_from_slice(bytes).map_err(|error| error.to_string())?;
    let made = profile.create_transform_8bit(
        layout,
        &ColorProfile::new_srgb(),
        Layout::Rgb,
        TransformOptions::default(),
    );
    made.map(Some).map_err(|error| error.to_string())
}

/// Lab（白点 D50）换成 sRGB。
fn lab(l: u8, a: u8, b: u8) -> [u8; 3] {
    let y = (f32::from(l) * 100.0 / 255.0 + 16.0) / 116.0;
    let x = y + (f32::from(a) - 128.0) / 500.0;
    let z = y - (f32::from(b) - 128.0) / 200.0;
    let open = |value: f32| {
        if value > 6.0 / 29.0 {
            value.powi(3)
        } else {
            (value - 4.0 / 29.0) * 108.0 / 841.0
        }
    };
    let (x, y, z) = (0.9642 * open(x), open(y), 0.8249 * open(z));
    let light = [
        3.133_856 * x - 1.616_867 * y - 0.490_615 * z,
        -0.978_768 * x + 1.916_142 * y + 0.033_454 * z,
        0.071_945 * x - 0.228_991 * y + 1.405_243 * z,
    ];
    light.map(|value| (crate::compose::from_light(value.clamp(0.0, 1.0)) * 255.0 + 0.5) as u8)
}

/// 几个通道合起来的一块画面。
pub struct Pixels<'a> {
    converter: &'a Converter,
    planes: Vec<Plane>,
    alpha: Option<Plane>,
    /// 合并图里半透明的地方掺了白，要去掉。
    on_white: bool,
    lines: Vec<Vec<u8>>,
    cover: Vec<u8>,
    joined: Vec<u8>,
}

impl<'a> Pixels<'a> {
    pub fn new(
        path: &Path,
        converter: &'a Converter,
        colors: &[Packed],
        alpha: Option<Packed>,
        on_white: bool,
    ) -> Result<Self, String> {
        let open = |packed: &Packed| Plane::open(path, *packed);
        let width = colors.first().ok_or("没有颜色通道")?.width as usize;
        Ok(Self {
            converter,
            planes: colors.iter().map(open).collect::<Result<_, _>>()?,
            alpha: alpha.as_ref().map(open).transpose()?,
            on_white,
            lines: vec![vec![0; width]; colors.len()],
            cover: vec![255; width],
            joined: Vec::new(),
        })
    }
}

impl Rows for Pixels<'_> {
    fn read(&mut self, row: u32, rgba: &mut [u8]) -> Result<(), String> {
        for (plane, line) in self.planes.iter_mut().zip(&mut self.lines) {
            plane.read(row, line)?;
        }
        if let Some(alpha) = &mut self.alpha {
            alpha.read(row, &mut self.cover)?;
        }
        self.converter.convert(&self.lines, &mut self.joined, rgba);
        for (pixel, cover) in rgba.chunks_exact_mut(4).zip(&self.cover) {
            pixel[3] = *cover;
            if self.on_white && (1..255).contains(cover) {
                let cover = i32::from(*cover);
                for value in &mut pixel[..3] {
                    let own = (i32::from(*value) - 255 + cover) * 255 / cover;
                    *value = own.clamp(0, 255) as u8;
                }
            }
        }
        Ok(())
    }
}

/// 蒙版：值放在红里，方便和颜色用同一套缩小。
pub struct Cover {
    pub plane: Plane,
    pub line: Vec<u8>,
    pub inverted: bool,
}

impl Rows for Cover {
    fn read(&mut self, row: u32, rgba: &mut [u8]) -> Result<(), String> {
        self.plane.read(row, &mut self.line)?;
        for (pixel, value) in rgba.chunks_exact_mut(4).zip(&self.line) {
            let value = if self.inverted { 255 - value } else { *value };
            pixel.copy_from_slice(&[value, value, value, 255]);
        }
        Ok(())
    }
}
