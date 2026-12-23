//! 元数据候选：请解析器插件从本地文件里读出字段，存进素材的 `providerCandidates` 等用户确认；
//! 以及确认以后把候选填进空着的字段。
//!
//! 读文件和写库分两步：读的时候不占写锁，几百个文件的标签读多久都不挡别的写入。

use super::*;
use crate::services::plugin_error::is_permission_denied;

const CANDIDATES_KEY: &str = "providerCandidates";
/// 一次交给插件多少个文件。
const PARSE_BATCH: usize = 64;

/// 不分库类型、候选都能写进素材的字段：作品信息、音频标签和流信息。
const CANDIDATE_FIELDS: &[&str] = &[
    "workId",
    "title",
    "workTitle",
    "circle",
    "creator",
    "voiceActors",
    "characters",
    "series",
    "scenarioTags",
    "audioTraits",
    "nsfw",
    "ageRating",
    "language",
    "releaseDate",
    "price",
    "dlCount",
    "sales",
    "reviewCount",
    "rateCount",
    "rateAverage",
    "rateCountDetail",
    "rank",
    "cover",
    "coverUrl",
    "coverSourceWorkId",
    "sourceUrl",
    "purchaseSource",
    "artist",
    "album",
    "albumArtist",
    "trackNumber",
    "discNumber",
    "genre",
    "year",
    "durationMs",
    "bitrate",
    "sampleRate",
    "channels",
    "codec",
];

/// 归用户、播放器和核心的字段：库类型插件声明了、候选里带了也不写。
const PROTECTED_FIELDS: &[&str] = &[
    "comment",
    "rating",
    "tags",
    "tagGroups",
    "link",
    "libraryKind",
    "listeningStatus",
    "listeningProgress",
    "lastListenedAt",
    CANDIDATES_KEY,
];

/// 候选的这个字段是不是哪种库类型都能写。
pub fn candidate_field_allowed(key: &str) -> bool {
    CANDIDATE_FIELDS.contains(&key)
}

/// 候选现在能写进素材的字段：通用的，加上启用的库类型插件在 `contributes.libraryKind.fields` 里声明的。
/// 只属于某种库类型的字段（例如作品在某个网站上的编号）由插件声明，核心不写死。
pub(super) struct CandidateFields {
    declared: HashSet<String>,
}

impl CandidateFields {
    pub(super) fn load(state: &RepositoryState) -> Result<Self, String> {
        let manifests = state.list_plugins()?;
        Ok(Self::declared_by(
            manifests
                .iter()
                .filter(|manifest| manifest.enabled)
                .filter_map(|manifest| manifest.contributes.get("libraryKind")),
        ))
    }

    /// `kinds` 是各插件的 `contributes.libraryKind`。
    fn declared_by<'a>(kinds: impl Iterator<Item = &'a serde_json::Value>) -> Self {
        let declared = kinds
            .filter_map(|kind| kind.get("fields")?.as_array())
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .filter(|key| !PROTECTED_FIELDS.contains(key))
            .map(str::to_string)
            .collect();
        Self { declared }
    }

    pub(super) fn allows(&self, key: &str) -> bool {
        candidate_field_allowed(key) || self.declared.contains(key)
    }
}

/// 解析器读出来、还没写库的结果。
#[derive(Debug, Default)]
pub(crate) struct ParsedCandidates {
    /// 素材 id 和它的候选。一个文件可以有几个解析器各给一条。
    found: Vec<(String, Vec<serde_json::Value>)>,
    failures: Vec<MetadataBatchFailure>,
}

