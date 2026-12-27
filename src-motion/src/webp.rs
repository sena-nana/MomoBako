//! WebP 的帧表：逐块看，画面数据只记位置。

use std::io::{self, BufRead, Seek, SeekFrom};

use crate::{shown_delay, skip, take, Dispose, Format, Frame, Motion, MAX_FRAMES};

/// 总头：`RIFF`、长度、`WEBP`。
const HEAD: u64 = 12;
/// 一帧的数据前面写着位置、大小、时长和怎么合成的字节数。
const FRAME_HEAD: u64 = 16;

pub(crate) fn read<R: BufRead + Seek>(reader: &mut R) -> io::Result<Option<Motion>> {
    let end = reader.seek(SeekFrom::End(0))?;
    reader.seek(SeekFrom::Start(HEAD))?;
    let mut at = HEAD;
    let mut motion = Motion::new(Format::Webp, 0, 0);
    while let Some(head) = take::<8>(reader)? {
        let length = u64::from(u32::from_le_bytes([head[4], head[5], head[6], head[7]]));
        let start = at + 8;
        // 单数长度的块后面补一个字节。
        let next = start + length + length % 2;
        match &head[..4] {
            b"VP8X" => {
                let Some(info) = take::<10>(reader)? else {
                    break;
                };
                motion.width = three(&info, 4) + 1;
                motion.height = three(&info, 7) + 1;
                // 没有动画标志的是静态图，后面不用看。
                if info[0] & 0x02 == 0 {
                    motion.frames.push(still(&motion));
                    break;
                }
            }
            b"ANIM" => {
                let Some(info) = take::<6>(reader)? else {
                    break;
                };
                let plays = u32::from(u16::from_le_bytes([info[4], info[5]]));
                motion.plays = (plays > 0).then_some(plays);
            }
            b"ANMF" if length >= FRAME_HEAD => {
                let Some(info) = take::<16>(reader)? else {
                    break;
                };
                // 数据没写完的帧解不出来。
                if start + length > end || motion.frames.len() >= MAX_FRAMES {
                    break;
                }
                motion.frames.push(Frame {
                    delay_ms: shown_delay(three(&info, 12)),
                    x: three(&info, 0) * 2,
                    y: three(&info, 3) * 2,
                    width: three(&info, 6) + 1,
                    height: three(&info, 9) + 1,
                    over: info[15] & 0x02 == 0,
                    dispose: if info[15] & 0x01 == 1 {
                        Dispose::Clear
                    } else {
                        Dispose::Keep
                    },
                    data: start + FRAME_HEAD..start + length,
                });
            }
            // 开头就是画面的是最简单的静态图。
            b"VP8 " | b"VP8L" if motion.width == 0 => {
                motion.frames.push(still(&motion));
                break;
            }
            _ => {}
        }
        skip_to(reader, next)?;
        at = next;
    }
    Ok(Some(motion))
}

fn still(motion: &Motion) -> Frame {
    Frame {
        delay_ms: shown_delay(0),
        width: motion.width,
        height: motion.height,
        ..Frame::default()
    }
}

fn skip_to<R: BufRead + Seek>(reader: &mut R, at: u64) -> io::Result<()> {
    let now = reader.stream_position()?;
    skip(reader, at.saturating_sub(now))
}

/// 三个字节的小端数。
fn three(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], 0])
}
