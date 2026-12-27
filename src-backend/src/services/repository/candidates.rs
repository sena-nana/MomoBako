//! 元数据候选：请解析器插件从本地文件里读出字段，存进素材的 `providerCandidates` 等用户确认；
//! 以及确认以后把候选填进空着的字段。
//!
//! 读文件和写库分两步：读的时候不占写锁，几百个文件的标签读多久都不挡别的写入。

use std::time::{Duration, Instant};

use super::*;
use crate::services::plugin_error::was_not_sent;

/// 插件崩过以后最多等这么久再问，比宿主最长的一次退避（8 秒）多一点。
const BACKOFF_WAIT: Duration = Duration::from_secs(10);
const BACKOFF_POLL: Duration = Duration::from_millis(100);
pub(super) const CANDIDATES_KEY: &str = "providerCandidates";
/// 一次交给插件多少个文件。
const PARSE_BATCH: usize = 64;
/// 逐个重读时，连着这么多个文件都让插件没有答复就不再试。
const MAX_FAILURES_IN_A_ROW: usize = 3;
/// 没有再试的文件报这一句，免得用户以为它也坏了。
const NOT_TRIED: &str = "解析器连着几次没有答复，这个文件没有再试，可以稍后单独再读";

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
    MANUAL_GROUP_KEY,
    "listeningStatus",
    "listeningProgress",
    "lastListenedAt",
    CANDIDATES_KEY,
];

/// 装着这些插件时候选能写的字段里，`keys` 的哪些能写。桌面端列候选时用，和后端采纳时认的一样。
pub fn writable_candidate_fields<'a>(
    manifests: &[PluginManifest],
    keys: impl IntoIterator<Item = &'a str>,
) -> HashSet<&'a str> {
    let writable = CandidateFields::of(manifests);
    keys.into_iter()
        .filter(|key| writable.allows(key))
        .collect()
}

/// 素材上这个字段是不是空着，候选能直接补上。标题仍是入库时种下的文件名时当作空着。
/// 桌面端分「补上空着的」和「勾选后替换」时用，和后端采纳时认的一样。
pub fn candidate_field_vacant(
    metadata: &BTreeMap<String, serde_json::Value>,
    filename: &str,
    key: &str,
) -> bool {
    match metadata.get(key) {
        None => true,
        Some(serde_json::Value::String(text)) if key == "title" => {
            let text = text.trim();
            let stem = filename.rsplit_once('.').map_or(filename, |(stem, _)| stem);
            text.is_empty() || text == filename || text == stem
        }
        Some(value) => !has_content(value),
    }
}

/// 启用的插件声明的库类型。
fn enabled_kinds(manifests: &[PluginManifest]) -> impl Iterator<Item = &serde_json::Value> {
    manifests
        .iter()
        .filter(|manifest| manifest.enabled)
        .filter_map(|manifest| manifest.contributes.get("libraryKind"))
}

/// 候选现在能写进素材的字段：通用的，加上启用的库类型插件在 `contributes.libraryKind.fields` 里声明的。
/// 只属于某种库类型的字段（例如作品在某个网站上的编号）由插件声明，核心不写死。
pub(super) struct CandidateFields {
    declared: HashSet<String>,
}

impl CandidateFields {
    pub(super) fn load(state: &RepositoryState) -> Result<Self, String> {
        Ok(Self::of(&state.list_plugins()?))
    }

    fn of(manifests: &[PluginManifest]) -> Self {
        Self::declared_by(enabled_kinds(manifests))
    }

    /// 通用的，加上 `kinds` 这几种库类型声明的。联网候选源能拿哪些字段去查照这个认。
    pub(super) fn of_kinds(manifests: &[PluginManifest], kinds: &[String]) -> Self {
        Self::declared_by(enabled_kinds(manifests).filter(|kind| {
            let id = kind.get("id").and_then(serde_json::Value::as_str);
            id.is_some_and(|id| kinds.iter().any(|kind| kind == id))
        }))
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
        CANDIDATE_FIELDS.contains(&key) || self.declared.contains(key)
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

/// 一个启用、能调用、声明了 `contributes.parser.action` 的解析器。
struct Parser {
    plugin_id: String,
    action: String,
    /// 小写扩展名。
    extensions: Vec<String>,
    /// 没有声明读取资源库的权限时，不能把文件交给它的原因。
    blocked: Option<String>,
}

fn parsers(state: &RepositoryState) -> Result<Vec<Parser>, String> {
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
            Some(Parser {
                action: parser.action?,
                extensions: extensions.collect(),
                blocked: parser_block_reason(&manifest),
                plugin_id: manifest.plugin_id,
            })
        })
        .collect())
}

/// 一个文件的答复：候选、什么也没读到，或者读不出的原因。
type ParserAnswer = Result<Option<serde_json::Value>, String>;

