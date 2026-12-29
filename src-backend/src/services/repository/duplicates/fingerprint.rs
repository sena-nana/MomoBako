//! 一张图的指纹：从缩略图算，缩放、换格式、调亮度、裁一圈边、加几个字以后仍然相近。
//!
//! 算法（感知哈希加两道核对，都从缩到 32×32 的图里来）：
//! 1. 亮度做余弦变换，取最低频的 16×16 个，去掉第一个（整体亮度），比中位数大的记 1，得 255 位；另取 8×8 的 63 位
//!    做粗筛，十万张两两比时先只看它。
//! 2. 16×16 的亮度：两张图的相关系数，不受明暗和对比度影响，挡住低频碰巧一样的。
//! 3. 4×4 的色彩：先按平均亮度折算，看差得最多的一格，挡住构图一样、颜色不同的。
//!
//! 裁过边的图每个像素都挪了位置，所以另记一份「去掉四边各 5%」的，比的时候整张对整张、整张对去边的都试。
//!
//! 门槛怎么定的见 `tests/accuracy.rs`：它现画几类最容易认错的图，量漏报和误报。改算法时加大 [`VERSION`]，旧结果会重算。

use image::{imageops, DynamicImage, GenericImageView, RgbImage};

/// 算法的版本，写进 `analysis.model_version`。
pub(in super::super) const VERSION: &str = "1";
/// 缩到这么大再算。
const EDGE: usize = 32;
/// 记几乘几的亮度和色彩。
const TONES: usize = 16;
const COLORS: usize = 4;
/// 存下来的字节数，见 [`Fingerprint::to_bytes`]。
const BYTES: usize = 8 + 2 * (32 + TONES * TONES) + COLORS * COLORS * 2;
/// 去边的那份每边去掉百分之几。
const TRIM_PERCENT: u32 = 5;
/// 亮度的起伏比它还小的（纯色、空白页）没有可比的画面。
const FLAT: f32 = 2.0;
/// 亮度几乎处处一样时不看哈希：大片纯色的图高频接近零，压缩一次那些位就乱跳。
const NEARLY_EQUAL: f32 = 0.99;
/// 色彩按这个平均亮度折算；暗到这以下的不再放大。
const COLOR_LUMA: f32 = 110.0;
const DARKEST: f32 = 16.0;

/// 像到什么程度才算。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Closeness {
    /// 同一张图的不同尺寸、格式和明暗。
    Very,
    /// 还有裁过边的、加了字的。
    Somewhat,
}

impl Closeness {
    /// 哈希最多差几位、相关系数至少多少、色彩最多差多少。
    fn limits(self) -> (u32, f32, u8) {
        match self {
            Self::Very => (48, 0.90, 24),
            Self::Somewhat => (70, 0.70, 24),
        }
    }
}

/// 粗筛最多差几位：门槛以内的图几乎都在里面，不相干的只有不到百分之一。
pub(super) const COARSE: u32 = 22;

/// 一个取景下的哈希和亮度。
#[derive(Clone, Debug, PartialEq)]
struct Look {
    hash: [u64; 4],
    tones: [u8; TONES * TONES],
    /// 亮度的平均值，和减去它以后的长度。
    mean: f32,
    length: f32,
}

impl Look {
    fn new(hash: [u64; 4], tones: [u8; TONES * TONES]) -> Self {
        let mean = tones.iter().map(|tone| f32::from(*tone)).sum::<f32>() / tones.len() as f32;
        let length = tones
            .iter()
            .map(|tone| (f32::from(*tone) - mean).powi(2))
            .sum::<f32>()
            .sqrt();
        Self {
            hash,
            tones,
            mean,
            length,
        }
    }

    fn is_like(&self, other: &Self, bits: u32, correlation: f32) -> bool {
        let differing: u32 = self
            .hash
            .iter()
            .zip(&other.hash)
            .map(|(one, two)| (one ^ two).count_ones())
            .sum();
        let alike = self.correlation(other);
        (differing <= bits && alike >= correlation) || alike >= NEARLY_EQUAL
    }

