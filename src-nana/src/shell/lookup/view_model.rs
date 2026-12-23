//! 详情卡上「联网查信息」这一块显示什么：还没查、正在查、查到了，或者没查成。

use std::collections::{BTreeMap, HashSet};

use serde_json::Value;

use super::super::ShellViewModel;
use super::super::field_labels::{field_label, field_text, present_value};
use super::{CANDIDATES_KEY, Settled, targets, wording};
use crate::backend::services::mutsuki_runner::PROTOCOL_METADATA_LOOKUP;
use crate::backend::services::repository::{
    LookupOutcome, LookupProvider, lookup_providers, writable_candidate_fields,
};

/// 整块的投影。`run` 有值时只显示进度。
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct LookupView {
    pub run: Option<RunView>,
    /// 每个能查的源一条，查到的结果排在自己那一条下面。
    pub entries: Vec<EntryView>,
    /// 不能采纳：没读完、虚拟条目、正在保存或有没处理的冲突。
    pub locked: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct RunView {
    pub text: String,
    /// 0 到 100；没有时画不确定的进度。
    pub percent: Option<f32>,
    pub note: String,
    pub cancelling: bool,
}

/// 一个源：说明句子和按钮，或者查到的结果。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::shell) struct EntryView {
    pub plugin_id: String,
    /// 上一次没查成或多选时的小结，写在按钮上面。
    pub message: String,
    pub button: String,
    /// 第一次查带搜索图标；重查不带，也不用缓存。
    pub refresh: bool,
    /// 按钮下面的说明。
    pub notice: String,
    pub results: Vec<ResultView>,
    pub expanded: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::shell) struct ResultView {
    pub title: String,
    pub rows: Vec<CandidateRow>,
}

/// 一个能采纳的字段。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::shell) struct CandidateRow {
    pub key: String,
    pub label: String,
    pub value: String,
    /// 采纳会换掉的现有值，空着时是空串。
    pub current: String,
}

/// 一个候选里和素材现在不一样、能写的字段。
pub(super) struct SourceCandidate {
    pub confidence: Option<f64>,
    pub fields: BTreeMap<String, Value>,
}

/// 正在看的文件不能写元数据。
pub(super) fn locked(model: &ShellViewModel) -> bool {
    !model.inspect.can_edit() || !model.inspect.conflict.is_empty()
}

/// 这个来源还有新东西可给的候选，照存着的先后（匹配度高的在前）。
pub(super) fn source_candidates(
    model: &ShellViewModel,
    metadata: &BTreeMap<String, Value>,
    source: &str,
) -> Vec<SourceCandidate> {
    let stored = metadata.get(CANDIDATES_KEY).and_then(Value::as_array);
    stored
        .into_iter()
        .flatten()
        .filter(|candidate| candidate.get("source").and_then(Value::as_str) == Some(source))
        .filter_map(|candidate| {
            let fields = candidate.get("fields")?.as_object()?;
            let writable =
                writable_candidate_fields(&model.admin.plugins, fields.keys().map(String::as_str));
            let fields = fields
                .iter()
                .filter(|(key, value)| {
                    writable.contains(key.as_str())
                        && present_value(value)
                        && metadata.get(*key) != Some(*value)
                })
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect::<BTreeMap<_, _>>();
            (!fields.is_empty()).then(|| SourceCandidate {
                confidence: candidate.get("confidence").and_then(Value::as_f64),
                fields,
            })
        })
        .collect()
}

impl LookupView {
    pub(in crate::shell) fn project(model: &ShellViewModel) -> Self {
        if super::super::files_view::previewing(model) {
            return Self::default();
        }
        let providers = lookup_providers(&model.admin.plugins)
            .into_iter()
            .map(|provider| (targets(model, &provider), provider))
            .filter(|(targets, _)| !targets.is_empty())
            .collect::<Vec<_>>();
        if providers.is_empty() {
            return Self::default();
        }
        if let Some(run) = run_view(model) {
            return Self {
                run: Some(run),
                ..Self::default()
            };
        }
        let single = model.files.selected.len() <= 1;
        let metadata = single
            .then(|| super::super::inspect_metadata_view::current_card_metadata(model))
            .unwrap_or_default();
        Self {
            run: None,
            entries: providers
                .iter()
                .map(|(targets, provider)| match targets.as_slice() {
                    [asset_id] if single => single_entry(model, &metadata, provider, asset_id),
                    _ => batch_entry(model, provider, targets),
                })
                .collect(),
            locked: locked(model),
        }
    }
}