/// 解析器插件 `contributes.parser` 里用得到的部分。没有 `action` 的只是声明，不调用。
#[derive(Debug, Deserialize)]
struct ParserContribution {
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    extensions: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ParserResponse {
    #[serde(default)]
    candidates_by_path: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    errors_by_path: BTreeMap<String, String>,
}

struct ParserEntry {
    asset_id: String,
    path: String,
    absolute_path: String,
    extension: String,
}

/// 启用、能调用、声明了 `contributes.parser.action` 的解析器：插件、方法、扩展名（小写）。
fn parsers(state: &RepositoryState) -> Result<Vec<(String, String, Vec<String>)>, String> {
    Ok(state
        .list_plugins()?
        .into_iter()
        .filter(plugin_manifest_can_be_called)
        .filter_map(|manifest| {
            let raw = manifest.contributes.get("parser")?.clone();
            let parser = serde_json::from_value::<ParserContribution>(raw)
                .map_err(|error| {
                    eprintln!(
                        "parser contribution of {} is invalid: {error}",
                        manifest.plugin_id
                    )
                })
                .ok()?;
            let extensions = parser.extensions.iter().map(|item| item.to_lowercase());
            Some((manifest.plugin_id, parser.action?, extensions.collect()))
        })
        .collect())
}

/// 读：按扩展名把文件分给解析器。没有解析器认得的文件不算失败；在线条目没有本地文件，记进失败。
pub(super) fn read_candidates(
    state: &RepositoryState,
    request: &MetadataCandidatesRequest,
) -> Result<ParsedCandidates, String> {
    let parsers = parsers(state)?;
    let (_, mut connection) = open_repository(state, &request.repo_id)?;
    let tx = connection.transaction().map_err(db_error)?;
    let mut parsed = ParsedCandidates::default();
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    for asset_id in &request.asset_ids {
        if !seen.insert(asset_id) {
            continue;
        }
        let summary = load_asset_summary_from_transaction(&tx, &request.repo_id, asset_id)
            .map_err(db_error)?;
        let local = summary.and_then(|summary| {
            let absolute_path = summary
                .local_absolute_path
                .filter(|_| !summary.is_virtual)?;
            Some(ParserEntry {
                asset_id: asset_id.clone(),
                path: summary.path,
                absolute_path,
                extension: summary.extension.trim_start_matches('.').to_lowercase(),
            })
        });
        match local {
            Some(entry) => entries.push(entry),
            None => parsed.failures.push(MetadataBatchFailure {
                asset_id: asset_id.clone(),
                error: format!("asset has no local file: {asset_id}"),
            }),
        }
    }
    drop(tx);
    let mut found = BTreeMap::<String, Vec<serde_json::Value>>::new();
    let catalog = plugin_catalog(&state.root);
    for (plugin_id, action, extensions) in parsers {
        let matching = entries
            .iter()
            .filter(|entry| extensions.contains(&entry.extension))
            .collect::<Vec<_>>();
        for batch in matching.chunks(PARSE_BATCH) {
            let payload = serde_json::json!({
                "entries": batch
                    .iter()
                    .map(|entry| serde_json::json!({
                        "path": entry.path,
                        "absolutePath": entry.absolute_path,
                        "extension": entry.extension,
                    }))
                    .collect::<Vec<_>>(),
            });
            let response = catalog
                .call(&plugin_id, &action, payload)
                .and_then(|value| {
                    serde_json::from_value::<ParserResponse>(value).map_err(json_error)
                });
            let mut response = match response {
                Ok(response) => response,
                // 没有权限的解析器只影响它自己的结果，别的解析器照常跑。
                Err(error) if is_permission_denied(&error) => {
                    parsed
                        .failures
                        .extend(batch.iter().map(|entry| MetadataBatchFailure {
                            asset_id: entry.asset_id.clone(),
                            error: error.clone(),
                        }));
                    continue;
                }
                Err(error) => {
                    eprintln!("metadata parser {plugin_id} failed: {error}");
                    return Err(format!("{plugin_id}: {error}"));
                }
            };
            for entry in batch {
                if let Some(candidate) = response.candidates_by_path.remove(&entry.path) {
                    found
                        .entry(entry.asset_id.clone())
                        .or_default()
                        .push(candidate);
                }
                if let Some(error) = response.errors_by_path.remove(&entry.path) {
                    eprintln!(
                        "metadata parser {plugin_id} failed for {}: {error}",
                        entry.path
                    );
                    parsed.failures.push(MetadataBatchFailure {
                        asset_id: entry.asset_id.clone(),
                        error: format!("{}: {error}", entry.path),
                    });
                }
            }
        }
    }
    parsed.found = found.into_iter().collect();
    Ok(parsed)
}

/// 写：把候选存进各素材的 `providerCandidates`，同一来源的旧候选换掉。每个字段素材上都已经有了的候选不存。
/// 一个素材一条修订，能和批量编辑一样整批撤销。
pub(super) fn store_candidates(
    state: &RepositoryState,
    repo_id: &str,
    asset_ids: Vec<String>,
    parsed: ParsedCandidates,
) -> Result<MetadataBatchResponse, String> {
    let writable = CandidateFields::load(state)?;
    let (repo, mut connection) = open_repository(state, repo_id)?;
    let mut response = MetadataBatchResponse {
        repo_id: repo_id.to_string(),
        updated: Vec::new(),
        unchanged_asset_ids: Vec::new(),
        failures: parsed.failures,
    };
    let mut touched = HashSet::new();
    for (asset_id, candidates) in parsed.found {
        touched.insert(asset_id.clone());
        let stored = patch_asset(
            state,
            &repo,
            &mut connection,
            &asset_id,
            "parser.candidates",
            |current, _| merged_candidates(current, candidates, &writable),
        );
        response.note(asset_id, stored);
    }
    let failed = response
        .failures
        .iter()
        .map(|failure| failure.asset_id.clone())
        .collect::<HashSet<_>>();
    response.unchanged_asset_ids.extend(
        asset_ids
            .into_iter()
            .filter(|asset_id| !touched.contains(asset_id) && !failed.contains(asset_id)),
    );
    Ok(response)
}

/// 存候选要写的补丁；和现在存着的一样时是空的。
fn merged_candidates(
    current: &BTreeMap<String, serde_json::Value>,
    candidates: Vec<serde_json::Value>,
    writable: &CandidateFields,
) -> BTreeMap<String, serde_json::Value> {
    let stored = stored_candidates(current);
    let source = |candidate: &serde_json::Value| {
        candidate
            .get("source")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    };
    let fresh = candidates.iter().map(source).collect::<Vec<_>>();
    let mut next = stored
        .iter()
        .filter(|candidate| !fresh.contains(&source(candidate)))
        .cloned()
        .collect::<Vec<_>>();
    next.extend(
        candidates
            .into_iter()
            .filter(|candidate| !candidate_settled(candidate, current, writable)),
    );
    if next == stored {
        BTreeMap::new()
    } else {
        BTreeMap::from([(CANDIDATES_KEY.to_string(), next.into())])
    }
}

/// 采纳候选要写的补丁：按候选的先后，只填素材上还空着的字段；填完以后没有新东西可给的候选从列表里拿掉。
///
/// 标题在入库时就种成了文件名，仍是文件名时当作空着。
pub(super) fn adopted_candidates(
    current: &BTreeMap<String, serde_json::Value>,
    filename: &str,
    writable: &CandidateFields,
) -> BTreeMap<String, serde_json::Value> {
    let stored = stored_candidates(current);
    let stem = filename.rsplit_once('.').map_or(filename, |(stem, _)| stem);
    let vacant = |key: &str| match current.get(key) {
        None => true,
        Some(serde_json::Value::String(text)) if key == "title" => {
            let text = text.trim();
            text.is_empty() || text == filename || text == stem
        }
        Some(value) => !has_content(value),
    };
    let mut patch = BTreeMap::new();
    for (key, value) in stored.iter().flat_map(candidate_fields) {
        if writable.allows(key) && has_content(value) && vacant(key) {
            patch
                .entry(key.to_string())
                .or_insert_with(|| value.clone());
        }
    }
    if patch.is_empty() {
        return patch;
    }
    let mut after = current.clone();
    after.extend(patch.clone());
    let left = stored
        .into_iter()
        .filter(|candidate| !candidate_settled(candidate, &after, writable))
        .collect::<Vec<_>>();
    patch.insert(CANDIDATES_KEY.to_string(), left.into());
    patch
}

/// 候选能写的字段素材上都已经是同样的值。
fn candidate_settled(
    candidate: &serde_json::Value,
    current: &BTreeMap<String, serde_json::Value>,
    writable: &CandidateFields,
) -> bool {
    candidate_fields(candidate)
        .into_iter()
        .filter(|(key, value)| writable.allows(key) && has_content(value))
        .all(|(key, value)| current.get(key) == Some(value))
}

fn stored_candidates(current: &BTreeMap<String, serde_json::Value>) -> Vec<serde_json::Value> {
    current
        .get(CANDIDATES_KEY)
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// 候选的字段：在 `fields` 里，没有时在 `metadata` 里，都没有时是候选对象自己。
fn candidate_fields(candidate: &serde_json::Value) -> Vec<(&str, &serde_json::Value)> {
    ["fields", "metadata"]
        .iter()
        .find_map(|key| candidate.get(*key)?.as_object())
        .or_else(|| candidate.as_object())
        .into_iter()
        .flatten()
        .map(|(key, value)| (key.as_str(), value))
        .collect()
}

fn has_content(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => false,
        serde_json::Value::String(text) => !text.trim().is_empty(),
        serde_json::Value::Array(items) => !items.is_empty(),
        _ => true,
    }
}

#[cfg(test)]
impl ParsedCandidates {
    pub(super) fn of(found: Vec<(String, Vec<serde_json::Value>)>) -> Self {
        Self {
            found,
            failures: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 库类型声明的字段可以写；用户的字段声明了也不行，没声明的不认识。
    #[test]
    fn library_kinds_add_fields_but_never_the_protected_ones() {
        let kind = serde_json::json!({ "fields": ["shelfNumber", "rating", "comment"] });
        let fields = CandidateFields::declared_by([&kind].into_iter());
        assert!(fields.allows("shelfNumber"));
        assert!(fields.allows("artist"), "通用字段不用声明");
        assert!(!fields.allows("rating") && !fields.allows("comment"));
        assert!(!fields.allows("isbn"));
    }
}
