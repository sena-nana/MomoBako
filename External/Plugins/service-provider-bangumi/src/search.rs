//! 按名字搜番剧。Bangumi 上每一季是单独的条目，季写在名字里，所以名字和季分开比。

use momobako_mutsuki_plugin_sdk::{
    season::{season_title, split_season},
    similarity::similarity,
};
use serde_json::{json, Map, Value};

use crate::{
    fields, read,
    request::{self, Endpoint, Trouble, ANIME},
};

/// 最多给用户几个结果。
const MAX_RESULTS: usize = 5;
/// 低于这个匹配度的不给用户看。
const MIN_CONFIDENCE: f64 = 0.5;
/// 不是同一季的，匹配度打几折。
const OTHER_SEASON: f64 = 0.7;
/// 名字最多用这么多个字。
const MAX_CHARS: usize = 200;

/// 查一部番剧的一季。没有名字时不发请求。
pub(crate) fn search(payload: &Value, endpoint: &Endpoint) -> Result<Value, String> {
    let text = |key: &str| {
        let value = payload.pointer(&format!("/query/{key}"));
        let value = value.and_then(Value::as_str).unwrap_or_default().trim();
        value.chars().take(MAX_CHARS).collect::<String>()
    };
    let (title, season_text) = (text("title"), text("seasonTitle"));
    // 标题里自己写着季的也认，单独填的季优先。
    let (name, in_title) = split_season(&title);
    let season = split_season(&season_text).1.or(in_title).unwrap_or(1);
    if !name.chars().any(char::is_alphanumeric) {
        return Ok(json!({ "status": "notFound" }));
    }
    let keyword = if season > 1 {
        format!("{name} {}", season_title(season))
    } else {
        name.to_string()
    };
    let body = match request::search(endpoint, &keyword) {
        Ok(body) => body,
        Err(Trouble::Unreachable(message)) => {
            return Ok(json!({ "status": "networkError", "message": message }))
        }
        Err(Trouble::Throttled(wait)) => {
            return Ok(json!({ "status": "throttled", "retryAfterSeconds": wait }))
        }
        Err(Trouble::Failed(message)) => return Err(message),
    };
    let answer = read(&body)?;
    let subjects = answer.get("data").and_then(Value::as_array);
    let subjects = subjects.ok_or("Bangumi 的应答读不懂")?;
    let mut found = subjects
        .iter()
        .enumerate()
        .filter_map(|(at, subject)| candidate(subject, at == 0, name, season))
        .collect::<Vec<_>>();
    // 一样像的照服务给的先后。
    found.sort_by(|left, right| right.0.total_cmp(&left.0));
    found.truncate(MAX_RESULTS);
    if found.is_empty() {
        return Ok(json!({ "status": "notFound" }));
    }
    let candidates = found.into_iter().map(|(confidence, fields)| {
        let confidence = (confidence * 100.0).round() / 100.0;
        json!({ "confidence": confidence, "fields": fields })
    });
    Ok(json!({ "status": "found", "candidates": candidates.collect::<Vec<_>>() }))
}

/// 一个条目变成候选。不是动画、没有编号、不够像的是空的。
fn candidate(
    subject: &Value,
    first: bool,
    name: &str,
    season: u32,
) -> Option<(f64, Map<String, Value>)> {
    if subject.get("type").and_then(Value::as_u64) != Some(ANIME) {
        return None;
    }
    let id = subject.get("id").and_then(Value::as_u64)?.to_string();
    let mut fields = fields(&id, subject);
    let theirs = ["title", "originalTitle"].map(|key| {
        let text = fields.get(key).and_then(Value::as_str);
        text.map(split_season).unwrap_or_default()
    });
    let mut like = theirs
        .iter()
        .map(|(theirs, _)| similarity(name, theirs))
        .fold(0.0, f64::max);
    // 罗马字和英文名要靠 Bangumi 的别名搜，别名不在应答里：没有汉字和假名的名字信它排在最前的一条。
    if first && name.is_ascii() {
        like = like.max(MIN_CONFIDENCE);
    }
    let numbered = theirs.iter().find_map(|(_, season)| *season).unwrap_or(1);
    let confidence = if numbered == season {
        like
    } else {
        like * OTHER_SEASON
    };
    if confidence < MIN_CONFIDENCE {
        return None;
    }
    // 季有自己的字段，标题里不重复写，免得和同一部的别的季分开。
    if let (base, Some(number)) = theirs[0] {
        let (base, season) = (base.to_string(), season_title(number));
        if !base.is_empty() {
            fields.insert("title".into(), base.into());
            fields.insert("seasonTitle".into(), season.into());
        }
    }
    Some((confidence, fields))
}
