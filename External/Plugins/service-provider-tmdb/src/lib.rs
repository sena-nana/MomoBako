//! TMDB 联网候选源：按标题、年份和季查一部电影或一集剧，交回带匹配度的候选。
//!
//! 只在用户点了以后才查，密钥由用户自己申请、填在插件设置里。有季数或集数的当剧集，别的当电影。
//! 每秒次数、长期缓存、重试和存结果都归宿主。
//! - `request.rs`：发请求、认状态码、短时间内不重复要同一份；
//! - `find.rs`：先搜哪个名字、再要哪几季；
//! - `score.rs`：结果有多像要找的；
//! - `answer.rs`：应答的样子和变成候选字段。

use momobako_mutsuki_plugin_sdk::{export_mutsuki_momobako_plugin, PluginCallEnvelope};
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};

mod answer;
mod find;
mod request;
mod score;
#[cfg(test)]
mod tests;

use request::{Endpoint, Key, Service, Trouble};

export_mutsuki_momobako_plugin!(
    "momobako.service.provider.tmdb",
    "0.2.0",
    protocols = ["provider.searchCandidates"],
    requires = [],
    permissions = ["network", "useProvider", "writeCandidates"],
    handle_call
);

/// 设置里密钥的键，和清单 `contributes.settings` 一致。
const API_KEY: &str = "apiKey";

/// 宿主交来的一个文件：`query` 会发给服务，`match` 只在本机比对。
#[derive(Debug, Default, Deserialize)]
struct Wanted {
    #[serde(default)]
    query: Terms,
    #[serde(default, rename = "match")]
    local: LocalFacts,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Terms {
    #[serde(default)]
    title: String,
    #[serde(default)]
    original_title: String,
    #[serde(default, deserialize_with = "number")]
    year: Option<f64>,
    #[serde(default, deserialize_with = "number")]
    season_number: Option<f64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LocalFacts {
    #[serde(default, deserialize_with = "number")]
    episode_number: Option<f64>,
}

impl Wanted {
    fn year(&self) -> Option<i64> {
        whole(self.query.year).filter(|year| *year > 0)
    }

    /// 要找的是第几季；只写了集数的当第一季。不是剧集时是空的。
    fn season(&self) -> Option<i64> {
        whole(self.query.season_number).or(self.local.episode_number.map(|_| 1))
    }

    /// 第几集。12.5 这样的不是正式的一集，查不到。
    fn episode(&self) -> Option<i64> {
        whole(self.local.episode_number)
    }
}

fn whole(value: Option<f64>) -> Option<i64> {
    value
        .filter(|value| value.fract() == 0.0 && (0.0..100_000.0).contains(value))
        .map(|value| value as i64)
}

/// 手填的数字存成了文字也认。
fn number<'de, D: Deserializer<'de>>(from: D) -> Result<Option<f64>, D::Error> {
    Ok(match Value::deserialize(from)? {
        Value::Number(value) => value.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    })
}

pub fn handle_call(request: PluginCallEnvelope) -> Result<Value, String> {
    match request.method.as_str() {
        "provider.searchCandidates" => {
            let key = request.runtime.plugin_config.get(API_KEY);
            let key = Key::read(key.and_then(Value::as_str).unwrap_or_default())?;
            search(request.payload, &Service::new(Endpoint::tmdb(), key)?)
        }
        method => Err(format!("unsupported method: {method}")),
    }
}

/// 查一个文件，把结局写成宿主认的四种状态。密钥不对、应答看不懂是出错。
fn search(payload: Value, service: &Service) -> Result<Value, String> {
    let wanted: Wanted =
        serde_json::from_value(payload).map_err(|error| format!("查询参数读不懂：{error}"))?;
    match find::candidates(&wanted, service) {
        Ok(candidates) if candidates.is_empty() => Ok(json!({ "status": "notFound" })),
        Ok(candidates) => Ok(json!({ "status": "found", "candidates": candidates })),
        Err(Trouble::Unreachable(message)) => {
            Ok(json!({ "status": "networkError", "message": message }))
        }
        Err(Trouble::Throttled(retry_after)) => {
            Ok(json!({ "status": "throttled", "retryAfterSeconds": retry_after }))
        }
        Err(Trouble::Failed(message)) => Err(message),
    }
}
