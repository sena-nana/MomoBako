//! 导出以后大概多大。只是给人心里有个数，按常见图片的压缩程度估，不解码。

use super::Pick;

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
        .map(|pick| one(pick, format, max_edge, quality))
        .sum()
}

fn one(pick: &Pick, format: Option<&str>, max_edge: Option<u32>, quality: u8) -> Option<u64> {
    let bytes = pick.bytes?;
    if !pick.is_picture() {
        return Some(bytes);
    }
    let same = format.is_none_or(|format| same_format(&pick.extension, format));
    let (width, height) = pick.pixels;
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
        Some(format) => pixels * per_pixel(format, quality)?,
        None => bytes as f64 * ratio * ratio,
    };
    Some(after as u64)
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
}
