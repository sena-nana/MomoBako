//! 测试用的小动图，三种格式都在这里现做。

use std::io::Cursor;

pub(crate) const CLEAR: [u8; 4] = [0, 0, 0, 0];
pub(crate) const RED: [u8; 4] = [255, 0, 0, 255];
pub(crate) const GREEN: [u8; 4] = [0, 255, 0, 255];
pub(crate) const BLUE: [u8; 4] = [0, 0, 255, 255];

/// 放完一帧怎么收场。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum After {
    Keep,
    Clear,
    Restore,
}

/// 一帧：位置、大小、逐个像素、多少毫秒、收场、是不是叠上去。
#[derive(Clone)]
pub(crate) struct Patch {
    pub at: (u32, u32),
    pub size: (u32, u32),
    pub pixels: Vec<[u8; 4]>,
    pub delay_ms: u16,
    pub after: After,
    pub over: bool,
}

impl Patch {
    /// 一种颜色的一块。
    pub(crate) fn filled(at: (u32, u32), size: (u32, u32), color: [u8; 4], after: After) -> Self {
        Self {
            at,
            size,
            pixels: vec![color; (size.0 * size.1) as usize],
            delay_ms: 80,
            after,
            over: true,
        }
    }

    fn bytes(&self) -> Vec<u8> {
        self.pixels.concat()
    }
}

/// `plays` 写的是放完以后再放几遍，0 是一直放，`None` 是不写。
pub(crate) fn gif(size: (u32, u32), plays: Option<u16>, frames: &[Patch]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder =
        gif::Encoder::new(&mut bytes, size.0 as u16, size.1 as u16, &[]).expect("GIF");
    if let Some(plays) = plays {
        let repeat = match plays {
            0 => gif::Repeat::Infinite,
            plays => gif::Repeat::Finite(plays),
        };
        encoder.set_repeat(repeat).expect("循环");
    }
    for patch in frames {
        let (width, height) = (patch.size.0 as u16, patch.size.1 as u16);
        let mut frame = gif::Frame::from_rgba(width, height, &mut patch.bytes());
        (frame.left, frame.top) = (patch.at.0 as u16, patch.at.1 as u16);
        frame.delay = patch.delay_ms / 10;
        frame.dispose = match patch.after {
            After::Keep => gif::DisposalMethod::Keep,
            After::Clear => gif::DisposalMethod::Background,
            After::Restore => gif::DisposalMethod::Previous,
        };
        encoder.write_frame(&frame).expect("帧");
    }
    drop(encoder);
    bytes
}

/// `hidden_still` 时先写一张不算在动画里的主图。第一帧要占满画布。
pub(crate) fn apng(size: (u32, u32), plays: u32, hidden_still: bool, frames: &[Patch]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, size.0, size.1);
    encoder.set_color(png::ColorType::Rgba);
    encoder
        .set_animated(frames.len() as u32, plays)
        .expect("动画");
    encoder.set_sep_def_img(hidden_still).expect("主图");
    let mut writer = encoder.write_header().expect("PNG");
    if hidden_still {
        let still = CLEAR.repeat((size.0 * size.1) as usize);
        writer.write_image_data(&still).expect("主图");
    }
    for patch in frames {
        writer
            .set_frame_dimension(patch.size.0, patch.size.1)
            .and_then(|()| writer.set_frame_position(patch.at.0, patch.at.1))
            .and_then(|()| writer.set_frame_delay(patch.delay_ms, 1000))
            .and_then(|()| {
                writer.set_dispose_op(match patch.after {
                    After::Keep => png::DisposeOp::None,
                    After::Clear => png::DisposeOp::Background,
                    After::Restore => png::DisposeOp::Previous,
                })
            })
            .and_then(|()| {
                writer.set_blend_op(if patch.over {
                    png::BlendOp::Over
                } else {
                    png::BlendOp::Source
                })
            })
            .and_then(|()| writer.write_image_data(&patch.bytes()))
            .expect("帧");
    }
    writer.finish().expect("PNG");
    bytes
}