    fn correlation(&self, other: &Self) -> f32 {
        let product: u32 = self
            .tones
            .iter()
            .zip(&other.tones)
            .map(|(one, two)| u32::from(*one) * u32::from(*two))
            .sum();
        let shared = self.mean * other.mean * self.tones.len() as f32;
        (product as f32 - shared) / (self.length * other.length).max(f32::EPSILON)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(in super::super) struct Fingerprint {
    coarse: u64,
    whole: Look,
    trimmed: Look,
    colors: [i8; COLORS * COLORS * 2],
}

impl Fingerprint {
    /// 从缩略图算。没有起伏的图（纯色、空白页）交回空：它们互相都像，比了没有意义。
    pub(in super::super) fn of(thumbnail: &DynamicImage) -> Option<Self> {
        let (width, height) = thumbnail.dimensions();
        if width == 0 || height == 0 {
            return None;
        }
        let small = shrink(thumbnail);
        let luma = luma_of(&small);
        let waves = low_waves(&luma);
        let whole = look(&luma, &waves);
        if whole.length < FLAT * TONES as f32 {
            return None;
        }
        let (left, top) = (width * TRIM_PERCENT / 100, height * TRIM_PERCENT / 100);
        let inner = thumbnail.crop_imm(left, top, width - 2 * left, height - 2 * top);
        let inner = luma_of(&shrink(&inner));
        Some(Self {
            coarse: above_median(&waves, 8)[0],
            whole,
            trimmed: look(&inner, &low_waves(&inner)),
            colors: colors_of(&small),
        })
    }

    pub(super) fn coarse(&self) -> u64 {
        self.coarse
    }

    /// 是不是够像。两边对调结果一样。
    pub(super) fn is_like(&self, other: &Self, closeness: Closeness) -> bool {
        let (bits, correlation, color) = closeness.limits();
        (self.coarse ^ other.coarse).count_ones() <= COARSE
            && self
                .colors
                .iter()
                .zip(&other.colors)
                .all(|(one, two)| one.abs_diff(*two) <= color)
            && [
                (&self.whole, &other.whole),
                (&self.trimmed, &other.whole),
                (&self.whole, &other.trimmed),
            ]
            .iter()
            .any(|(one, two)| one.is_like(two, bits, correlation))
    }

    pub(in super::super) fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(BYTES);
        bytes.extend(self.coarse.to_le_bytes());
        for look in [&self.whole, &self.trimmed] {
            for word in look.hash {
                bytes.extend(word.to_le_bytes());
            }
            bytes.extend(look.tones);
        }
        bytes.extend(self.colors.iter().map(|value| value.to_le_bytes()[0]));
        bytes
    }

    /// 长度不对的（别的版本写的、坏的）交回空。
    pub(in super::super) fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != BYTES {
            return None;
        }
        let word = |at: usize| -> Option<u64> {
            Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
        };
        let look = |at: usize| -> Option<Look> {
            let hash = [word(at)?, word(at + 8)?, word(at + 16)?, word(at + 24)?];
            let tones = bytes.get(at + 32..at + 32 + TONES * TONES)?;
            Some(Look::new(hash, tones.try_into().ok()?))
        };
        let step = 32 + TONES * TONES;
        let mut colors = [0; COLORS * COLORS * 2];
        for (color, byte) in colors.iter_mut().zip(&bytes[8 + 2 * step..]) {
            *color = i8::from_le_bytes([*byte]);
        }
        Some(Self {
            coarse: word(0)?,
            whole: look(8)?,
            trimmed: look(8 + step)?,
            colors,
        })
    }
}

fn shrink(image: &DynamicImage) -> RgbImage {
    imageops::thumbnail(&image.to_rgb8(), EDGE as u32, EDGE as u32)
}

fn luma_of(small: &RgbImage) -> Vec<f32> {
    small
        .pixels()
        .map(|pixel| {
            let [red, green, blue] = pixel.0.map(f32::from);
            0.299 * red + 0.587 * green + 0.114 * blue
        })
        .collect()
}

/// 余弦变换里最低频的 16×16 个，一行一行排。
fn low_waves(luma: &[f32]) -> Vec<f32> {
    let wave = |frequency: usize, at: usize| {
        let turn = std::f32::consts::PI * (2 * at + 1) as f32 * frequency as f32;
        (turn / (2 * EDGE) as f32).cos()
    };
    // 先横着变换每一行，再竖着变换每一列。
    let mut rows = vec![0.0; EDGE * TONES];
    for y in 0..EDGE {
        for u in 0..TONES {
            rows[y * TONES + u] = (0..EDGE).map(|x| luma[y * EDGE + x] * wave(u, x)).sum();
        }
    }
    let mut waves = vec![0.0; TONES * TONES];
    for v in 0..TONES {
        for u in 0..TONES {
            waves[v * TONES + u] = (0..EDGE).map(|y| rows[y * TONES + u] * wave(v, y)).sum();
        }
    }
    waves
}

/// 最低频的 `edge`×`edge` 个里，除了第一个，哪些比中位数大。
fn above_median(waves: &[f32], edge: usize) -> [u64; 4] {
    let picked: Vec<f32> = (0..edge * edge)
        .skip(1)
        .map(|index| waves[index / edge * TONES + index % edge])
        .collect();
    let mut sorted = picked.clone();
    sorted.sort_by(f32::total_cmp);
    let median = sorted[sorted.len() / 2];
    let mut bits = [0_u64; 4];
    for (index, value) in picked.iter().enumerate() {
        if *value > median {
            bits[index / 64] |= 1 << (index % 64);
        }
    }
    bits
}

fn look(luma: &[f32], waves: &[f32]) -> Look {
    let step = EDGE / TONES;
    let mut tones = [0_u8; TONES * TONES];
    for (index, tone) in tones.iter_mut().enumerate() {
        let (left, top) = (index % TONES * step, index / TONES * step);
        let sum: f32 = (0..step * step)
            .map(|cell| luma[(top + cell / step) * EDGE + left + cell % step])
            .sum();
        *tone = (sum / (step * step) as f32).round() as u8;
    }
    Look::new(above_median(waves, TONES), tones)
}

fn colors_of(small: &RgbImage) -> [i8; COLORS * COLORS * 2] {
    let step = EDGE / COLORS;
    let mut sums = [[0.0_f32; 3]; COLORS * COLORS];
    for (x, y, pixel) in small.enumerate_pixels() {
        let cell = y as usize / step * COLORS + x as usize / step;
        for (sum, value) in sums[cell].iter_mut().zip(pixel.0) {
            *sum += f32::from(value) / (step * step) as f32;
        }
    }
    let luma = |[red, green, blue]: [f32; 3]| 0.299 * red + 0.587 * green + 0.114 * blue;
    let mean = sums.iter().copied().map(luma).sum::<f32>() / sums.len() as f32;
    let gain = COLOR_LUMA / mean.max(DARKEST);
    let mut colors = [0; COLORS * COLORS * 2];
    for (cell, sum) in sums.into_iter().enumerate() {
        let [red, _, blue] = sum;
        // 转成整数时超出的自动截到两头。
        colors[2 * cell] = ((blue - luma(sum)) * 0.564 * gain).round() as i8;
        colors[2 * cell + 1] = ((red - luma(sum)) * 0.713 * gain).round() as i8;
    }
    colors
}