/// 进度：句子和比例由后端边查边报，还没报到时先写在查谁。
fn run_view(model: &ShellViewModel) -> Option<RunView> {
    let running = model.lookup.running.as_ref()?;
    let provider = lookup_providers(&model.admin.plugins)
        .into_iter()
        .find(|provider| provider.plugin_id == running.plugin_id);
    let task = model
        .task_progress
        .iter()
        .find(|task| task.protocol_id == PROTOCOL_METADATA_LOOKUP);
    let name = provider
        .as_ref()
        .map_or(running.plugin_id.as_str(), |provider| &provider.label);
    let text = if running.cancelling {
        "正在取消".to_string()
    } else {
        task.and_then(|task| task.label.clone())
            .unwrap_or_else(|| format!("正在查 {name}"))
    };
    Some(RunView {
        text,
        percent: task.and_then(|task| task.percent),
        note: provider.as_ref().map(wording::pace).unwrap_or_default(),
        cancelling: running.cancelling,
    })
}

fn idle_entry(provider: &LookupProvider) -> EntryView {
    EntryView {
        plugin_id: provider.plugin_id.clone(),
        message: String::new(),
        button: format!("在 {} 查信息", provider.label),
        refresh: false,
        notice: wording::notice(provider),
        results: Vec::new(),
        expanded: false,
    }
}

/// 单个文件：没查成的写原因和重试，查到的列候选，别的是第一次查的样子。
fn single_entry(
    model: &ShellViewModel,
    metadata: &BTreeMap<String, Value>,
    provider: &LookupProvider,
    asset_id: &str,
) -> EntryView {
    let mut entry = idle_entry(provider);
    let candidates = source_candidates(model, metadata, &provider.label);
    let settled = model
        .lookup
        .settled
        .get(asset_id)
        .filter(|settled| settled.plugin_id == provider.plugin_id)
        .filter(|_| current_repo(model));
    let failure = settled.and_then(|settled| failure(provider, settled, candidates.is_empty()));
    if let Some((message, button)) = failure {
        entry.message = message;
        entry.button = button.to_string();
        entry.refresh = true;
        entry.notice.clear();
    }
    if candidates.is_empty() {
        return entry;
    }
    if entry.message.is_empty() {
        entry.button = "再查一次".into();
        entry.refresh = true;
        entry.notice.clear();
    }
    let order = field_order(model, provider);
    entry.expanded = model.lookup.expanded.as_deref() == Some(asset_id);
    entry.results = candidates
        .into_iter()
        .enumerate()
        .map(|(index, candidate)| {
            let matched = wording::matched(candidate.confidence);
            ResultView {
                title: match (index, matched.is_empty()) {
                    (0, true) => provider.label.clone(),
                    (0, false) => format!("{} · {matched}", provider.label),
                    (_, true) => format!("结果 {}", index + 1),
                    (_, false) => matched,
                },
                rows: rows(model, metadata, candidate.fields, &order),
            }
        })
        .collect();
    entry
}

/// 没查成的句子和按钮；查到了而且有候选时没有。
fn failure(
    provider: &LookupProvider,
    settled: &Settled,
    empty: bool,
) -> Option<(String, &'static str)> {
    const AGAIN: &str = "再查一次";
    const RETRY: &str = "重试";
    Some(match settled.outcome {
        LookupOutcome::Found if settled.unchanged && empty => {
            ("查到的信息和现在的一样。".into(), AGAIN)
        }
        LookupOutcome::Found | LookupOutcome::Unsupported => return None,
        LookupOutcome::NotFound => (wording::not_found(provider), AGAIN),
        LookupOutcome::MissingFields => (wording::missing(provider), AGAIN),
        LookupOutcome::NetworkFailed => (wording::unreachable(provider), RETRY),
        LookupOutcome::Throttled => (wording::throttled(provider), RETRY),
        LookupOutcome::Failed => (format!("没有查成：{}", settled.error), RETRY),
    })
}

