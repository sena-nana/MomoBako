//! 按元数据拼文件名，并回答插件界面的取数据和事件。

use serde_json::{Value, json};

/// 处理一次界面调用。`payload` 是宿主给的载荷，`config` 是插件现在的配置。
pub fn handle(method: &str, payload: &Value, config: &Value) -> Result<Value, String> {
    match (method, payload["uiId"].as_str().unwrap_or_default()) {
        ("ui.data", "anime-preview") => Ok(json!({ "data": preview(&payload["asset"], config) })),
        ("ui.data", "settings") => Ok(json!({ "data": { "sample": sample(&payload["state"]) } })),
        ("ui.data", "try") => Ok(json!({ "data": trial(&payload["state"], config) })),
        ("ui.event", ui) => event(ui, payload, config),
        (method, ui) => Err(format!("没有这个界面的处理：{method} {ui}")),
    }
}

/// 预览下面那一条：现在的名字和建议的名字。
fn preview(asset: &Value, config: &Value) -> Value {
    let suggestion = file_name(&asset["fields"], config);
    json!({
        "changed": suggestion.as_deref().is_some_and(|name| asset["name"] != name),
        "suggestion": suggestion,
    })
}

/// 设置草稿写出来的样子。
fn sample(config: &Value) -> Value {
    let fields = json!({ "title": "星海旅人", "episodeNumber": 3, "episodeTitle": "启程" });
    json!(file_name(&fields, config))
}

/// 工具页填的值写出来的样子，和用到了哪几段。
fn trial(state: &Value, config: &Value) -> Value {
    let fields = json!({
        "title": state["title"],
        "episodeNumber": state["episode"],
        "episodeTitle": state["episodeTitle"],
    });
    let rows = [("作品", "title"), ("集数", "episodeNumber"), ("本集标题", "episodeTitle")]
        .into_iter()
        .map(|(label, key)| json!({ "part": label, "value": text(&fields[key]).unwrap_or("没有填".into()) }))
        .collect::<Vec<_>>();
    json!({ "name": file_name(&fields, config), "rows": rows })
}

fn event(ui: &str, payload: &Value, config: &Value) -> Result<Value, String> {
    match (ui, payload["event"]["name"].as_str().unwrap_or_default()) {
        // 只提出改名，由宿主请用户确认以后执行。
        ("anime-preview", "rename") => {
            let asset = &payload["asset"];
            let name = file_name(&asset["fields"], config).ok_or("这一集还没有作品名")?;
            Ok(json!({ "actions": [
                { "kind": "entry.rename", "assetId": asset["id"], "args": { "name": name } }
            ] }))
        }
        ("try", "try") => Ok(json!({ "data": trial(&payload["state"], config) })),
        (ui, name) => Err(format!("没有这个事件的处理：{ui} {name}")),
    }
}

/// 作品、集数和本集标题按配置拼起来，没有作品名时不起名。
fn file_name(fields: &Value, config: &Value) -> Option<String> {
    let digits = config["digits"].as_f64().unwrap_or(2.0).clamp(1.0, 4.0) as usize;
    let separator = config["separator"].as_str().unwrap_or(" - ");
    let mut parts = vec![text(&fields["title"])?];
    if let Some(episode) = text(&fields["episodeNumber"]) {
        parts.push(format!("{episode:0>digits$}"));
    }
    if config["episodeTitle"].as_bool().unwrap_or(true) {
        parts.extend(text(&fields["episodeTitle"]));
    }
    // 文件名里不能有的字符换成空格。
    let name = parts
        .join(separator)
        .replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], " ");
    Some(name.trim().to_string())
}

/// 字段写成文字，空的当没有。
fn text(value: &Value) -> Option<String> {
    let text = match value {
        Value::String(text) => text.trim().to_string(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_config_and_only_propose() {
        let asset = json!({ "id": "a1", "name": "第01话", "fields": {
            "title": "星海旅人", "episodeNumber": 1, "episodeTitle": "启程/一" } });
        let config = json!({ "separator": "_", "digits": 3, "episodeTitle": true });
        let payload =
            json!({ "uiId": "anime-preview", "asset": asset, "event": { "name": "rename" } });
        let shown = handle("ui.data", &payload, &config).expect("数据");
        assert_eq!(shown["data"]["suggestion"], "星海旅人_001_启程 一");
        assert_eq!(shown["data"]["changed"], true);
        let response = handle("ui.event", &payload, &config).expect("事件");
        assert_eq!(
            response["actions"][0]["args"]["name"],
            "星海旅人_001_启程 一"
        );
        assert!(handle("ui.event", &json!({ "uiId": "anime-preview" }), &config).is_err());
    }
}
