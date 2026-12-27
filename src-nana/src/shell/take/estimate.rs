//! 导出以后大概多大。只是给人心里有个数，按常见图片的压缩程度估，不解码。

use super::super::media_formats;
use super::Pick;
use crate::backend::services::repository::GroupShape;

/// 一个像素大概占几个字节。转不了的格式没有。
fn per_pixel(format: &str, quality: u8) -> Option<f64> {
    Some(match format {
        // JPEG 的大小随画质涨得很快，尤其过了 90。
        "jpeg" => match quality {
            0..=65 => 0.12,
            66..=80 => 0.17,
            81..=88 => 0.25,
            89..=95 => 0.4,
            _ => 0.8,
        },
        "png" => 1.6,
        "webp" => 1.1,
        "bmp" | "tiff" => 3.0,
        _ => return None,
    })
}

/// 估这几项导出以后的字节数。有文件夹、大小不明的，或者估不出的格式时没有。
pub(super) fn bytes(
    picks: &[Pick],
    format: Option<&str>,
    max_edge: Option<u32>,
    quality: u8,
) -> Option<u64> {
    picks
        .iter()
        .map(|pick| {
            let alike = Alike {
                picture: pick.is_picture(),
                extension: &pick.extension,
                pixels: pick.pixels,
                files: 1,
                bytes: pick.bytes?,
            };
            alike.after(format, max_edge, quality)
        })
        .sum()
}

/// 整组的，按扩展名和尺寸合起来算。整个文件夹里各是什么不知道，不转格式时才估得出。
pub(super) fn shapes(
    shapes: &[GroupShape],
    format: Option<&str>,
    max_edge: Option<u32>,
    quality: u8,
) -> Option<u64> {
    let one = |shape: &GroupShape| {
        if shape.folder && (format.is_some() || max_edge.is_some()) {
            return None;
        }
        let alike = Alike {
            picture: !shape.folder && media_formats::is_picture(&shape.extension),
            extension: &shape.extension,
            pixels: (shape.width, shape.height),
            files: shape.files,
            bytes: shape.bytes,
        };
        alike.after(format, max_edge, quality)
    };
    shapes.iter().map(one).sum()
}

/// 扩展名和尺寸都一样的几个文件。
struct Alike<'a> {
    picture: bool,
    extension: &'a str,
    pixels: (u32, u32),
    files: usize,
    /// 合起来多大。
    bytes: u64,
}

impl Alike<'_> {
    fn after(&self, format: Option<&str>, max_edge: Option<u32>, quality: u8) -> Option<u64> {
        let bytes = self.bytes;
        if !self.picture {
            return Some(bytes);
        }
        let same = format.is_none_or(|format| same_format(self.extension, format));
        let (width, height) = self.pixels;
        let longer = width.max(height);
        let shrunk = max_edge.filter(|edge| longer > *edge);
        if same && shrunk.is_none() && (longer > 0 || max_edge.is_none()) {
            return Some(bytes);
        }
        if longer == 0 {
            return None;
        }
        let ratio = shrunk.map_or(1.0, |edge| f64::from(edge) / f64::from(longer));
        let pixels = f64::from(width) * f64::from(height) * ratio * ratio;
        let after = match format.filter(|_| !same) {
            Some(format) => pixels * per_pixel(format, quality)? * self.files as f64,
            None => bytes as f64 * ratio * ratio,
        };
        Some(after as u64)
    }
}

fn same_format(extension: &str, format: &str) -> bool {
    extension == format || (format == "jpeg" && matches!(extension, "jpg" | "jpe" | "jfif"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(extension: &str, bytes: u64, pixels: (u32, u32)) -> Pick {
        Pick {
            extension: extension.into(),
            bytes: Some(bytes),
            pixels,
            ..Pick::default()
        }
    }

    #[test]
    fn untouched_files_keep_their_size() {
        let picks = [picture("png", 1000, (10, 10)), picture("mp4", 5000, (0, 0))];
        assert_eq!(bytes(&picks, None, None, 85), Some(6000));
        // 不放大，视频照原样。
        assert_eq!(bytes(&picks, None, Some(2000), 85), Some(6000));
        assert_eq!(bytes(&picks[..1], Some("png"), None, 85), Some(1000));
        assert_eq!(
            bytes(&[picture("jpg", 9, (0, 0))], Some("jpeg"), None, 85),
            Some(9)
        );
    }

    #[test]
    fn converted_pictures_follow_their_pixels() {
        let big = [picture("png", 9_000_000, (4000, 2000))];
        assert_eq!(bytes(&big, Some("jpeg"), Some(2000), 85), Some(500_000));
        assert_eq!(bytes(&big, None, Some(2000), 85), Some(2_250_000));
        assert_eq!(bytes(&big, Some("别的"), None, 85), None);
        assert_eq!(
            bytes(&[picture("png", 9, (0, 0))], Some("jpeg"), None, 85),
            None
        );
        let folder = Pick {
            folder: true,
            ..Pick::default()
        };
        assert_eq!(bytes(&[folder], None, None, 85), None);
    }

    #[test]
    fn groups_are_estimated_by_their_shapes() {
        let shape = |extension: &str, folder, files, bytes| GroupShape {
            extension: extension.into(),
            folder,
            width: 4000,
            height: 2000,
            files,
            bytes,
        };
        let pictures = [shape("png", false, 3, 9_000_000)];
        assert_eq!(shapes(&pictures, None, None, 85), Some(9_000_000));
        assert_eq!(
            shapes(&pictures, Some("jpeg"), Some(2000), 85),
            Some(1_500_000)
        );
        let folders = [shape("", true, 40, 700)];
        assert_eq!(shapes(&folders, None, None, 85), Some(700));
        assert_eq!(shapes(&folders, Some("jpeg"), None, 85), None);
    }
}
