//! 清单 `contributes.provider`：哪些插件是能用的联网候选源。
//!
//! 旧清单里的 `contributes.provider`（`domain`、`fields`、`manualTrigger`、`candidateOnly`，或者只有
//! `lookup`）没有 `action`，读到时不报错，也不算联网源。

use super::super::*;

/// 联网要声明的权限。
const NETWORK_PERMISSION: &str = "network";
/// 只在本机用来打分、不会发出去的字段。限死在这里，插件不能借它多要资料。
const MATCH_FIELDS: &[&str] = &["durationMs"];
/// 每秒最多能声明几次。
const MAX_REQUESTS_PER_SECOND: f64 = 10.0;
/// 再慢就等于不能用，也免得换算成间隔时溢出。
const MIN_REQUESTS_PER_SECOND: f64 = 0.01;

/// 一个注册成功的联网候选源。桌面端的按钮、说明文字和后端的查询都从这里取。
#[derive(Debug, Clone, PartialEq)]
pub struct LookupProvider {
    pub plugin_id: String,
    /// 给用户看的服务名，也是它的候选的 `source`。
    pub label: String,
    pub action: String,
    /// 查的是什么，写进「没有找到匹配的……」：`录音`。
    pub result_name: Option<String>,
    pub library_kinds: Vec<String>,
    /// 会发给服务的字段。
    pub query_fields: Vec<String>,
    /// 没有就不去问的字段，是 `query_fields` 的一部分。
    pub required_fields: Vec<String>,
    /// 只在本机比对的字段。
    pub match_fields: Vec<String>,
    pub requests_per_second: f64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProviderContribution {
    action: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    result_name: Option<String>,
    library_kinds: Vec<String>,
    query_fields: Vec<String>,
    #[serde(default)]
    required_fields: Vec<String>,
    #[serde(default)]
    match_fields: Vec<String>,
    requests_per_second: f64,
}

/// 读一份清单。`Ok(None)` 是没有声明或者旧形状，`Err` 是声明了但不能注册的原因。
fn read_provider(manifest: &PluginManifest) -> Result<Option<LookupProvider>, String> {
    let Some(raw) = manifest.contributes.get("provider") else {
        return Ok(None);
    };
    if raw.get("action").is_none() {
        return Ok(None);
    }
    let provider = serde_json::from_value::<ProviderContribution>(raw.clone())
        .map_err(|error| format!("contributes.provider 读不懂：{error}"))?;
    if !manifest
        .permissions
        .iter()
        .any(|permission| permission == NETWORK_PERMISSION)
    {
        return Err("没有声明 network 权限".to_string());
    }
    if manifest.runtime == "manifest-only" {
        return Err("manifest-only 插件不能执行 action".to_string());
    }
    if provider.action.trim().is_empty() {
        return Err("action 是空的".to_string());
    }
    if provider.library_kinds.is_empty() || provider.query_fields.is_empty() {
        return Err("libraryKinds 和 queryFields 都不能空".to_string());
    }
    if let Some(key) = provider
        .query_fields
        .iter()
        .find(|key| !candidate_field_allowed(key))
    {
        return Err(format!("queryFields 里的 {key} 不是能查的字段"));
    }
    if let Some(key) = provider
        .required_fields
        .iter()
        .find(|key| !provider.query_fields.contains(key))
    {
        return Err(format!("requiredFields 里的 {key} 不在 queryFields 里"));
    }
    if let Some(key) = provider
        .match_fields
        .iter()
        .find(|key| !MATCH_FIELDS.contains(&key.as_str()))
    {
        return Err(format!("matchFields 不接受 {key}"));
    }
    let rate = provider.requests_per_second;
    if !(MIN_REQUESTS_PER_SECOND..=MAX_REQUESTS_PER_SECOND).contains(&rate) {
        return Err(format!(
            "requestsPerSecond 要在 {MIN_REQUESTS_PER_SECOND} 到 {MAX_REQUESTS_PER_SECOND} 之间，现在是 {rate}"
        ));
    }
    let label = provider
        .label
        .map(|label| label.trim().to_string())
        .filter(|label| !label.is_empty())
        .unwrap_or_else(|| manifest.name.clone());
    Ok(Some(LookupProvider {
        plugin_id: manifest.plugin_id.clone(),
        label,
        action: provider.action,
        result_name: provider
            .result_name
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty()),
        library_kinds: provider.library_kinds,
        query_fields: provider.query_fields,
        required_fields: provider.required_fields,
        match_fields: provider.match_fields,
        requests_per_second: rate,
    }))
}

/// 启用、能调用、声明合格的联网候选源。不合格的不注册，每个插件的每种原因只记一次日志。
pub fn lookup_providers(manifests: &[PluginManifest]) -> Vec<LookupProvider> {
    manifests
        .iter()
        .filter(|manifest| plugin_manifest_can_be_called(manifest))
        .filter_map(|manifest| match read_provider(manifest) {
            Ok(provider) => provider,
            Err(reason) => {
                log_refusal(&manifest.plugin_id, &reason);
                None
            }
        })
        .collect()
}

/// 桌面端每次重画都会读一遍清单，同样的拒绝不重复记。
fn log_refusal(plugin_id: &str, reason: &str) {
    static LOGGED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let first = LOGGED
        .get_or_init(Default::default)
        .lock()
        .map(|mut logged| logged.insert(format!("{plugin_id}\n{reason}")))
        .unwrap_or(true);
    if first {
        crate::app_log!(
            "warn",
            "metadata.lookup",
            "providerRefused",
            format!("联网候选源没有注册：{reason}"),
            serde_json::json!({ "pluginId": plugin_id, "reason": reason })
        );
    }
}

