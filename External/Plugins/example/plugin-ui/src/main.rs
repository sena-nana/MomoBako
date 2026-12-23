//! 独立进程入口：标准输入每行一个请求，标准输出每行一个响应。日志写标准错误，不能写进标准输出。

mod naming;

use std::io::{self, BufRead, Write};

use serde_json::{json, Value};

fn main() -> io::Result<()> {
    let mut output = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let response = answer(line?.trim_start_matches('\u{feff}'));
        writeln!(output, "{response}")?;
        output.flush()?;
    }
    Ok(())
}

/// 处理一行请求，响应带回请求的编号。
fn answer(line: &str) -> Value {
    let request: Value = match serde_json::from_str(line) {
        Ok(request) => request,
        Err(error) => {
            eprintln!("请求不是合法的 JSON：{error}");
            return json!({ "id": 0, "ok": false, "error": format!("请求读不懂：{error}") });
        }
    };
    let method = request["method"].as_str().unwrap_or_default();
    match naming::handle(
        method,
        &request["payload"],
        &request["runtime"]["pluginConfig"],
    ) {
        Ok(output) => json!({ "id": request["id"], "ok": true, "output": output }),
        Err(error) => {
            eprintln!("{method} 失败：{error}");
            json!({ "id": request["id"], "ok": false, "error": error })
        }
    }
}
