//! 联网查信息：把清单列出的字段值交给联网候选源，结果存成候选等用户确认。
//!
//! 限流、缓存、重试、取消和存结果都由宿主做，插件只管把一组字段变成一次请求。
//! - `lookup/contribution.rs`：哪些插件是能用的联网源；
//! - `lookup/query.rs`：从元数据里取能发的字段值；
//! - `lookup/pace.rs`：每秒次数和可取消的等待；
//! - `lookup/cache.rs`：30 天的答复缓存。

use super::*;

mod cache;
mod contribution;
mod pace;
mod query;

use cache::LookupCache;
pub use contribution::{lookup_provider_serves, lookup_providers, LookupProvider};
pub(crate) use pace::RateLimiter;
use pace::{paced, wait_for};
use query::{build_query, Query};

/// 一个素材最多留几个候选。
const MAX_CANDIDATES: usize = 5;
/// 被限流时最多再问几次。
const MAX_THROTTLE_RETRIES: usize = 3;
/// 服务没说等多久时等多少秒，以及最多等多少秒。
const DEFAULT_BACKOFF_SECONDS: u64 = 30;
const MAX_BACKOFF_SECONDS: u64 = 120;
/// 连着这么多个文件没有答复，剩下的不再问。
const MAX_FAILURES_IN_A_ROW: usize = 3;

/// 查询要用到的外部世界：插件、时钟和睡眠。测试里换成假的。
pub(crate) trait LookupHost: Send + Sync {
    /// 现在装着的插件。
    fn manifests(&self) -> Result<Vec<PluginManifest>, String>;
    fn call(
        &self,
        plugin_id: &str,
        action: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, String>;
    /// 墙上时间，算缓存过期用。
    fn now(&self) -> SystemTime;
    /// 单调时间，算间隔用。
    fn elapsed(&self) -> Duration;
    fn sleep(&self, duration: Duration);
    fn limiter(&self) -> &RateLimiter;
}

/// 真的插件目录和系统时钟。
pub(crate) struct PluginLookupHost<'a> {
    state: &'a RepositoryState,
}

impl<'a> PluginLookupHost<'a> {
    pub(crate) fn new(state: &'a RepositoryState) -> Self {
        Self { state }
    }
}

impl LookupHost for PluginLookupHost<'_> {
    fn manifests(&self) -> Result<Vec<PluginManifest>, String> {
        self.state.list_plugins()
    }

    fn call(
        &self,
        plugin_id: &str,
        action: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        plugin_catalog(&self.state.root).call(plugin_id, action, payload)
    }

    fn now(&self) -> SystemTime {
        SystemTime::now()
    }

    fn elapsed(&self) -> Duration {
        static START: OnceLock<std::time::Instant> = OnceLock::new();
        START.get_or_init(std::time::Instant::now).elapsed()
    }

    fn sleep(&self, duration: Duration) {
        thread::sleep(duration);
    }

    fn limiter(&self) -> &RateLimiter {
        static LIMITER: OnceLock<RateLimiter> = OnceLock::new();
        LIMITER.get_or_init(RateLimiter::default)
    }
}

/// 一个素材问到的答复。
#[derive(Debug, Clone, PartialEq)]
enum Answer {
    Found(Vec<serde_json::Value>),
    NotFound,
    MissingFields,
    Unsupported,
    NetworkFailed(String),
    /// 服务要求等多少秒，没说时是空的。
    Throttled(Option<u64>),
    Failed(String),
}

/// 插件动作的输出。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProviderResponse {
    status: String,
    #[serde(default)]
    candidates: Vec<serde_json::Value>,
    #[serde(default)]
    retry_after_seconds: Option<u64>,
    #[serde(default)]
    message: Option<String>,
}