/// 这个文件归不归联网源管：元数据写了 `libraryKind` 就认它，没写时看启用的库类型里哪些列了这个扩展名。
pub fn lookup_provider_serves(
    provider: &LookupProvider,
    manifests: &[PluginManifest],
    library_kind: Option<&str>,
    extension: &str,
) -> bool {
    if let Some(kind) = library_kind.map(str::trim).filter(|kind| !kind.is_empty()) {
        return provider.library_kinds.iter().any(|item| item == kind);
    }
    let extension = extension.trim_start_matches('.').to_lowercase();
    manifests
        .iter()
        .filter(|manifest| manifest.enabled)
        .filter_map(|manifest| manifest.contributes.get("libraryKind"))
        .filter(|kind| {
            kind.get("id")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|id| provider.library_kinds.iter().any(|item| item == id))
        })
        .filter_map(|kind| kind.get("match")?.as_array())
        .flatten()
        // 还要看字段的规则光凭扩展名认不出来。
        .filter(|rule| rule.get("fields").is_none())
        .filter_map(|rule| rule.get("extensions")?.as_array())
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .any(|item| {
            item.trim_start_matches('.')
                .eq_ignore_ascii_case(&extension)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(overrides: serde_json::Value) -> PluginManifest {
        let mut value = serde_json::json!({
            "pluginId": "user.lookup", "name": "查询插件", "version": "1.0.0",
            "kind": "provider", "category": "service", "description": "", "capabilities": [],
            "enabled": true, "sdk": "backend", "entry": {}, "source": "user", "runtime": "process",
            "permissions": ["network"], "compat": { "sdkVersion": "1" }, "status": "ready",
            "contributes": { "provider": {
                "action": "provider.searchCandidates", "label": "查查", "resultName": " 录音 ",
                "libraryKinds": ["audio"], "queryFields": ["title", "artist"],
                "requiredFields": ["title"], "matchFields": ["durationMs"], "requestsPerSecond": 1
            } }
        });
        for (key, item) in overrides.as_object().expect("overrides") {
            if key == "provider" {
                for (key, item) in item.as_object().expect("provider") {
                    value["contributes"]["provider"][key] = item.clone();
                }
            } else {
                value[key] = item.clone();
            }
        }
        serde_json::from_value(value).expect("test manifest should parse")
    }

    #[test]
    fn a_complete_declaration_registers() {
        let provider = read_provider(&manifest(serde_json::json!({})))
            .expect("should be accepted")
            .expect("should be a provider");
        assert_eq!(provider.label, "查查");
        assert_eq!(provider.result_name.as_deref(), Some("录音"));
        assert_eq!(provider.query_fields, ["title", "artist"]);
        assert_eq!(provider.requests_per_second, 1.0);
    }

    /// 旧形状和没有声明的插件读得过去，不算联网源，也不算被拒绝。
    #[test]
    fn older_shapes_are_read_but_are_not_providers() {
        for provider in [
            serde_json::json!({ "domain": "music", "fields": ["artist"], "manualTrigger": true, "candidateOnly": true }),
            serde_json::json!({ "lookup": { "action": "provider.lookupMetadataCandidate" } }),
            serde_json::json!(null),
        ] {
            let old = manifest(serde_json::json!({ "contributes": { "provider": provider } }));
            assert_eq!(read_provider(&old), Ok(None));
        }
        let none = manifest(serde_json::json!({ "contributes": {} }));
        assert_eq!(read_provider(&none), Ok(None));
    }

    #[test]
    fn broken_declarations_are_refused_with_a_reason() {
        let cases = [
            (serde_json::json!({ "permissions": [] }), "network"),
            (
                serde_json::json!({ "runtime": "manifest-only" }),
                "manifest-only",
            ),
            (
                serde_json::json!({ "provider": { "queryFields": [] } }),
                "queryFields",
            ),
            (
                serde_json::json!({ "provider": { "queryFields": ["title", "comment"] } }),
                "comment",
            ),
            (
                serde_json::json!({ "provider": { "requiredFields": ["album"] } }),
                "album",
            ),
            (
                serde_json::json!({ "provider": { "matchFields": ["title"] } }),
                "title",
            ),
            (
                serde_json::json!({ "provider": { "requestsPerSecond": 1e-20 } }),
                "requestsPerSecond",
            ),
            (
                serde_json::json!({ "provider": { "requestsPerSecond": 50 } }),
                "requestsPerSecond",
            ),
            (
                serde_json::json!({ "provider": { "action": 1 } }),
                "contributes.provider",
            ),
        ];
        for (overrides, reason) in cases {
            let refused = manifest(overrides.clone());
            let error = read_provider(&refused).expect_err("should be refused");
            assert!(error.contains(reason), "{overrides}: {error}");
            assert!(lookup_providers(&[refused]).is_empty());
        }
        let disabled = manifest(serde_json::json!({ "enabled": false }));
        assert!(lookup_providers(&[disabled]).is_empty());
    }

    #[test]
    fn a_stated_kind_wins_over_the_extension() {
        let provider = read_provider(&manifest(serde_json::json!({})))
            .expect("accepted")
            .expect("provider");
        let audio = manifest(serde_json::json!({
            "contributes": { "libraryKind": { "id": "audio", "match": [{ "extensions": ["flac"] }] } }
        }));
        let kinds = [audio];
        assert!(lookup_provider_serves(&provider, &kinds, None, ".FLAC"));
        assert!(lookup_provider_serves(
            &provider,
            &kinds,
            Some("audio"),
            "bin"
        ));
        assert!(!lookup_provider_serves(
            &provider,
            &kinds,
            Some("image"),
            "flac"
        ));
        assert!(!lookup_provider_serves(&provider, &kinds, None, "png"));
    }
}
