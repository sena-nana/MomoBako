//! 图片解码插件：把宿主自己解不开的 HEIC、AVIF 和相机 RAW 解成 PNG，写进宿主给的临时文件；导出时把宿主备好的
//! PNG 写成 TIFF。
//!
//! 每张图都在一次性的工作进程里解（`worker.rs`）：解码库遇到写坏的文件可能崩溃、卡死或吃光内存，结束的只是那个
//! 工作进程，插件照常答下一张。格式按内容认，不看扩展名（`formats.rs`）。

mod avif;
mod avif_layout;
mod formats;
mod heic;
mod limits;
mod raw;
pub mod worker;

#[cfg(test)]
mod tests;

use momobako_mutsuki_plugin_sdk::PluginCallEnvelope;
use serde_json::Value;

use worker::{DecodeRequest, EncodeRequest};

/// 处理宿主的一次调用。
pub fn handle_call(input: PluginCallEnvelope) -> Result<Value, String> {
    match input.method.as_str() {
        "image.decode" => decode(input),
        "image.encode" => encode(input),
        method => Err(format!("图片解码插件没有这个方法：{method}")),
    }
}

/// 解一张图：起工作进程、等它写好文件，交回原图尺寸。
fn decode(input: PluginCallEnvelope) -> Result<Value, String> {
    let request = serde_json::from_value::<DecodeRequest>(input.payload)
        .map_err(|error| format!("解码请求看不懂：{error}"))?;
    let executable =
        std::env::current_exe().map_err(|error| format!("找不到解码程序自己：{error}"))?;
    // 失败的原因交回宿主，由宿主连同文件路径一起记日志。
    let decoded = worker::decode_in_worker(&executable, &request, worker::TIME_LIMIT)?;
    serde_json::to_value(decoded).map_err(|error| format!("解码结果写不出来：{error}"))
}

/// 写一种导出格式，同样在工作进程里做：大图的内存用完就还。
fn encode(input: PluginCallEnvelope) -> Result<Value, String> {
    let request = serde_json::from_value::<EncodeRequest>(input.payload)
        .map_err(|error| format!("导出请求看不懂：{error}"))?;
    let executable =
        std::env::current_exe().map_err(|error| format!("找不到解码程序自己：{error}"))?;
    worker::encode_in_worker(&executable, &request, worker::TIME_LIMIT)?;
    Ok(serde_json::json!({}))
}
