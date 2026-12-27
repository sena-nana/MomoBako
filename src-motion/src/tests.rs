//! 三种格式的帧表，文件都在这里拼出来。

use std::io::Cursor;

use super::*;

fn read_bytes(bytes: &[u8]) -> Option<Motion> {
    read(&mut Cursor::new(bytes)).expect("读得动")
}

fn delays(motion: &Motion) -> Vec<u32> {
    motion.frames.iter().map(|frame| frame.delay_ms).collect()
}

/// 6×4 的 GIF，每帧是（时长百分秒，收场方式）。
fn gif(plays: Option<u16>, frames: &[(u16, u8)]) -> Vec<u8> {
    let mut bytes = b"GIF89a\x06\0\x04\0\x80\0\0".to_vec();
    bytes.extend([0; 6]);
    if let Some(plays) = plays {
        bytes.extend(b"\x21\xFF\x0BNETSCAPE2.0\x03\x01");
        bytes.extend(plays.to_le_bytes());
        bytes.push(0);
    }
    for (delay, dispose) in frames {
        bytes.extend([0x21, 0xF9, 4, dispose << 2]);
        bytes.extend(delay.to_le_bytes());
        bytes.extend([0, 0]);
        bytes.extend([0x2C, 1, 0, 2, 0, 3, 0, 2, 0, 0, 2, 2, 0x44, 0x51, 0]);
    }
    bytes.push(0x3B);
    bytes
}

fn chunk(bytes: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    bytes.extend((data.len() as u32).to_be_bytes());
    bytes.extend(kind);
    bytes.extend(data);
    bytes.extend([0; 4]);
}

fn png_head() -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(
        &mut bytes,
        b"IHDR",
        &[0, 0, 0, 6, 0, 0, 0, 4, 8, 6, 0, 0, 0],
    );
    bytes
}

fn frame_control(delay: (u16, u16), dispose: u8, blend: u8) -> Vec<u8> {
    let mut data = Vec::new();
    for value in [0_u32, 3, 2, 1, 2] {
        data.extend(value.to_be_bytes());
    }
    data.extend(delay.0.to_be_bytes());
    data.extend(delay.1.to_be_bytes());
    data.extend([dispose, blend]);
    data
}

fn riff(chunks: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut bytes = b"RIFF\0\0\0\0WEBP".to_vec();
    for (kind, data) in chunks {
        bytes.extend(*kind);
        bytes.extend((data.len() as u32).to_le_bytes());
        bytes.extend(data);
        bytes.resize(bytes.len() + data.len() % 2, 0);
    }
    bytes
}

#[test]
fn a_gif_tells_its_frames_and_loops() {
    let motion = read_bytes(&gif(Some(0), &[(8, 1), (0, 2), (1, 3), (2, 4)])).unwrap();
    assert_eq!((motion.width, motion.height), (6, 4));
    // 0 和 10 毫秒按 100 毫秒放。
    assert_eq!(delays(&motion), [80, 100, 100, 20]);
    assert_eq!(motion.duration_ms(), 300);
    assert_eq!(motion.plays, None);
    let disposes = motion.frames.iter().map(|frame| frame.dispose);
    assert_eq!(
        disposes.collect::<Vec<_>>(),
        [
            Dispose::Keep,
            Dispose::Clear,
            Dispose::Restore,
            Dispose::Restore
        ]
    );
    let first = &motion.frames[0];
    assert_eq!((first.x, first.y, first.width, first.height), (1, 2, 3, 2));

    // 没写循环的放一遍，写了再放两遍的一共三遍。
    let twice = [(8, 0), (8, 0)];
    assert_eq!(read_bytes(&gif(None, &twice)).unwrap().plays, Some(1));
    assert_eq!(read_bytes(&gif(Some(2), &twice)).unwrap().plays, Some(3));
    assert!(!read_bytes(&gif(None, &[(8, 0)])).unwrap().animated());
}

