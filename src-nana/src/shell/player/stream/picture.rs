//! 把解码器给的 BGRA 画面缩到显示尺寸，换成界面纹理用的 RGBA。像素换算只有媒体基础用得上。

/// 一帧原始画面：每行 `stride` 字节，`bottom_up` 时第一行在最下面。只取左上角偏移后的可见区域。
#[cfg(any(windows, test))]
pub(super) struct Picture<'a> {
    pub bytes: &'a [u8],
    pub stride: usize,
    pub bottom_up: bool,
    /// 整帧的行数。自下而上存放时用它找行。
    pub rows: usize,
    pub crop: Crop,
}

/// 可见区域。编码尺寸常按 16 对齐，1080p 会多出 8 行不该显示的画面。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Crop {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

/// 放进 `fit` 框里的尺寸，保持显示比例，不放大。`aspect` 是像素宽高比（宽, 高），方像素是 (1, 1)。
pub(super) fn fitted(crop: Crop, aspect: (u32, u32), fit: (u32, u32)) -> (u32, u32) {
    let (wide, tall) = (f64::from(aspect.0.max(1)), f64::from(aspect.1.max(1)));
    let width = crop.width as f64 * wide / tall;
    let height = crop.height as f64;
    let scale = (f64::from(fit.0.max(1)) / width)
        .min(f64::from(fit.1.max(1)) / height)
        .min(1.0);
    (
        ((width * scale).round() as u32).max(1),
        ((height * scale).round() as u32).max(1),
    )
}

/// 一个方向上的取样：左右（或上下）两个源像素和后一个的权重（0–256）。
#[cfg(any(windows, test))]
fn taps(source: usize, target: usize) -> Vec<(usize, usize, u32)> {
    let step = source as f64 / target as f64;
    (0..target)
        .map(|index| {
            let at = ((index as f64 + 0.5) * step - 0.5).clamp(0.0, (source - 1) as f64);
            let first = at as usize;
            let weight = ((at - first as f64) * 256.0) as u32;
            (first, (first + 1).min(source - 1), weight)
        })
        .collect()
}

/// 缩放并换成 RGBA，不透明。
///
/// 算法：尺寸不变时逐行交换红蓝；要缩放时按双线性取样，横纵两个方向的取样位置和权重各算一次，全帧复用，
/// 每个通道用 8 位定点数插值。缓冲不够整帧时报错，不画半帧。
#[cfg(any(windows, test))]
pub(super) fn to_rgba(picture: &Picture<'_>, size: (u32, u32)) -> Result<Vec<u8>, String> {
    let crop = picture.crop;
    let inside = crop.width > 0
        && crop.height > 0
        && (crop.x + crop.width) * 4 <= picture.stride
        && crop.y + crop.height <= picture.rows
        && picture.stride.saturating_mul(picture.rows) <= picture.bytes.len();
    if !inside {
        return Err("视频帧缓冲不足".into());
    }
    let row = |y: usize| {
        let line = crop.y + y;
        let line = if picture.bottom_up {
            picture.rows - 1 - line
        } else {
            line
        };
        let start = line * picture.stride + crop.x * 4;
        &picture.bytes[start..start + crop.width * 4]
    };
    let (width, height) = (size.0 as usize, size.1 as usize);
    let mut rgba = Vec::with_capacity(width * height * 4);
    if (width, height) == (crop.width, crop.height) {
        for y in 0..height {
            for pixel in row(y).chunks_exact(4) {
                rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
            }
        }
        return Ok(rgba);
    }
    let columns = taps(crop.width, width);
    for (top, bottom, down) in taps(crop.height, height) {
        let (top, bottom) = (row(top), row(bottom));
        for &(left, right, across) in &columns {
            let sample = |channel: usize| {
                let mix = |line: &[u8]| {
                    u32::from(line[left * 4 + channel]) * (256 - across)
                        + u32::from(line[right * 4 + channel]) * across
                };
                ((mix(top) * (256 - down) + mix(bottom) * down + (1 << 15)) >> 16) as u8
            };
            rgba.extend_from_slice(&[sample(2), sample(1), sample(0), 255]);
        }
    }
    Ok(rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: Crop = Crop {
        x: 0,
        y: 0,
        width: 2,
        height: 2,
    };

    /// 缩进框里保持比例、不放大；非方像素先按显示比例算宽。
    #[test]
    fn pictures_fit_the_box_without_growing() {
        let full = Crop {
            width: 1920,
            height: 1080,
            ..WHOLE
        };
        assert_eq!(fitted(full, (1, 1), (1280, 720)), (1280, 720));
        assert_eq!(fitted(full, (1, 1), (640, 720)), (640, 360));
        assert_eq!(fitted(full, (1, 1), (3840, 2160)), (1920, 1080));
        let dvd = Crop {
            width: 720,
            height: 576,
            ..WHOLE
        };
        assert_eq!(fitted(dvd, (64, 45), (2000, 2000)), (1024, 576));
    }

    /// 红蓝换位；自下而上的画面翻正；可见区域以外的行列不画；缓冲不够整帧时报错。
    #[test]
    fn rows_are_flipped_cropped_and_swapped() {
        // 2×2，每行多 4 字节填充，自下而上：先存的是下面一行。
        let bytes = [
            [3, 2, 1, 0, 6, 5, 4, 0, 9, 9, 9, 9],
            [13, 12, 11, 0, 16, 15, 14, 0, 9, 9, 9, 9],
        ]
        .concat();
        let mut picture = Picture {
            bytes: &bytes,
            stride: 12,
            bottom_up: true,
            rows: 2,
            crop: WHOLE,
        };
        assert_eq!(
            to_rgba(&picture, (2, 2)).expect("原尺寸"),
            [11, 12, 13, 255, 14, 15, 16, 255, 1, 2, 3, 255, 4, 5, 6, 255]
        );
        picture.crop = Crop {
            x: 1,
            y: 0,
            width: 1,
            height: 1,
        };
        assert_eq!(to_rgba(&picture, (1, 1)).expect("裁剪"), [14, 15, 16, 255]);
        picture.rows = 3;
        assert!(to_rgba(&picture, (1, 1)).is_err());
    }

    /// 缩小时取邻近像素的平均。
    #[test]
    fn scaling_down_averages_neighbours() {
        let bytes = [0, 0, 0, 0, 200, 100, 40, 0].repeat(2);
        let picture = Picture {
            bytes: &bytes,
            stride: 8,
            bottom_up: false,
            rows: 2,
            crop: WHOLE,
        };
        assert_eq!(to_rgba(&picture, (1, 1)).expect("缩小"), [20, 50, 100, 255]);
    }
}