/// 让一个解析器读一批文件，每个文件都有答复。
///
/// 整批没有答复，多半是其中一个文件让插件崩了或超时，逐个重读，找出是哪个，其余的照常有结果。连着几个
/// 都不行就是插件自己的问题，剩下的不再试，免得每个都等到超时。
fn ask_parser<'a>(
    catalog: &PluginCatalog,
    plugin_id: &str,
    action: &str,
    batch: &[&'a ParserEntry],
) -> Vec<(&'a ParserEntry, ParserAnswer)> {
    let ask = |entries: &[&'a ParserEntry]| {
        let payload = serde_json::json!({
            "entries": entries
                .iter()
                .map(|entry| serde_json::json!({
                    "path": entry.path,
                    "absolutePath": entry.absolute_path,
                    "extension": entry.extension,
                }))
                .collect::<Vec<_>>(),
        });
        let mut response = wait_out_backoff(|| catalog.call(plugin_id, action, payload.clone()))
            .and_then(|value| serde_json::from_value::<ParserResponse>(value).map_err(json_error))
            .map_err(|error| format!("{plugin_id}: {error}"))?;
        let answers = entries.iter().map(|entry| {
            let answer = match response.errors_by_path.remove(&entry.path) {
                Some(error) => Err(error),
                None => Ok(response.candidates_by_path.remove(&entry.path)),
            };
            (*entry, answer)
        });
        Ok::<_, String>(answers.collect::<Vec<_>>())
    };
    isolate_failures(batch, ask)
}

/// 上一个文件弄崩了插件，重新启动前要等的时间不能算到下一个文件头上：等到能启动再问。
///
/// 只在后台线程里等，还没拿写锁。退避最长 8 秒，插件放弃重启后返回的是别的错误码，不会一直等。
pub(super) fn wait_out_backoff<T>(call: impl Fn() -> Result<T, String>) -> Result<T, String> {
    // 排队可能很久，从第一次被退回开始算。
    let mut returned_at = None;
    loop {
        match call() {
            Err(error)
                if was_not_sent(&error)
                    && returned_at.get_or_insert_with(Instant::now).elapsed() < BACKOFF_WAIT =>
            {
                std::thread::sleep(BACKOFF_POLL);
            }
            answer => return answer,
        }
    }
}

