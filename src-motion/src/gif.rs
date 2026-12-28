//! GIF 的帧表：逐块走到文件末尾，画面数据只跳过。

use std::io::{self, BufRead, Seek};

use crate::{shown_delay, skip, take, Dispose, Format, Frame, Motion, MAX_FRAMES};

/// 画面前面那一块写的：怎么收场、停多久。
#[derive(Default)]
struct Control {
    dispose: Dispose,
    delay_ms: u32,
}

pub(crate) fn read<R: BufRead + Seek>(reader: &mut R) -> io::Result<Option<Motion>> {
    let Some(head) = take::<13>(reader)? else {
        return Ok(None);
    };
    let pair = |at: usize| u32::from(u16::from_le_bytes([head[at], head[at + 1]]));
    let mut motion = Motion::new(Format::Gif, pair(6), pair(8));
    skip(reader, palette_bytes(head[10]))?;
    let mut control = Control::default();
    while motion.frames.len() < MAX_FRAMES {
        let Some([kind]) = take::<1>(reader)? else {
            break;
        };
        match kind {
            0x21 => {
                if !extension(reader, &mut control, &mut motion.plays)? {
                    break;
                }
            }
            0x2C => {
                let Some(place) = take::<9>(reader)? else {
                    break;
                };
                skip(reader, palette_bytes(place[8]))?;
                // 画面数据至少要有开头，没有就是在这里断的。
                if take::<1>(reader)?.is_none() || !blocks(reader, |_| {})?.read_any {
                    break;
                }
                let pair = |at: usize| u32::from(u16::from_le_bytes([place[at], place[at + 1]]));
                let control = std::mem::take(&mut control);
                motion.frames.push(Frame {
                    delay_ms: shown_delay(control.delay_ms),
                    x: pair(0),
                    y: pair(2),
                    width: pair(4),
                    height: pair(6),
                    over: true,
                    dispose: control.dispose,
                    data: 0..0,
                });
            }
            // 0x3B 是结尾；别的是写坏了，后面的认不准。
            _ => break,
        }
    }
    // 画布没写大小时跟第一帧。
    if motion.width == 0 || motion.height == 0 {
        if let Some(first) = motion.frames.first() {
            (motion.width, motion.height) = (first.x + first.width, first.y + first.height);
        }
    }
    Ok(Some(motion))
}

/// 色表占多少字节：标志位里写着有没有、多大。
fn palette_bytes(flags: u8) -> u64 {
    if flags & 0x80 == 0 {
        0
    } else {
        3 << ((flags & 7) + 1)
    }
}

/// 一个扩展块。文件到头时交回 `false`。
fn extension<R: BufRead + Seek>(
    reader: &mut R,
    control: &mut Control,
    plays: &mut Option<u32>,
) -> io::Result<bool> {
    let Some([label]) = take::<1>(reader)? else {
        return Ok(false);
    };
    let mut index = 0;
    let mut looping = false;
    let end = blocks(reader, |block| {
        match (label, index) {
            (0xF9, 0) if block.len() >= 4 => {
                *control = Control {
                    dispose: match block[0] >> 2 & 7 {
                        2 => Dispose::Clear,
                        // 4 是早年写错的 3，浏览器也这么认。
                        3 | 4 => Dispose::Restore,
                        _ => Dispose::Keep,
                    },
                    delay_ms: u32::from(u16::from_le_bytes([block[1], block[2]])) * 10,
                };
            }
            (0xFF, 0) => looping = matches!(block, b"NETSCAPE2.0" | b"ANIMEXTS1.0"),
            // 写的是放完一遍以后再放几遍，0 是一直放。
            (0xFF, 1) if looping && block.len() >= 3 && block[0] == 1 => {
                let again = u32::from(u16::from_le_bytes([block[1], block[2]]));
                *plays = (again > 0).then_some(again + 1);
            }
            _ => {}
        }
        index += 1;
    })?;
    Ok(end.finished)
}

struct Blocks {
    read_any: bool,
    /// 走到了结束的空块；没有就是文件在中间断了。
    finished: bool,
}

/// 走完一串小块，每块交给 `visit`。
fn blocks<R: BufRead>(reader: &mut R, mut visit: impl FnMut(&[u8])) -> io::Result<Blocks> {
    let mut buffer = [0; 255];
    let mut read_any = false;
    loop {
        let Some([length]) = take::<1>(reader)? else {
            return Ok(Blocks {
                read_any,
                finished: false,
            });
        };
        if length == 0 {
            return Ok(Blocks {
                read_any,
                finished: true,
            });
        }
        let block = &mut buffer[..usize::from(length)];
        if !crate::whole(reader.read_exact(block))? {
            return Ok(Blocks {
                read_any,
                finished: false,
            });
        }
        read_any = true;
        visit(block);
    }
}
