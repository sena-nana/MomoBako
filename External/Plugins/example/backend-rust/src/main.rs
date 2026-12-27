//! 用户能安装的后端插件最小示例：独立进程，逐行读请求、写响应，读写都由 SDK 做。

use momobako_mutsuki_plugin_sdk::{process::run_process, PluginCallEnvelope};

fn main() {
    run_process(handle);
}

/// 按方法名处理一次调用。日志写标准错误，标准输出只给响应用。
fn handle(request: PluginCallEnvelope) -> Result<serde_json::Value, String> {
    match request.method.trim_start_matches("momobako.") {
        "ping" => Ok(serde_json::json!({
            "message": "pong",
            "pluginId": "example.backend-ping"
        })),
        other => Err(format!("unsupported method: {other}")),
    }
}
