//! 线协议一次能收发多少。上游编码失败时会交一个空帧，宿主只看得到「帧被截断」，所以交出去以前先在这里编一遍，
//! 编不了就换成写明原因的错误。

use mutsuki_runtime_contracts::{CompletionBatch, EntryCompletion, RunnerStatus, RuntimeError};
use mutsuki_runtime_wire::{
    encode_binary_response, Opcode, WireCodecError, DEFAULT_WIRE_LIMITS,
    MAX_MSGPACK_CONTAINER_ITEMS, MAX_MSGPACK_NESTING_DEPTH,
};
use serde::Serialize;

use crate::PLUGIN_CALL_FAILED;

/// 编码后有多少字节；装不进一次收发的交回原因。
pub(crate) fn size<T: Serialize>(value: &T) -> Result<usize, String> {
    encode_binary_response(1, Opcode::RunnerRunBatch, Ok(value), DEFAULT_WIRE_LIMITS)
        .map(|frame| frame.len())
        .map_err(|error| reason(&error))
}

/// 列表里的一项放进答复以后占多少字节。答复本身还要套几层，算层数时一起算上。
pub(crate) fn item_size<T: Serialize>(item: &T) -> Result<usize, String> {
    size(&((((((((item,),),),),),),),))
}

fn reason(error: &WireCodecError) -> String {
    let text = error.to_string();
    match error {
        WireCodecError::PayloadOversized { actual, limit }
        | WireCodecError::FrameOversized { actual, limit } => {
            format!("有 {actual} 字节，一次最多交 {limit} 字节")
        }
        _ if text.contains("item limit") => {
            format!("里有一个列表或表超过 {MAX_MSGPACK_CONTAINER_ITEMS} 项")
        }
        _ if text.contains("depth") => format!("套得超过 {MAX_MSGPACK_NESTING_DEPTH} 层"),
        _ => format!("编码不了：{text}"),
    }
}

/// 交不出去的结果换成错误，`method` 按位置给出方法名。日志装得下就照样带着。
pub(crate) fn refuse_oversized(
    mut completion: CompletionBatch,
    plugin_id: &str,
    method: impl Fn(usize) -> String,
) -> CompletionBatch {
    let Err(whole) = size(&completion) else {
        return completion;
    };
    for (index, entry) in completion.results.iter_mut().enumerate() {
        if let Err(reason) = item_size(entry) {
            refuse(entry, plugin_id, &method(index), &reason);
        }
    }
    // 每条都装得下，合起来装不下。
    if size(&completion).is_err() {
        for (index, entry) in completion.results.iter_mut().enumerate() {
            entry.result = None;
            refuse(entry, plugin_id, &method(index), &whole);
        }
    }
    completion
}

fn refuse(entry: &mut EntryCompletion, plugin_id: &str, method: &str, reason: &str) {
    let message = format!("{method} 的答复{reason}，没有交出去");
    eprintln!("[{plugin_id}] {message}");
    entry.error = Some(RuntimeError::new(PLUGIN_CALL_FAILED, plugin_id, message));
    if let Some(result) = &mut entry.result {
        result.output = None;
        result.status = RunnerStatus::Failed;
    }
    if item_size(entry).is_err() {
        entry.result = None;
    }
}
