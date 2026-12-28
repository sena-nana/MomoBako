//! Opus 交给 `symphonia-opus`（纯 Rust），这里只管把多声道排对。
//!
//! 缓冲按扬声器位置从低位到高位排（左、右、中、低音、后、侧），下混时按这个顺序认声道。Opus 文件里用的是 Vorbis
//! 的顺序：中置在左右之间，低音在最后。`symphonia-opus` 0.1.3 照文件的顺序交出来，中置会被当成右声道。
//! 文件头里有一张表，说第几个声道取哪一路声音；打开以前按缓冲的顺序重排这张表，解出来就是对的。

use symphonia::core::codecs::audio::AudioCodecParameters;
use symphonia::core::codecs::audio::well_known::CODEC_ID_OPUS;

/// `OpusHead` 里声道数、映射方式和映射表的位置。
const COUNT_AT: usize = 9;
const FAMILY_AT: usize = 18;
const TABLE_AT: usize = 21;

/// 把文件头的声道映射表排成缓冲的顺序。不是 Opus、单双声道、或者文件头不完整的原样交回，由解码器去报错。
pub(super) fn in_buffer_order(mut params: AudioCodecParameters) -> AudioCodecParameters {
    if params.codec != CODEC_ID_OPUS {
        return params;
    }
    let Some(head) = params.extra_data.as_deref_mut() else {
        return params;
    };
    if head.get(FAMILY_AT) != Some(&1) {
        return params;
    }
    let order = buffer_order(head[COUNT_AT]);
    if let Some(table) = head.get_mut(TABLE_AT..TABLE_AT + order.len()) {
        let from = table.to_vec();
        for (slot, index) in table.iter_mut().zip(order) {
            *slot = from[*index];
        }
    }
    params
}

/// 缓冲里每个声道在 Vorbis 顺序里排第几。两种顺序一样的为空。
fn buffer_order(channels: u8) -> &'static [usize] {
    match channels {
        3 => &[0, 2, 1],
        5 => &[0, 2, 1, 3, 4],
        6 => &[0, 2, 1, 5, 3, 4],
        // 左、中、右、左侧、右侧、后中、低音 → 左、右、中、低音、后中、左侧、右侧。
        7 => &[0, 2, 1, 6, 5, 3, 4],
        // 左、中、右、左侧、右侧、左后、右后、低音 → 左、右、中、低音、左后、右后、左侧、右侧。
        8 => &[0, 2, 1, 7, 5, 6, 3, 4],
        _ => &[],
    }
}