#[test]
fn a_cut_gif_keeps_the_frames_before_the_cut() {
    let bytes = gif(Some(0), &[(8, 0), (8, 0), (8, 0)]);
    // 第三帧的位置还没写完。
    let motion = read_bytes(&bytes[..bytes.len() - 10]).unwrap();
    assert_eq!(motion.frames.len(), 2);
    assert_eq!(read_bytes(&bytes[..9]), None);
    assert_eq!(read_bytes(b"not a picture at all"), None);
}

#[test]
fn a_png_moves_only_with_animation_control() {
    let mut still = png_head();
    chunk(&mut still, b"IDAT", &[1, 2, 3]);
    chunk(&mut still, b"IEND", &[]);
    let motion = read_bytes(&still).unwrap();
    assert_eq!((motion.frames.len(), motion.hidden_still), (1, false));

    let moving = |first_is_a_frame: bool| {
        let mut bytes = png_head();
        chunk(&mut bytes, b"acTL", &[0, 0, 0, 2, 0, 0, 0, 5]);
        if first_is_a_frame {
            chunk(&mut bytes, b"fcTL", &frame_control((1, 25), 2, 1));
        }
        chunk(&mut bytes, b"IDAT", &[1, 2, 3]);
        for _ in 0..3 {
            chunk(&mut bytes, b"fcTL", &frame_control((50, 0), 1, 0));
            chunk(&mut bytes, b"fdAT", &[0, 0, 0, 1, 9]);
        }
        chunk(&mut bytes, b"IEND", &[]);
        read_bytes(&bytes).unwrap()
    };
    let motion = moving(true);
    // 声明了两帧，多出来的不放；分母是 0 的当 100。
    assert_eq!(delays(&motion), [40, 500]);
    assert_eq!(motion.plays, Some(5));
    assert!(motion.frames[0].over && !motion.frames[1].over);
    assert_eq!(motion.frames[0].dispose, Dispose::Restore);
    assert!(!motion.hidden_still);
    assert!(moving(false).hidden_still);
}

#[test]
fn a_webp_tells_where_each_frame_is() {
    let extended = |flags: u8| vec![flags, 0, 0, 0, 5, 0, 0, 3, 0, 0];
    let frame = |delay: u8, flags: u8| {
        let mut data = vec![1, 0, 0, 1, 0, 0, 2, 0, 0, 1, 0, 0, delay, 0, 0, flags];
        data.extend(b"VP8L\x01\0\0\0\x2F\0");
        data
    };
    let bytes = riff(&[
        (b"VP8X", extended(0x12)),
        (b"ANIM", vec![0, 0, 0, 0, 0, 0]),
        (b"ANMF", frame(120, 0)),
        (b"ANMF", frame(0, 3)),
    ]);
    let motion = read_bytes(&bytes).unwrap();
    assert_eq!((motion.width, motion.height), (6, 4));
    assert_eq!(delays(&motion), [120, 100]);
    assert_eq!(motion.plays, None);
    let [first, second] = &motion.frames[..] else {
        panic!("两帧")
    };
    assert_eq!((first.x, first.y, first.width, first.height), (2, 2, 3, 2));
    assert!(first.over && !second.over);
    assert_eq!(second.dispose, Dispose::Clear);
    let data = first.data.start as usize..first.data.end as usize;
    assert!(bytes[data].starts_with(b"VP8L"));

    // 最后一帧没写完就不算；没有动画标志的只有一帧。
    let cut = read_bytes(&bytes[..bytes.len() - 4]).unwrap();
    assert_eq!(cut.frames.len(), 1);
    let still = riff(&[(b"VP8X", extended(0x10)), (b"VP8L", vec![0x2F])]);
    assert!(!read_bytes(&still).unwrap().animated());
    let plain = riff(&[(b"VP8 ", vec![1, 2])]);
    assert_eq!(read_bytes(&plain).unwrap().frames.len(), 1);
}