/// 多选：入口照旧，刚查完这一批时上面写小结。候选用批量编辑里的「采纳到空字段」。
fn batch_entry(model: &ShellViewModel, provider: &LookupProvider, targets: &[String]) -> EntryView {
    let mut entry = idle_entry(provider);
    let chosen = targets.iter().collect::<HashSet<_>>();
    let last = model.lookup.last_batch.iter().collect::<HashSet<_>>();
    if chosen != last || !current_repo(model) {
        return entry;
    }
    let mut counts = [0_usize; 5];
    for asset_id in targets {
        let slot = match model.lookup.settled.get(asset_id) {
            Some(settled) if settled.plugin_id != provider.plugin_id => return entry,
            Some(settled) => match settled.outcome {
                LookupOutcome::Found => 0,
                LookupOutcome::NotFound => 1,
                LookupOutcome::MissingFields => 2,
                _ => 3,
            },
            None => 4,
        };
        counts[slot] += 1;
    }
    entry.message = [
        "查到 {} 个",
        "没找到 {} 个",
        "缺信息不能查 {} 个",
        "没查成 {} 个",
        "没查 {} 个",
    ]
    .iter()
    .zip(counts)
    .filter(|(_, count)| *count > 0)
    .map(|(text, count)| text.replace("{}", &count.to_string()))
    .collect::<Vec<_>>()
    .join("，")
        + "。";
    let failed = targets
        .iter()
        .filter_map(|asset_id| model.lookup.settled.get(asset_id))
        .find(|settled| {
            matches!(
                settled.outcome,
                LookupOutcome::NetworkFailed | LookupOutcome::Throttled | LookupOutcome::Failed
            )
        })
        .and_then(|settled| failure(provider, settled, true));
    if let Some((reason, _)) = failed {
        entry.message.push_str(&reason);
    } else if counts[0] > 0 {
        entry
            .message
            .push_str("在下面「文件里的信息」采纳到空字段，或逐个打开看。");
    }
    entry
}

fn current_repo(model: &ShellViewModel) -> bool {
    model.lookup.repo_id == super::super::files::FileContext::from_model(model).repo_id
}

/// 源所管的库类型声明的字段先后。候选的字段照这个顺序排，没声明的排在最后。
fn field_order(model: &ShellViewModel, provider: &LookupProvider) -> Vec<String> {
    model
        .admin
        .plugins
        .iter()
        .filter_map(|plugin| plugin.contributes.get("libraryKind"))
        .filter(|kind| {
            kind.get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| provider.library_kinds.iter().any(|item| item == id))
        })
        .filter_map(|kind| kind.get("fields")?.as_array())
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

fn rows(
    model: &ShellViewModel,
    metadata: &BTreeMap<String, Value>,
    fields: BTreeMap<String, Value>,
    order: &[String],
) -> Vec<CandidateRow> {
    let path = model.inspect.target_path.as_deref().unwrap_or_default();
    let filename = path.rsplit('/').next().unwrap_or_default();
    let stem = filename.rsplit_once('.').map_or(filename, |(stem, _)| stem);
    let mut rows = fields
        .iter()
        .map(|(key, value)| {
            let current = metadata
                .get(key)
                .map(|value| field_text(key, value))
                // 导入时种下的标题就是文件名，不算用户写过的。
                .filter(|text| key != "title" || (text != filename && text != stem))
                .unwrap_or_default();
            CandidateRow {
                key: key.clone(),
                label: field_label(key).to_string(),
                value: field_text(key, value),
                current,
            }
        })
        .collect::<Vec<_>>();
    rows.sort_by_key(|row| {
        order
            .iter()
            .position(|key| *key == row.key)
            .unwrap_or(order.len())
    });
    rows
}
