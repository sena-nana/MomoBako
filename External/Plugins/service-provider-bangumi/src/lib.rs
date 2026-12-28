//! Bangumi 番剧候选源：按名字搜，或者按条目编号查一部动画，交回标题、放送日期、总集数和封面地址。
//!
//! 只在用户点了以后查一次，只发名字和季，或者编号。交回的是候选，写不写进素材由用户决定。
//! - `request.rs`：发请求、认状态码；
//! - `search.rs`：按名字搜，挑出是同一季的。

use momobako_mutsuki_plugin_sdk::{export_mutsuki_momobako_plugin, PluginCallEnvelope};
use serde_json::{json, Map, Value};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

mod request;
mod search;
#[cfg(test)]
mod tests;

use request::{Endpoint, Trouble, ANIME};

export_mutsuki_momobako_plugin!(
    "momobako.service.provider.bangumi",
    "0.2.0",
    protocols = [
        "provider.lookupMetadataCandidate",
        "provider.searchCandidates"
    ],
    requires = [],
    permissions = ["network", "useProvider", "writeCandidates"],
    handle_call
);

pub fn handle_call(request: PluginCallEnvelope) -> Result<Value, String> {
    match request.method.as_str() {
        "provider.lookupMetadataCandidate" => lookup(&request.payload, &Endpoint::bangumi()),
        "provider.searchCandidates" => search::search(&request.payload, &Endpoint::bangumi()),
        method => Err(format!("unsupported method: {method}")),
    }
}

/// 查一个条目。`id` 可以是编号，也可以是条目页的地址。
fn lookup(payload: &Value, endpoint: &Endpoint) -> Result<Value, String> {
    let wanted = match payload.get("id") {
        Some(Value::Number(id)) => id.to_string(),
        Some(Value::String(id)) => id.clone(),
        _ => String::new(),
    };
    let id =
        subject_id(&wanted).ok_or_else(|| "Bangumi 编号是一串数字，例如 412207".to_string())?;
    let subject = request::subject(endpoint, id).map_err(Trouble::told)?;
    let subject = read(&subject)?;
    if subject.get("type").and_then(Value::as_u64) != Some(ANIME) {
        return Err(format!("Bangumi 的 {id} 不是动画条目"));
    }
    Ok(json!({
        "provider": "bangumi",
        "id": id,
        "sourceUrl": format!("https://bgm.tv/subject/{id}"),
        "fetchedAt": fetched_at(),
        "candidate": {
            "source": "bangumi",
            "confidence": "external-id",
            "fields": fields(id, &subject),
        }
    }))
}

fn read(body: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(body).map_err(|error| {
        eprintln!("Bangumi answer is not JSON: {error}");
        "Bangumi 的应答读不懂".to_string()
    })
}

fn fetched_at() -> Option<String> {
    OffsetDateTime::now_utc().format(&Rfc3339).ok()
}

/// 从「412207」或「https://bgm.tv/subject/412207」取出编号。
fn subject_id(text: &str) -> Option<&str> {
    let text = text.trim();
    let id = match text.split_once("/subject/") {
        Some((_, rest)) => rest.split(['/', '?', '#']).next()?,
        None => text,
    };
    (!id.is_empty() && id.len() <= 10 && id.bytes().all(|byte| byte.is_ascii_digit())).then_some(id)
}

/// 条目里有内容的字段。中文名没有时标题用原名。
fn fields(id: &str, subject: &Value) -> Map<String, Value> {
    let text = |key: &str| {
        subject
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    let mut fields = Map::from_iter([("bangumiId".to_string(), json!(id))]);
    let mut put = |key: &str, value: Option<Value>| {
        if let Some(value) = value {
            fields.insert(key.into(), value);
        }
    };
    let original = text("name");
    put("title", text("name_cn").or(original).map(Value::from));
    put("originalTitle", original.map(Value::from));
    let date = text("date");
    put("airDate", date.map(Value::from));
    let year = date.and_then(|date| date.get(..4)?.parse::<u32>().ok());
    put("year", year.filter(|year| *year > 0).map(Value::from));
    // `total_episodes` 是收录的章节数，可能把片头片尾和特典也算进去，只在没有正片集数时用。
    let episodes = ["eps", "total_episodes"]
        .into_iter()
        .filter_map(|key| subject.get(key).and_then(Value::as_u64))
        .find(|count| *count > 0);
    put("episodeCount", episodes.map(Value::from));
    let cover = ["large", "common"]
        .into_iter()
        .filter_map(|size| subject.get("images")?.get(size)?.as_str())
        .find(|url| url.starts_with("https://") || url.starts_with("http://"));
    put("cover", cover.map(Value::from));
    fields
}
