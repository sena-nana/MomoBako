//! 动图的画布：把一帧帧的局部画面合成整张，三种格式共用。

use momobako_motion::{Dispose, Frame};

/// 每个像素几个字节。
const PIXEL: usize = 4;

pub(super) struct Canvas {
    width: usize,
    height: usize,
    /// 直通 alpha 的 RGBA。
    rgba: Vec<u8>,
    /// 画下一帧以前要做的收场。
    pending: Pending,
}

/// 画布里的一块，已经裁到画布以内。
#[derive(Clone, Copy)]
struct Area {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
}

enum Pending {
    Nothing,
    Clear(Area),
    /// 放回这一块原来的像素。只存这一块，不存整张。
    Restore(Area, Vec<u8>),
}

impl Canvas {
    pub(super) fn new(width: u32, height: u32) -> Self {
        let (width, height) = (width as usize, height as usize);
        Self {
            width,
            height,
            rgba: vec![0; width * height * PIXEL],
            pending: Pending::Nothing,
        }
    }

    pub(super) fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// 先给上一帧收场，再画这一帧。`patch` 是它自己那一块，超出画布的部分不画。
    pub(super) fn draw(&mut self, frame: &Frame, patch: &[u8]) -> Result<(), String> {
        let stride = frame.width as usize * PIXEL;
        if patch.len() != stride * frame.height as usize {
            return Err("这一帧的像素数量不对".into());
        }
        self.settle();
        let area = self.clip(frame);
        self.pending = match frame.dispose {
            Dispose::Keep => Pending::Nothing,
            Dispose::Clear => Pending::Clear(area),
            Dispose::Restore => Pending::Restore(area, self.copy(area)),
        };
        if area.width == 0 {
            return Ok(());
        }
        for (line, source) in patch.chunks_exact(stride).take(area.height).enumerate() {
            let source = &source[..area.width * PIXEL];
            let target = self.line(area, line);
            if frame.over {
                target
                    .chunks_exact_mut(PIXEL)
                    .zip(source.chunks_exact(PIXEL))
                    .for_each(|(under, over)| blend(under, over));
            } else {
                target.copy_from_slice(source);
            }
        }
        Ok(())
    }

    fn settle(&mut self) {
        match std::mem::replace(&mut self.pending, Pending::Nothing) {
            Pending::Nothing => {}
            Pending::Clear(area) => {
                for line in 0..area.height {
                    self.line(area, line).fill(0);
                }
            }
            Pending::Restore(area, saved) => {
                let stride = area.width * PIXEL;
                for line in 0..area.height {
                    let from = line * stride;
                    self.line(area, line)
                        .copy_from_slice(&saved[from..from + stride]);
                }
            }
        }
    }

    /// 裁到画布以内。完全在外面的宽高都是 0。
    fn clip(&self, frame: &Frame) -> Area {
        let left = (frame.x as usize).min(self.width);
        let top = (frame.y as usize).min(self.height);
        let width = (frame.width as usize).min(self.width - left);
        let height = (frame.height as usize).min(self.height - top);
        let empty = width == 0 || height == 0;
        Area {
            left: if empty { 0 } else { left },
            top: if empty { 0 } else { top },
            width: if empty { 0 } else { width },
            height: if empty { 0 } else { height },
        }
    }

    fn line(&mut self, area: Area, line: usize) -> &mut [u8] {
        let start = ((area.top + line) * self.width + area.left) * PIXEL;
        &mut self.rgba[start..start + area.width * PIXEL]
    }

    fn copy(&mut self, area: Area) -> Vec<u8> {
        let mut saved = Vec::with_capacity(area.width * area.height * PIXEL);
        for line in 0..area.height {
            saved.extend_from_slice(self.line(area, line));
        }
        saved
    }
}

/// 把一个像素叠在另一个上面，两边都是直通 alpha。
///
/// 结果的不透明度是 `上 + 下 ×（1 - 上）`，颜色按各自出的份量平均。
fn blend(under: &mut [u8], over: &[u8]) {
    let top = u32::from(over[3]);
    if top == 0 {
        return;
    }
    if top == 255 || under[3] == 0 {
        under.copy_from_slice(over);
        return;
    }
    // 份量都放大 255 倍，免得小数丢掉。
    let (above, below) = (top * 255, u32::from(under[3]) * (255 - top));
    let whole = above + below;
    for channel in 0..3 {
        let mixed = u32::from(over[channel]) * above + u32::from(under[channel]) * below;
        under[channel] = ((mixed + whole / 2) / whole) as u8;
    }
    under[3] = ((whole + 127) / 255) as u8;
}