/// 整批问一次；整批失败时逐个再问，连着失败 [`MAX_FAILURES_IN_A_ROW`] 次就停。
fn isolate_failures<T: Copy, A>(
    batch: &[T],
    ask: impl Fn(&[T]) -> Result<Vec<(T, Result<A, String>)>, String>,
) -> Vec<(T, Result<A, String>)> {
    let error = match ask(batch) {
        Ok(answers) => return answers,
        Err(error) => error,
    };
    if batch.len() == 1 {
        return vec![(batch[0], Err(error))];
    }
    eprintln!("metadata parser batch failed, reading files one by one: {error}");
    let mut failures = 0;
    let mut answers = Vec::new();
    for entry in batch {
        if failures == MAX_FAILURES_IN_A_ROW {
            answers.push((*entry, Err(NOT_TRIED.to_string())));
            continue;
        }
        match ask(&[*entry]) {
            Ok(answer) => {
                failures = 0;
                answers.extend(answer);
            }
            Err(error) => {
                failures += 1;
                answers.push((*entry, Err(error)));
            }
        }
    }
    answers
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
    let (blocked, parsers) = parsers
        .into_iter()
        .partition::<Vec<_>, _>(|parser| parser.blocked.is_some());
    note_blocked_parsers(&blocked, &parsers, &entries, &mut parsed.failures);
    for Parser {
        plugin_id,
        action,
        extensions,
        ..
    } in parsers
    {
        let matching = entries
            .iter()
            .filter(|entry| extensions.contains(&entry.extension))
            .collect::<Vec<_>>();
        // 放弃过一批的解析器不再试后面的批次，否则插件卡死时每批都要等满几次超时。
        let mut gave_up = false;
        for batch in matching.chunks(PARSE_BATCH) {
            let answers = if gave_up {
                batch
                    .iter()
                    .map(|entry| (*entry, Err(NOT_TRIED.to_string())))
                    .collect()
            } else {
                ask_parser(&catalog, &plugin_id, &action, batch)
            };
            gave_up |= answers
                .iter()
                .any(|(_, answer)| matches!(answer, Err(error) if error == NOT_TRIED));
            for (entry, answer) in answers {
                match answer {
                    Ok(Some(candidate)) => found
                        .entry(entry.asset_id.clone())
                        .or_default()
                        .push(candidate),
                    Ok(None) => {}
                    Err(error) => {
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
    }
    parsed.found = found.into_iter().collect();
    Ok(parsed)
}

/// 没有权限的解析器不调用，记一条日志。只有它认得的文件算读取失败，把原因告诉用户；
/// 别的解析器也认得的照常有结果，不用报。
fn note_blocked_parsers(
    blocked: &[Parser],
    allowed: &[Parser],
    entries: &[ParserEntry],
    failures: &mut Vec<MetadataBatchFailure>,
) {
    for parser in blocked {
        let reason = parser.blocked.as_deref().unwrap_or_default();
        let mut wanted = entries
            .iter()
            .filter(|entry| parser.extensions.contains(&entry.extension))
            .peekable();
        if wanted.peek().is_none() {
            continue;
        }
        log_blocked_parser(&parser.plugin_id, reason);
        failures.extend(
            wanted
                .filter(|entry| {
                    !allowed
                        .iter()
                        .any(|other| other.extensions.contains(&entry.extension))
                })
                .map(|entry| MetadataBatchFailure {
                    asset_id: entry.asset_id.clone(),
                    error: reason.to_string(),
                }),
        );
    }
}

/// 写：把候选存进各素材的 `providerCandidates`，同一来源的旧候选换掉。每个字段素材上都已经有了的候选不存。
/// 一个素材一条修订。存候选不算用户改了什么，不进操作记录。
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
        operation_id: None,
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
pub(super) fn merged_candidates(
    current: &BTreeMap<String, serde_json::Value>,
    candidates: Vec<serde_json::Value>,
    writable: &CandidateFields,
) -> BTreeMap<String, serde_json::Value> {
    let stored = stored_candidates(current);
    let source = |candidate: &serde_json::Value| candidate_source(candidate).map(str::to_string);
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
/// 同一来源给了几个候选时它们是互相替代的（联网查到的几个录音），只用排第一的那个，不拿后面的补缺，
/// 免得把两张专辑的信息拼到一起；排第一的采纳完了，后面的一起拿掉。
pub(super) fn adopted_candidates(
    current: &BTreeMap<String, serde_json::Value>,
    filename: &str,
    writable: &CandidateFields,
) -> BTreeMap<String, serde_json::Value> {
    let stored = stored_candidates(current);
    let vacant = |key: &str| candidate_field_vacant(current, filename, key);
    let mut sources = HashSet::new();
    let (first, spare): (Vec<_>, Vec<_>) = stored.iter().partition(|candidate| {
        candidate_source(candidate).is_none_or(|source| sources.insert(source))
    });
    let mut patch = BTreeMap::new();
    for (key, value) in first.iter().copied().flat_map(candidate_fields) {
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
    let settled = first
        .iter()
        .filter(|candidate| candidate_settled(candidate, &after, writable))
        .filter_map(|candidate| candidate_source(candidate))
        .collect::<HashSet<_>>();
    let left = stored
        .iter()
        .filter(|candidate| !candidate_settled(candidate, &after, writable))
        .filter(|candidate| {
            !spare.contains(candidate)
                || candidate_source(candidate).is_none_or(|source| !settled.contains(source))
        })
        .cloned()
        .collect::<Vec<_>>();
    patch.insert(CANDIDATES_KEY.to_string(), left.into());
    patch
}

fn candidate_source(candidate: &serde_json::Value) -> Option<&str> {
    candidate.get("source").and_then(serde_json::Value::as_str)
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

pub(super) fn has_content(value: &serde_json::Value) -> bool {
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

    /// 一个文件让整批失败时，只有它自己算失败；怎么问都不行时，试过几个就停。
    #[test]
    fn a_file_after_a_crash_waits_for_the_restart_instead_of_failing() {
        use crate::services::plugin_error::{
            PluginCallError, PROCESS_BACKOFF, PROCESS_UNAVAILABLE,
        };
        let calls = std::cell::Cell::new(0);
        let failing = |code: &'static str, times: i32| {
            calls.set(0);
            let calls = &calls;
            move || {
                calls.set(calls.get() + 1);
                if calls.get() <= times {
                    return Err(String::from(PluginCallError::new(code, "刚失败过")));
                }
                Ok(())
            }
        };
        assert_eq!(wait_out_backoff(failing(PROCESS_BACKOFF, 2)), Ok(()));
        assert!(wait_out_backoff(failing(PROCESS_UNAVAILABLE, 2)).is_err());
        assert_eq!(calls.get(), 1, "放弃重启的插件不再等");
    }

    #[test]
    fn a_crashing_file_is_isolated_and_a_broken_parser_is_given_up() {
        let calls = std::cell::Cell::new(0);
        let ask = |bad: std::ops::Range<i32>| {
            let calls = &calls;
            move |entries: &[i32]| {
                calls.set(calls.get() + 1);
                if entries.iter().any(|entry| bad.contains(entry)) {
                    return Err("崩了".to_string());
                }
                Ok(entries.iter().map(|entry| (*entry, Ok(()))).collect())
            }
        };
        let batch = (0..10).collect::<Vec<_>>();
        let failed = |answers: Vec<(i32, Result<(), String>)>| {
            assert_eq!(answers.len(), 10);
            let failed = answers.into_iter().filter(|(_, answer)| answer.is_err());
            failed.map(|(entry, _)| entry).collect::<Vec<_>>()
        };
        assert_eq!(failed(isolate_failures(&batch, ask(4..5))), [4]);
        calls.set(0);
        assert_eq!(failed(isolate_failures(&batch, ask(0..10))), batch);
        assert_eq!(calls.get(), 1 + MAX_FAILURES_IN_A_ROW);
    }
}
