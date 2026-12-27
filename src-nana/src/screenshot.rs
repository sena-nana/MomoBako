//! 截一块屏幕：先把整个屏幕定住，压暗，拖出的一块是亮的，松手就要那一块。
//!
//! 只有 Windows 做了（`screenshot/windows.rs`），MomoBako 自己的代码，不进 NanaUI。别的平台说不支持。
//! 选区和那条字放在哪跟系统无关，写在这里好测。

#[cfg(windows)]
mod windows;

/// 这个系统上能不能截。
pub(crate) const SUPPORTED: bool = cfg!(windows);
pub(crate) const UNSUPPORTED: &str = "只有 Windows 上能截屏";

/// 拖得比这还小算点了一下，不算拖出了一块。
const SMALLEST: i32 = 4;

/// 一块，单位是屏幕像素，`right` 和 `bottom` 不含在内。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Area {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Area {
    /// 从一角拖到对角，往哪边拖都行，出了屏幕的截掉。太小时为空。
    fn dragged(from: (i32, i32), to: (i32, i32), (width, height): (i32, i32)) -> Option<Self> {
        let area = Self {
            left: from.0.min(to.0).max(0),
            top: from.1.min(to.1).max(0),
            right: from.0.max(to.0).min(width),
            bottom: from.1.max(to.1).min(height),
        };
        (area.width() >= SMALLEST && area.height() >= SMALLEST).then_some(area)
    }

    fn width(self) -> i32 {
        self.right - self.left
    }

    fn height(self) -> i32 {
        self.bottom - self.top
    }

    /// 那条字的左上角：选区下面靠左；下面放不下放上面，上面也放不下就放在选区里。
    fn caption(self, size: (i32, i32), gap: i32, (width, height): (i32, i32)) -> (i32, i32) {
        let x = self.left.min(width - size.0).max(0);
        let below = self.bottom + gap;
        let above = self.top - gap - size.1;
        let y = if below + size.1 <= height {
            below
        } else if above >= 0 {
            above
        } else {
            (self.bottom - gap - size.1).max(0)
        };
        (x, y)
    }
}

/// 从整屏的 BGRA 像素里切出一块，写成 PNG。
fn cut(pixels: &[u8], width: i32, area: Area) -> Result<Vec<u8>, String> {
    let mut rgba = Vec::with_capacity((area.width() * area.height() * 4) as usize);
    for y in area.top..area.bottom {
        let start = ((y * width + area.left) * 4) as usize;
        let row = pixels
            .get(start..start + (area.width() * 4) as usize)
            .ok_or("屏幕内容不完整")?;
        for pixel in row.chunks_exact(4) {
            // 桌面没有透明，系统给的第四个字节不能信。
            rgba.extend([pixel[2], pixel[1], pixel[0], 255]);
        }
    }
    let image = image::RgbaImage::from_raw(area.width() as u32, area.height() as u32, rgba)
        .ok_or("截下来的大小不对")?;
    let mut png = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|error| format!("写不成 PNG：{error}"))?;
    Ok(png.into_inner())
}

/// 请用户选一块，交回 PNG；按 Esc 或右键不截了时为空。会一直等到选完，放在任务线程里跑。
/// `folder` 是要收进去的文件夹的名字。
#[cfg(windows)]
pub(crate) fn take(folder: &str) -> Result<Option<Vec<u8>>, String> {
    windows::take(folder)
}

#[cfg(not(windows))]
pub(crate) fn take(_folder: &str) -> Result<Option<Vec<u8>>, String> {
    Err(UNSUPPORTED.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (i32, i32) = (100, 80);

    #[test]
    fn any_direction_gives_the_same_area() {
        let area = Area::dragged((10, 20), (50, 60), SCREEN);
        assert_eq!(area, Area::dragged((50, 60), (10, 20), SCREEN));
        assert_eq!(area, Area::dragged((50, 20), (10, 60), SCREEN));
        assert_eq!(Area::dragged((10, 10), (12, 60), SCREEN), None);
        let out = Area::dragged((90, 70), (400, 300), SCREEN).expect("area");
        assert_eq!((out.right, out.bottom), SCREEN);
    }

    #[test]
    fn the_caption_stays_on_screen() {
        let area = |top, bottom| Area {
            left: 80,
            top,
            right: 100,
            bottom,
        };
        assert_eq!(area(10, 30).caption((60, 10), 4, SCREEN), (40, 34));
        assert_eq!(area(30, 75).caption((60, 10), 4, SCREEN), (40, 16));
        assert_eq!(area(0, 80).caption((60, 10), 4, SCREEN), (40, 66));
    }

    #[test]
    fn a_cut_keeps_the_right_pixels() {
        let (width, height) = (8, 6);
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                pixels.extend([x as u8, y as u8, 7, 0]);
            }
        }
        let area = Area::dragged((2, 1), (7, 6), (width, height)).expect("area");
        let png = cut(&pixels, width, area).expect("png");
        let image = image::load_from_memory(&png).expect("image").to_rgba8();
        assert_eq!(image.dimensions(), (5, 5));
        assert_eq!(image.get_pixel(0, 0).0, [7, 1, 2, 255]);
        assert_eq!(image.get_pixel(4, 4).0, [7, 5, 6, 255]);
        assert!(cut(&pixels[..40], width, area).is_err());
    }
}
