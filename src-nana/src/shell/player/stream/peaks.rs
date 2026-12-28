//! 一个音频文件的波形：读一遍，按时间分成固定的几格，每格留最响的那一下。
//!
//! 只留每 100 毫秒的峰值，不留样本，几个小时的文件也只占几百 KB。

use std::sync::atomic::{AtomicBool, Ordering};

use super::decoder::{AudioRead, MediaSource, open_decoder};

/// 先按这么长一段记峰值，读完再并成要的格数。
const SLOT_MS: u64 = 100;
/// 连着这么多次没有样本、又不说到了结尾时放弃，免得坏文件转个不停。
const MAX_IDLE: u32 = 10_000;

/// 读出 `source` 的波形，`buckets` 格，最响的一格是 255。`cancel` 变真时交回空。
///
/// 算法：每读一段样本，按它的起始时间换成 100 毫秒一格的格号，格里留绝对值最大的样本；全读完以后知道了
/// 总格数，再把相邻的格并成 `buckets` 格，按全曲最响的一格放大。
pub(crate) fn read_peaks(
    source: &MediaSource,
    buckets: usize,
    cancel: &AtomicBool,
) -> Result<Option<Vec<u8>>, String> {
    let mut decoder = open_decoder(source)?;
    let format = decoder.info().audio.ok_or("文件里没有音轨")?;
    let channels = usize::from(format.channels);
    let slot_frames = format.us_to_frames(SLOT_MS * 1_000).max(1);
    let mut slots: Vec<u16> = Vec::new();
    let mut idle = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        match decoder.read_audio()? {
            AudioRead::Chunk(chunk) => {
                idle = 0;
                let first = format.us_to_frames(chunk.start_us);
                for (index, frame) in chunk.samples.chunks(channels).enumerate() {
                    let slot = (first + index as u64) / slot_frames;
                    let slot = usize::try_from(slot).map_err(|_| "音频太长，画不出波形")?;
                    if slots.len() <= slot {
                        slots.resize(slot + 1, 0);
                    }
                    let loud = frame.iter().map(|sample| sample.unsigned_abs()).max();
                    slots[slot] = slots[slot].max(loud.unwrap_or(0));
                }
            }
            AudioRead::Nothing => {
                idle += 1;
                if idle > MAX_IDLE {
                    return Err("解码器一直没有给出声音".into());
                }
            }
            AudioRead::End => break,
        }
    }
    if slots.is_empty() {
        return Err("文件里没有声音".into());
    }
    let peaks = merge(&slots, buckets);
    let loudest = f32::from(peaks.iter().copied().max().unwrap_or(0).max(1));
    Ok(Some(
        peaks
            .into_iter()
            .map(|peak| (f32::from(peak) / loudest * 255.0).round() as u8)
            .collect(),
    ))
}

/// 并成 `buckets` 格，每格取最大。原来的格不够时相邻几格取同一个值。
pub(crate) fn merge<T: Copy + Ord>(slots: &[T], buckets: usize) -> Vec<T> {
    (0..buckets)
        .filter_map(|index| {
            let start = index * slots.len() / buckets;
            let end = ((index + 1) * slots.len() / buckets).max(start + 1);
            slots
                .get(start..end.min(slots.len()))?
                .iter()
                .max()
                .copied()
        })
        .collect()
}
