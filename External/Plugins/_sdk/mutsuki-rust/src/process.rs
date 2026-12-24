//! 独立进程插件的入口：从标准输入逐行读 JSON 请求，向标准输出逐行写响应。

use std::io::{self, BufRead, Write};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{PluginCallEnvelope, PluginHandler, PluginRuntimeContext};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProcessRequest {
    id: u64,
    method: String,
    payload: Value,
    runtime: PluginRuntimeContext,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProcessResponse {
    id: u64,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    output: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl ProcessResponse {
    fn new(id: u64, result: Result<Value, String>) -> Self {
        let ok = result.is_ok();
        let (output, error) = match result {
            Ok(output) => (Some(output), None),
            Err(error) => (None, Some(error)),
        };
        Self {
            id,
            ok,
            output,
            error,
        }
    }
}

/// 一直处理请求，直到标准输入关闭或响应写不出去。
pub fn run_process(handler: PluginHandler) {
    let mut stdout = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let response = match line {
            Ok(line) => process_line(handler, &line),
            Err(error) => ProcessResponse::new(0, Err(format!("process input error: {error}"))),
        };
        match serde_json::to_writer(&mut stdout, &response) {
            Ok(()) => {
                let _ = stdout.write_all(b"\n");
                let _ = stdout.flush();
            }
            Err(error) => {
                eprintln!("failed to encode process response: {error}");
                break;
            }
        }
    }
}

fn process_line(handler: PluginHandler, line: &str) -> ProcessResponse {
    let request = match serde_json::from_str::<ProcessRequest>(line.trim_start_matches('\u{feff}'))
    {
        Ok(request) => request,
        Err(error) => {
            return ProcessResponse::new(0, Err(format!("invalid process request: {error}")));
        }
    };
    let result = handler(PluginCallEnvelope {
        method: request.method,
        payload: request.payload,
        runtime: request.runtime,
    });
    ProcessResponse::new(request.id, result)
}