/// 只能是数字的候选字段。
const NUMBER_FIELDS: &[&str] = &[
    "year",
    "trackNumber",
    "discNumber",
    "seasonNumber",
    "durationMs",
    "bitrate",
    "sampleRate",
    "channels",
];
/// 一段文字最多这么多字、一个列表最多这么多项。
const MAX_TEXT_CHARS: usize = 2_000;
const MAX_LIST_ITEMS: usize = 100;

/// 候选值的样子对不对：数字字段只收数字，其余收短文字、数字、是否和它们的短列表。不合格的丢掉并记日志。
fn storable(plugin_id: &str, key: &str, value: &serde_json::Value) -> bool {
    let plain = |value: &serde_json::Value| match value {
        serde_json::Value::String(text) => {
            text.chars().take(MAX_TEXT_CHARS + 1).count() <= MAX_TEXT_CHARS
        }
        serde_json::Value::Number(_) | serde_json::Value::Bool(_) => true,
        _ => false,
    };
    let fits = if NUMBER_FIELDS.contains(&key) {
        value.is_number()
    } else if let Some(items) = value.as_array() {
        items.len() <= MAX_LIST_ITEMS && items.iter().all(plain)
    } else {
        plain(value)
    };
    if !fits {
        crate::app_log!(
            "warn",
            "metadata.lookup",
            "candidateValueRefused",
            "插件给的候选值类型不对或太长，没有采用。",
            serde_json::json!({ "pluginId": plugin_id, "field": key })
        );
    }
    fits
}

/// 把插件的输出认成一种答复。候选的 `source` 由宿主写，插件不能冒充别的来源。
fn read_answer(provider: &LookupProvider, output: Result<serde_json::Value, String>) -> Answer {
    let response = output
        .and_then(|value| serde_json::from_value::<ProviderResponse>(value).map_err(json_error));
    let response = match response {
        Ok(response) => response,
        Err(error) => return Answer::Failed(error),
    };
    let message = response.message.unwrap_or_default();
    match response.status.as_str() {
        "found" => {
            let candidates = response
                .candidates
                .iter()
                .filter_map(|candidate| {
                    let fields = candidate
                        .get("fields")?
                        .as_object()?
                        .iter()
                        .filter(|(key, value)| storable(&provider.plugin_id, key, value))
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect::<serde_json::Map<_, _>>();
                    if fields.is_empty() {
                        return None;
                    }
                    let confidence = candidate
                        .get("confidence")
                        .and_then(serde_json::Value::as_f64)
                        .unwrap_or_default()
                        .clamp(0.0, 1.0);
                    Some(serde_json::json!({
                        "source": provider.label,
                        "confidence": confidence,
                        "fields": fields,
                    }))
                })
                .take(MAX_CANDIDATES)
                .collect::<Vec<_>>();
            if candidates.is_empty() {
                Answer::NotFound
            } else {
                Answer::Found(candidates)
            }
        }
        "notFound" => Answer::NotFound,
        "networkError" => Answer::NetworkFailed(message),
        "throttled" => Answer::Throttled(response.retry_after_seconds),
        status => Answer::Failed(format!("插件给了不认识的状态：{status}")),
    }
}

/// 一次查询：源、要查的素材，以及向外报进度和存结果的办法。
pub(crate) struct Lookup<'a> {
    pub(crate) state: &'a RepositoryState,
    pub(crate) host: &'a dyn LookupHost,
    pub(crate) cancellation: &'a dyn CancellationCheck,
    pub(crate) report: &'a dyn Fn(LookupProgress),
    /// 把一个素材的候选写进资源库，返回写下的修订。写锁由调用方占，取消以后也要写完。
    pub(crate) store: &'a dyn Fn(&str, Vec<serde_json::Value>) -> Result<Option<String>, String>,
}

/// 现在查到第几个，写进度用。
struct Position<'a> {
    label: &'a str,
    current: u64,
    total: u64,
}

