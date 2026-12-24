//! AVIF 容器里写着的旋转和镜像。
//!
//! `avif-parse` 只交出 AV1 数据，不交这两项；不应用的话，手机照片转成的 AVIF 会横躺。

use image::DynamicImage;

/// 主图要做的一步变换。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Turn {
    /// 逆时针转几个 90 度。
    Rotate(u8),
    /// 上下翻。
    FlipVertical,
    /// 左右翻。
    FlipHorizontal,
}

/// 按容器写的先后顺序，把主图的变换逐个应用上去。
pub(super) fn upright(mut image: DynamicImage, bytes: &[u8]) -> DynamicImage {
    for turn in primary_turns(bytes).unwrap_or_default() {
        image = match turn {
            Turn::Rotate(1) => image.rotate270(),
            Turn::Rotate(2) => image.rotate180(),
            Turn::Rotate(3) => image.rotate90(),
            Turn::Rotate(_) => image,
            Turn::FlipVertical => image.flipv(),
            Turn::FlipHorizontal => image.fliph(),
        };
    }
    image
}

/// 主图的旋转和镜像。
///
/// 路径是 `meta`：`pitm` 写主图是哪一项，`iprp/ipco` 按顺序列出所有属性，`iprp/ipma` 写每一项用了哪几个
/// 属性（从 1 数）。`irot` 是旋转，`imir` 是镜像。结构不完整时交回 `None`。
pub(super) fn primary_turns(bytes: &[u8]) -> Option<Vec<Turn>> {
    // meta 和 pitm、ipma 一样，开头有 4 字节的版本和标志。
    let meta = find(bytes, b"meta")?.get(4..)?;
    let pitm = find(meta, b"pitm")?;
    let primary = match pitm.first()? {
        0 => u32::from(number16(pitm, 4)?),
        _ => number32(pitm, 4)?,
    };
    let iprp = find(meta, b"iprp")?;
    let properties = boxes(find(iprp, b"ipco")?).collect::<Vec<_>>();
    let turns = used_properties(find(iprp, b"ipma")?, primary)?
        .into_iter()
        .filter_map(|index| {
            let (kind, body) = properties.get(index.checked_sub(1)?)?;
            let value = *body.first()?;
            match *kind {
                b"irot" => Some(Turn::Rotate(value & 3)),
                b"imir" if value & 1 == 0 => Some(Turn::FlipVertical),
                b"imir" => Some(Turn::FlipHorizontal),
                _ => None,
            }
        })
        .collect();
    Some(turns)
}

/// `ipma` 里主图用到的属性序号。
fn used_properties(ipma: &[u8], primary: u32) -> Option<Vec<usize>> {
    let (long_id, wide) = (*ipma.first()? > 0, ipma.get(3)? & 1 == 1);
    let count = number32(ipma, 4)?;
    let mut at = 8;
    for _ in 0..count {
        let item = if long_id {
            number32(ipma, at)?
        } else {
            u32::from(number16(ipma, at)?)
        };
        at += if long_id { 4 } else { 2 };
        let uses = usize::from(*ipma.get(at)?);
        at += 1;
        let step = if wide { 2 } else { 1 };
        let list = ipma.get(at..at + uses * step)?;
        at += uses * step;
        if item != primary {
            continue;
        }
        return Some(
            list.chunks_exact(step)
                // 最高位标「必须支持」，其余是序号。
                .map(|entry| match entry {
                    [one] => usize::from(one & 0x7F),
                    [high, low] => usize::from(high & 0x7F) << 8 | usize::from(*low),
                    _ => 0,
                })
                .collect(),
        );
    }
    None
}

/// 一段数据里依次排着的盒子：`(类型, 内容)`。长度不对就停。
fn boxes(mut data: &[u8]) -> impl Iterator<Item = (&[u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let kind = data.get(4..8)?.try_into().ok()?;
        let (head, size) = match number32(data, 0)? as usize {
            0 => (8, data.len()),
            1 => (
                16,
                usize::try_from(u64::from_be_bytes(data.get(8..16)?.try_into().ok()?)).ok()?,
            ),
            size => (8, size),
        };
        let body = data.get(head..size)?;
        data = &data[size..];
        Some((kind, body))
    })
}

fn find<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data)
        .find(|(name, _)| *name == kind)
        .map(|(_, body)| body)
}

fn number16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn number32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}