/// WebP 的帧位置只能是双数。
pub(crate) fn webp(size: (u32, u32), plays: u16, frames: &[Patch]) -> Vec<u8> {
    let three = |value: u32| value.to_le_bytes()[..3].to_vec();
    let chunk = |kind: &[u8; 4], data: Vec<u8>| {
        let mut bytes = kind.to_vec();
        bytes.extend((data.len() as u32).to_le_bytes());
        bytes.extend(&data);
        bytes.resize(bytes.len() + data.len() % 2, 0);
        bytes
    };
    let mut body = b"WEBP".to_vec();
    let mut head = vec![0x12, 0, 0, 0];
    head.extend(three(size.0 - 1));
    head.extend(three(size.1 - 1));
    body.extend(chunk(b"VP8X", head));
    // 背景色写一个扎眼的，合成时不该用到。
    let mut control = vec![9, 200, 99, 255];
    control.extend(plays.to_le_bytes());
    body.extend(chunk(b"ANIM", control));
    for patch in frames {
        let mut single = Cursor::new(Vec::new());
        image::codecs::webp::WebPEncoder::new_lossless(&mut single)
            .encode(
                &patch.bytes(),
                patch.size.0,
                patch.size.1,
                image::ExtendedColorType::Rgba8,
            )
            .expect("WebP");
        let mut data = Vec::new();
        for value in [
            patch.at.0 / 2,
            patch.at.1 / 2,
            patch.size.0 - 1,
            patch.size.1 - 1,
            u32::from(patch.delay_ms),
        ] {
            data.extend(three(value));
        }
        assert!(patch.after != After::Restore, "WebP 没有这种收场");
        let clear = u8::from(patch.after == After::Clear);
        data.push(clear | u8::from(!patch.over) << 1);
        data.extend(&single.into_inner()[12..]);
        body.extend(chunk(b"ANMF", data));
    }
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((body.len() as u32).to_le_bytes());
    bytes.extend(body);
    bytes
}

/// 隔行存的 APNG。`png` 只会写不隔行的，这里照格式自己写，数据不压缩。
pub(crate) fn interlaced_apng(size: (u32, u32), frames: &[Patch]) -> Vec<u8> {
    let chunk = |kind: &[u8; 4], data: &[u8]| {
        let mut body = kind.to_vec();
        body.extend(data);
        let mut bytes = (data.len() as u32).to_be_bytes().to_vec();
        bytes.extend(&body);
        bytes.extend(crc(&body).to_be_bytes());
        bytes
    };
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut head = size.0.to_be_bytes().to_vec();
    head.extend(size.1.to_be_bytes());
    head.extend([8, 6, 0, 0, 1]);
    bytes.extend(chunk(b"IHDR", &head));
    let mut control = (frames.len() as u32).to_be_bytes().to_vec();
    control.extend([0; 4]);
    bytes.extend(chunk(b"acTL", &control));
    let mut sequence = 0_u32;
    let mut number = || {
        sequence += 1;
        (sequence - 1).to_be_bytes()
    };
    for (index, patch) in frames.iter().enumerate() {
        let mut control = number().to_vec();
        for value in [patch.size.0, patch.size.1, patch.at.0, patch.at.1] {
            control.extend(value.to_be_bytes());
        }
        control.extend(patch.delay_ms.to_be_bytes());
        control.extend(1000_u16.to_be_bytes());
        control.extend([0, u8::from(patch.over)]);
        bytes.extend(chunk(b"fcTL", &control));
        let data = stored(&adam7(patch));
        if index == 0 {
            bytes.extend(chunk(b"IDAT", &data));
        } else {
            bytes.extend(chunk(b"fdAT", &[number().to_vec(), data].concat()));
        }
    }
    bytes.extend(chunk(b"IEND", &[]));
    bytes
}

/// 按 Adam7 的七遍排像素，每行前面是「不滤波」的 0。
fn adam7(patch: &Patch) -> Vec<u8> {
    let (width, height) = (patch.size.0 as usize, patch.size.1 as usize);
    let passes = [
        (0, 0, 8, 8),
        (4, 0, 8, 8),
        (0, 4, 4, 8),
        (2, 0, 4, 4),
        (0, 2, 2, 4),
        (1, 0, 2, 2),
        (0, 1, 1, 2),
    ];
    let mut bytes = Vec::new();
    for (left, top, across, down) in passes {
        for y in (top..height).step_by(down) {
            if left < width {
                bytes.push(0);
            }
            for x in (left..width).step_by(across) {
                bytes.extend(patch.pixels[y * width + x]);
            }
        }
    }
    bytes
}

/// 不压缩的 zlib 数据。
fn stored(data: &[u8]) -> Vec<u8> {
    let length = data.len() as u16;
    let mut bytes = vec![0x78, 1, 1];
    bytes.extend(length.to_le_bytes());
    bytes.extend((!length).to_le_bytes());
    bytes.extend(data);
    let (mut low, mut high) = (1_u32, 0_u32);
    for byte in data {
        low = (low + u32::from(*byte)) % 65521;
        high = (high + low) % 65521;
    }
    bytes.extend((high << 16 | low).to_be_bytes());
    bytes
}

fn crc(data: &[u8]) -> u32 {
    let mut value = !0_u32;
    for byte in data {
        value ^= u32::from(*byte);
        for _ in 0..8 {
            value = value >> 1 ^ (0xEDB8_8320 & (value & 1).wrapping_neg());
        }
    }
    !value
}
