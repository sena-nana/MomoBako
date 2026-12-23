//! MusicBrainz 联网候选源：把标题、艺术家和专辑变成一次录音搜索，交回带匹配度的候选。
//!
//! 一次调用只发一个请求。每秒次数、缓存、重试和存结果都归宿主，这里把服务的答复分成四种：查到、没找到、
//! 连不上、被限流。看不懂的应答当作出错。
//! - `query.rs`：搜索式和转义；
//! - `request.rs`：发请求、限大小、认状态码；
//! - `score.rs`：应答变候选、算匹配度。

use momobako_mutsuki_plugin_sdk::{export_mutsuki_momobako_plugin, PluginCallEnvelope};
use serde::Deserialize;
use serde_json::{json, Value};

mod query;
mod request;
mod score;
#[cfg(test)]
mod tests;

use request::{Endpoint, Fetched};

export_mutsuki_momobako_plugin!(
    "momobako.service.provider.musicbrainz",
    "0.2.0",
    protocols = ["provider.searchCandidates"],
    requires = [],
    permissions = ["network", "useProvider", "writeCandidates"],
    handle_call
);

/// 宿主交来的一首歌：`query` 会发给服务，`match` 只在本机比对。
#[derive(Debug, Default, Deserialize)]
struct Wanted {
    #[serde(default)]
    query: Terms,
    #[serde(default, rename = "match")]
    local: LocalFacts,
}

#[derive(Debug, Default, Deserialize)]
struct Terms {
    #[serde(default)]
    title: String,
    #[serde(default)]
    artist: String,
    #[serde(default)]
    album: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LocalFacts {
    #[serde(default)]
    duration_ms: Option<f64>,
}

pub fn handle_call(request: PluginCallEnvelope) -> Result<Value, String> {
    match request.method.as_str() {
        "provider.searchCandidates" => search(request.payload, &Endpoint::musicbrainz()),
        method => Err(format!("unsupported method: {method}")),
    }
}

/// 查一首歌。没有标题时搜不出有意义的结果，不发请求。
fn search(payload: Value, endpoint: &Endpoint) -> Result<Value, String> {
    let wanted: Wanted =
        serde_json::from_value(payload).map_err(|error| format!("查询参数读不懂：{error}"))?;
    let Some(query) = query::recording_query(&wanted.query) else {
        return Ok(json!({ "status": "notFound" }));
    };
    let body = match request::fetch(endpoint, &query)? {
        Fetched::Body(body) => body,
        Fetched::Unreachable(message) => {
            return Ok(json!({ "status": "networkError", "message": message }))
        }
        Fetched::Throttled(retry_after) => {
            return Ok(json!({ "status": "throttled", "retryAfterSeconds": retry_after }))
        }
    };
    let candidates = score::candidates(&body, &wanted)?;
    if candidates.is_empty() {
        return Ok(json!({ "status": "notFound" }));
    }
    Ok(json!({ "status": "found", "candidates": candidates }))
}
