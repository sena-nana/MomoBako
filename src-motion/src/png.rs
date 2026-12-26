//! PNG 的帧表：逐块看，画面数据只跳过。没有动画的 PNG 走到画面就停。

use std::io::{self, BufRead, Seek};

use crate::{shown_delay, skip, take, Dispose, Format, Frame, Motion, MAX_FRAMES};

const SIGNATURE: u64 = 8;

pub(crate) fn read<R: BufRead + Seek>(reader: &mut R) -> io::Result<Option<Motion>> {
    skip(reader, SIGNATURE)?;
    let mut motion = None;
    let mut still = None;
    let mut animation = None;
    let mut seen_picture = false;
    while let Some(head) = take::<8>(reader)? {
        let length = u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]));
        // 每块末尾有 4 字节校验。
        let mut rest = length + 4;
        match &head[4..] {
            b"IHDR" if length >= 8 => {
                let Some(size) = take::<8>(reader)? else {
                    break;
                };
                rest -= 8;
                let (width, height) = (number(&size, 0), number(&size, 4));
                motion = Some(Motion::new(Format::Png, width, height));
                still = Some(Frame {
                    delay_ms: shown_delay(0),
                    width,
                    height,
                    ..Frame::default()
                });
            }
            b"acTL" if length >= 8 && !seen_picture => {
                let Some(control) = take::<8>(reader)? else {
                    break;
                };
                rest -= 8;
                let plays = number(&control, 4);
                animation = Some((number(&control, 0), (plays > 0).then_some(plays)));
            }
            b"fcTL" if length >= 26 && animation.is_some() => {
                let Some(control) = take::<26>(reader)? else {
                    break;
                };
                rest -= 26;
                if let Some(motion) = motion.as_mut() {
                    motion.frames.push(frame(&control));
                    // 写了几帧就认几帧，后面多出来的不放。
                    let told = animation.map_or(0, |(frames, _)| frames as usize);
                    if motion.frames.len() >= told.min(MAX_FRAMES) {
                        break;
                    }
                }
            }
            b"IDAT" if !seen_picture => {
                seen_picture = true;
                let Some(motion) = motion.as_mut().filter(|_| animation.is_some()) else {
                    break;
                };
                motion.hidden_still = motion.frames.is_empty();
            }
            b"IEND" => break,
            _ => {}
        }
        skip(reader, rest)?;
    }
    let Some(mut motion) = motion else {
        return Ok(None);
    };
    match animation {
        Some((_, plays)) if !motion.frames.is_empty() => motion.plays = plays,
        _ => motion.frames.extend(still),
    }
    if !motion.animated() {
        motion.hidden_still = false;
    }
    Ok(Some(motion))
}

fn frame(control: &[u8; 26]) -> Frame {
    let pair = |at: usize| u32::from(u16::from_be_bytes([control[at], control[at + 1]]));
    // 时长是个分数，分母写 0 时当 100。
    let (part, whole) = (pair(20), pair(22));
    let whole = if whole == 0 { 100 } else { whole };
    Frame {
        delay_ms: shown_delay(part * 1000 / whole),
        width: number(control, 4),
        height: number(control, 8),
        x: number(control, 12),
        y: number(control, 16),
        dispose: match control[24] {
            1 => Dispose::Clear,
            2 => Dispose::Restore,
            _ => Dispose::Keep,
        },
        over: control[25] == 1,
        data: 0..0,
    }
}

fn number(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}
