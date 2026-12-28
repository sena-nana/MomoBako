//! 颜色名和色系：「红色」这样的名字找的是一整个色系，不是一个色值。

/// `[r, g, b]` 属于哪个色系，名字和筛选条件里写的一样。
///
/// 算法：先按明暗和饱和度分出黑、白、灰，剩下的按色相分段；偏亮的红算粉色。
pub(in super::super) fn family([red, green, blue]: [i32; 3]) -> &'static str {
    let max = red.max(green).max(blue);
    let min = red.min(green).min(blue);
    let spread = max - min;
    if max < 48 {
        return "黑色";
    }
    // 饱和度不到 12% 的看不出颜色。
    if spread * 100 < max * 12 {
        return match max {
            0..=64 => "黑色",
            65..=224 => "灰色",
            _ => "白色",
        };
    }
    let part = |value: i32| value as f32 / spread as f32 * 60.0;
    let hue = if max == red {
        part(green - blue).rem_euclid(360.0)
    } else if max == green {
        120.0 + part(blue - red)
    } else {
        240.0 + part(red - green)
    };
    match hue {
        // 亮而不浓的红是粉。
        hue if !(15.0..345.0).contains(&hue) => {
            if min >= 140 {
                "粉色"
            } else {
                "红色"
            }
        }
        hue if hue < 42.0 => "橙色",
        hue if hue < 68.0 => "黄色",
        hue if hue < 160.0 => "绿色",
        hue if hue < 195.0 => "青色",
        hue if hue < 255.0 => "蓝色",
        hue if hue < 310.0 => "紫色",
        _ => "粉色",
    }
}

/// 条件里写的颜色名指的是哪个色系；不认得的名字只按文字找。
pub(in super::super) fn named(name: &str) -> Option<&'static str> {
    Some(match name.trim() {
        "红色" | "红" | "red" => "红色",
        "橙色" | "橙" | "orange" => "橙色",
        "黄色" | "黄" | "yellow" => "黄色",
        "绿色" | "绿" | "green" => "绿色",
        "青色" | "青" | "cyan" => "青色",
        "蓝色" | "蓝" | "blue" => "蓝色",
        "紫色" | "紫" | "purple" => "紫色",
        "粉色" | "粉" | "pink" => "粉色",
        "黑色" | "黑" | "black" => "黑色",
        "白色" | "白" | "white" => "白色",
        "灰色" | "灰" | "gray" | "grey" => "灰色",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{family, named};

    #[test]
    fn colors_fall_into_the_family_people_would_say() {
        for (rgb, expected) in [
            ([0xe0, 0x52, 0x52], "红色"),
            ([0x8b, 0x1a, 0x1a], "红色"),
            ([0xf4, 0xb6, 0xc2], "粉色"),
            ([0xe9, 0x4f, 0xa0], "粉色"),
            ([0xd9, 0x8b, 0x3d], "橙色"),
            ([0xf2, 0xd2, 0x3c], "黄色"),
            ([0x4f, 0x9d, 0x69], "绿色"),
            ([0x2a, 0xa8, 0xa8], "青色"),
            ([0x4c, 0x7b, 0xd9], "蓝色"),
            ([0x8b, 0x6b, 0xd6], "紫色"),
            ([0x12, 0x12, 0x16], "黑色"),
            ([0xf7, 0xf6, 0xf4], "白色"),
            ([0x8c, 0x92, 0x99], "灰色"),
        ] {
            assert_eq!(family(rgb), expected, "{rgb:02x?}");
        }
    }

    #[test]
    fn short_and_english_names_mean_the_same_family() {
        assert_eq!(named("红"), named("red"));
        assert_eq!(named("暖色"), None);
    }
}

/// 两种颜色的 RGB 直线距离在这个范围里算同一种颜色。
pub(in super::super) const CLOSE_COLOR: i32 = 48;

/// `#RRGGBB` 的三个分量，不分大小写。
pub(in super::super) fn hex_rgb(text: &str) -> Option<[i32; 3]> {
    let hex = text.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let value = i32::from_str_radix(hex, 16).ok()?;
    Some([value >> 16, (value >> 8) & 0xff, value & 0xff])
}

/// 两种颜色算不算同一种。
pub(in super::super) fn close_color(left: [i32; 3], right: [i32; 3]) -> bool {
    let distance: i32 = (0..3).map(|at| (left[at] - right[at]).pow(2)).sum();
    distance <= CLOSE_COLOR.pow(2)
}