impl Position<'_> {
    fn progress(&self, waiting: Option<u64>) -> LookupProgress {
        let (phase, label) = match waiting {
            Some(seconds) => ("waiting", format!("查得太频繁，{seconds} 秒后自动继续。")),
            None if self.total > 1 => (
                "lookup",
                format!(
                    "正在查 {}，第 {} 个，共 {} 个",
                    self.label, self.current, self.total
                ),
            ),
            None => ("lookup", format!("正在查 {}", self.label)),
        };
        LookupProgress {
            phase,
            label,
            current: self.current,
            total: self.total,
            percent: (self.total > 1).then(|| self.current as f64 * 100.0 / self.total as f64),
        }
    }
}

impl Lookup<'_> {
    /// 逐个查。每个素材先看缓存，没有再按节奏问插件，结果马上存；取消、连着失败或一直被限流时停下。
    pub(crate) fn run(
        &self,
        request: MetadataLookupRequest,
    ) -> Result<MetadataLookupResponse, String> {
        let manifests = self.host.manifests()?;
        let provider = lookup_providers(&manifests)
            .into_iter()
            .find(|provider| provider.plugin_id == request.plugin_id)
            .ok_or_else(|| format!("联网候选源不可用：{}", request.plugin_id))?;
        let kinds = AssetKinds::from_manifests(manifests.iter());
        let cache = LookupCache::open(&self.state.root, &provider.plugin_id, self.host.now())
            .map_err(|error| {
                crate::app_log!(
                    "warn",
                    "metadata.lookup",
                    "cacheOpenFailed",
                    "联网查询的缓存打不开，这次不用缓存。",
                    serde_json::json!({ "pluginId": provider.plugin_id, "error": error })
                );
            })
            .ok();
        let (_, mut connection) = open_repository(self.state, &request.repo_id)?;
        let mut seen = HashSet::new();
        let asset_ids = request
            .asset_ids
            .iter()
            .filter(|asset_id| seen.insert(asset_id.as_str()))
            .collect::<Vec<_>>();
        let mut items = Vec::new();
        let mut failures = 0;
        // 停下以后剩下的素材用同一个结局，不再问。
        let mut given_up: Option<Answer> = None;
        let mut cancelled = false;
        for (index, asset_id) in asset_ids.iter().enumerate() {
            if let Some(answer) = &given_up {
                items.push(self.settle(&provider, asset_id, answer.clone()));
                continue;
            }
            if self.cancellation.is_cancelled() {
                cancelled = true;
                break;
            }
            let position = Position {
                label: &provider.label,
                current: index as u64 + 1,
                total: asset_ids.len() as u64,
            };
            (self.report)(position.progress(None));
            let query = build_query(
                &mut connection,
                &request.repo_id,
                asset_id,
                &provider,
                &kinds,
            );
            let answer = match query {
                Ok(Query::Settled(answer)) => answer,
                Ok(Query::Ready(payload)) => {
                    let cache = cache.as_ref();
                    match self.ask(&provider, cache, request.refresh, payload, &position) {
                        Some(answer) => answer,
                        None => {
                            cancelled = true;
                            break;
                        }
                    }
                }
                Err(error) => Answer::Failed(error),
            };
            match &answer {
                Answer::Throttled(_) => given_up = Some(answer.clone()),
                Answer::NetworkFailed(_) | Answer::Failed(_) => {
                    failures += 1;
                    if failures == MAX_FAILURES_IN_A_ROW {
                        given_up = Some(answer.clone());
                    }
                }
                Answer::Found(_) | Answer::NotFound => failures = 0,
                Answer::MissingFields | Answer::Unsupported => {}
            }
            items.push(self.settle(&provider, asset_id, answer));
        }
        Ok(MetadataLookupResponse {
            repo_id: request.repo_id,
            plugin_id: provider.plugin_id,
            items,
            cancelled,
        })
    }

    /// 问一个素材：缓存、限流、退避重试。等待中取消时返回 `None`。
    fn ask(
        &self,
        provider: &LookupProvider,
        cache: Option<&LookupCache>,
        refresh: bool,
        payload: serde_json::Value,
        position: &Position<'_>,
    ) -> Option<Answer> {
        let key = LookupCache::key(&provider.plugin_id, &provider.action, &payload);
        if let Some(answer) = cache
            .filter(|_| !refresh)
            .and_then(|cache| cache.get(&key, self.host.now()))
        {
            return Some(answer);
        }
        for attempt in 0..=MAX_THROTTLE_RETRIES {
            let output = paced(
                self.host,
                &provider.plugin_id,
                provider.requests_per_second,
                self.cancellation,
                || {
                    self.host
                        .call(&provider.plugin_id, &provider.action, payload.clone())
                },
            )?;
            let answer = read_answer(provider, output);
            let found: &[serde_json::Value] = match &answer {
                Answer::Found(candidates) => candidates,
                Answer::NotFound => &[],
                Answer::Throttled(retry_after) if attempt < MAX_THROTTLE_RETRIES => {
                    let seconds = retry_after
                        .unwrap_or(DEFAULT_BACKOFF_SECONDS)
                        .clamp(1, MAX_BACKOFF_SECONDS);
                    let resumed = wait_for(
                        self.host,
                        Duration::from_secs(seconds),
                        self.cancellation,
                        |left| (self.report)(position.progress(Some(left))),
                    );
                    if !resumed {
                        return None;
                    }
                    (self.report)(position.progress(None));
                    continue;
                }
                _ => return Some(answer),
            };
            if let Some(cache) = cache {
                cache.put(&key, found, self.host.now());
            }
            return Some(answer);
        }
        unreachable!("最后一次重试一定会返回")
    }

    /// 把答复变成一个素材的结局：查到的存进资源库，没成的记日志。
    fn settle(
        &self,
        provider: &LookupProvider,
        asset_id: &str,
        answer: Answer,
    ) -> MetadataLookupItem {
        let mut item = MetadataLookupItem {
            asset_id: asset_id.to_string(),
            outcome: LookupOutcome::NotFound,
            revision_id: None,
            error: None,
        };
        (item.outcome, item.error) = match answer {
            Answer::Found(candidates) => match (self.store)(asset_id, candidates) {
                Ok(revision_id) => {
                    item.revision_id = revision_id;
                    (LookupOutcome::Found, None)
                }
                Err(error) => (LookupOutcome::Failed, Some(error)),
            },
            Answer::NotFound => (LookupOutcome::NotFound, None),
            Answer::MissingFields => (LookupOutcome::MissingFields, None),
            Answer::Unsupported => (LookupOutcome::Unsupported, None),
            Answer::NetworkFailed(error) => (LookupOutcome::NetworkFailed, Some(error)),
            Answer::Throttled(_) => (
                LookupOutcome::Throttled,
                Some("重试以后服务仍不让查".to_string()),
            ),
            Answer::Failed(error) => (LookupOutcome::Failed, Some(error)),
        };
        if let Some(error) = &item.error {
            crate::app_log!(
                "warn",
                "metadata.lookup",
                "lookupFailed",
                "一个素材没有查成。",
                serde_json::json!({
                    "pluginId": provider.plugin_id,
                    "assetId": asset_id,
                    "outcome": item.outcome,
                    "error": error,
                })
            );
        }
        item
    }
}

/// 存一个素材查到的候选：换掉同一来源的旧候选，写一条能单独撤销的修订。
pub(super) fn store_lookup(
    state: &RepositoryState,
    repo_id: &str,
    asset_id: &str,
    candidates: Vec<serde_json::Value>,
) -> Result<Option<String>, String> {
    let writable = CandidateFields::load(state)?;
    let (repo, mut connection) = open_repository(state, repo_id)?;
    patch_asset(
        state,
        &repo,
        &mut connection,
        asset_id,
        "provider.candidates",
        |current, _| merged_candidates(current, candidates, &writable),
    )
}
