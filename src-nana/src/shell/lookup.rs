//! 联网查信息：用户点了才查，进度能取消，查到的先当候选，采纳了才写。
//!
//! 能查什么由插件清单的 `contributes.provider` 决定，限流、缓存和存结果都在后端
//! （`services/repository/lookup.rs`）；这里只管发起、进度、各素材的结局和采纳。
//! 采纳会动到分组字段时，离不离组的判断和写法跟候选卡片用同一套（`completion/grouping.rs`）。
//! - `lookup/view_model.rs`：详情卡上显示什么；
//! - `lookup/wording.rs`：给用户看的句子，字段名和次数都从清单来。

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::ShellViewModel;
use super::completion::{self, grouping};
use super::files::{BatchMessage, FileContext, FilesMessage, NotePlace};
use super::workspace::WorkspaceEffect;
use crate::backend::services::repository::{
    LookupOutcome, LookupProvider, MetadataLookupRequest, MetadataLookupResponse,
    lookup_provider_serves, lookup_providers,
};

mod view_model;
mod wording;

pub(super) use view_model::{CandidateRow, EntryView, GroupBox, LookupView, ResultView, RunView};

const CANDIDATES_KEY: &str = "providerCandidates";

#[derive(Clone, Debug)]
pub enum LookupMessage {
    /// 查选中的文件。`refresh` 是「再查一次」「重试」，不用缓存里的答复。
    Start {
        plugin_id: String,
        refresh: bool,
    },
    Cancel,
    Finished {
        repo_id: String,
        result: Result<MetadataLookupResponse, String>,
    },
    /// 展开或收起正在看的文件的另外几个结果。
    ToggleOthers,
    /// 采纳正在看的文件的一个结果：`key` 是只采纳这个字段，没有就是全部。
    Adopt {
        plugin_id: String,
        index: usize,
        key: Option<String>,
    },
    /// 撤销上一次写进整组的采纳。
    UndoAdopt,
    /// 这个结果的分组字段写进整组，还是只写正在看的文件。
    SetWhole {
        plugin_id: String,
        index: usize,
        on: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LookupEffect {
    Run(MetadataLookupRequest),
    Cancel,
}

/// 正在查的这一次。同时只有一次。
#[derive(Clone, Debug)]
struct Running {
    plugin_id: String,
    asset_ids: Vec<String>,
    cancelling: bool,
}

/// 一个素材上一次查的结局。查到而且有候选时看候选，不看这里。
#[derive(Clone, Debug, PartialEq)]
struct Settled {
    plugin_id: String,
    outcome: LookupOutcome,
    /// 查到了，但和素材上已有的一样，没有新候选。
    unchanged: bool,
    error: String,
}

/// 一个结果：素材编号、源的插件编号和序号。
type ResultKey = (String, String, usize);

/// 联网查信息的界面状态。候选存在素材的元数据里，这里只留这次运行里各素材的结局。
#[derive(Clone, Debug, Default)]
pub struct LookupState {
    running: Option<Running>,
    /// 结局所属的资源库，换了资源库就不作数。
    repo_id: Option<String>,
    settled: BTreeMap<String, Settled>,
    /// 上一次查的素材，多选时的小结只在选择没变时显示。
    last_batch: Vec<String>,
    /// 展开了另外几个结果的素材。
    expanded: Option<String>,
    /// 分组字段只写正在看的文件的结果。重查或采纳以后从头来。
    alone: BTreeSet<ResultKey>,
    /// 上一次没采纳成的素材和原因。
    refused: Option<(String, String)>,
    effects: Vec<LookupEffect>,
}

impl LookupState {
    /// 取消落空了：按钮恢复可点，可以再取消一次。
    pub(crate) fn note_cancel_missed(&mut self) {
        if let Some(running) = &mut self.running {
            running.cancelling = false;
        }
    }

    pub(crate) fn take_effects(&mut self) -> Vec<LookupEffect> {
        std::mem::take(&mut self.effects)
    }
}

/// 现在选中的、这个源能查的素材。只看一个文件时是正在看的素材，多选时是能编辑的那些。
fn targets(model: &ShellViewModel, provider: &LookupProvider) -> Vec<String> {
    let ctx = FileContext::from_model(model);
    if ctx.trash {
        return Vec::new();
    }
    let manifests = &model.admin.plugins;
    let kind = |metadata: &BTreeMap<String, Value>| {
        metadata
            .get("libraryKind")
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    if model.files.selected.len() > 1 {
        return model
            .files
            .batch_rows(&ctx)
            .into_iter()
            .filter(|row| {
                let extension = row.extension.as_deref().unwrap_or_default();
                lookup_provider_serves(
                    provider,
                    manifests,
                    kind(&row.metadata).as_deref(),
                    extension,
                )
            })
            .filter_map(|row| row.asset_id.clone())
            .collect();
    }
    let Some(asset_id) = model.inspect.current_asset_id() else {
        return Vec::new();
    };
    let metadata = super::inspect_metadata_view::current_card_metadata(model);
    lookup_provider_serves(
        provider,
        manifests,
        kind(&metadata).as_deref(),
        &model.inspect.facts.extension,
    )
    .then(|| asset_id.to_string())
    .into_iter()
    .collect()
}

/// 这个来源的候选是不是由详情卡上的「联网查信息」显示。预览页没有这一块，候选照旧列在补全候选里。
pub(super) fn shows_source(model: &ShellViewModel, source: &str) -> bool {
    !super::files_view::previewing(model)
        && lookup_providers(&model.admin.plugins)
            .iter()
            .any(|provider| provider.label == source && !targets(model, provider).is_empty())
}

pub(super) fn reduce(model: &mut ShellViewModel, message: LookupMessage) {
    match message {
        LookupMessage::Start { plugin_id, refresh } => start(model, &plugin_id, refresh),
        LookupMessage::Cancel => match &mut model.lookup.running {
            Some(running) if !running.cancelling => {
                running.cancelling = true;
                model.lookup.effects.push(LookupEffect::Cancel);
            }
            _ => eprintln!("Nana 没有可以取消的联网查询"),
        },
        LookupMessage::Finished { repo_id, result } => finish(model, repo_id, result),
        LookupMessage::ToggleOthers => {
            let current = model.inspect.current_asset_id().map(str::to_string);
            let open = model.lookup.expanded.is_some() && model.lookup.expanded == current;
            model.lookup.expanded = current.filter(|_| !open);
        }
        LookupMessage::Adopt {
            plugin_id,
            index,
            key,
        } => adopt(model, &plugin_id, index, key),
        LookupMessage::UndoAdopt => {
            model.lookup.refused = None;
            let undo = FilesMessage::Batch(BatchMessage::Undo);
            let next = super::files::reduce(model, undo);
            debug_assert!(next.is_none(), "撤销没有后续消息");
        }
        LookupMessage::SetWhole {
            plugin_id,
            index,
            on,
        } => {
            let Some(asset_id) = model.inspect.current_asset_id().map(str::to_string) else {
                eprintln!("Nana 没有正在看的素材，不记写进整组的选择");
                return;
            };
            let key = (asset_id, plugin_id, index);
            if on {
                model.lookup.alone.remove(&key);
            } else {
                model.lookup.alone.insert(key);
            }
        }
    }
}

/// 发起一次查询。已经有一次在查时不再发。
fn start(model: &mut ShellViewModel, plugin_id: &str, refresh: bool) {
    if model.lookup.running.is_some() {
        eprintln!("Nana 联网查询还没结束，不再发起");
        return;
    }
    let Some(repo_id) = FileContext::from_model(model).repo_id else {
        eprintln!("Nana 没有活动资源库，不能联网查询");
        return;
    };
    let asset_ids = lookup_providers(&model.admin.plugins)
        .iter()
        .find(|provider| provider.plugin_id == plugin_id)
        .map(|provider| targets(model, provider))
        .unwrap_or_default();
    if asset_ids.is_empty() {
        eprintln!("Nana 没有 {plugin_id} 能查的文件");
        return;
    }
    // 查到的候选会给这些素材添一次修订，之前写进整组的就撤不全了。
    for asset_id in &asset_ids {
        model.files.retire_fields(asset_id);
    }
    let state = &mut model.lookup;
    if state.repo_id.as_deref() != Some(repo_id.as_str()) {
        state.settled.clear();
        state.repo_id = Some(repo_id.clone());
    }
    for asset_id in &asset_ids {
        state.settled.remove(asset_id);
    }
    state.last_batch.clear();
    state.expanded = None;
    state.alone.clear();
    state.refused = None;
    state.running = Some(Running {
        plugin_id: plugin_id.to_string(),
        asset_ids: asset_ids.clone(),
        cancelling: false,
    });
    state.effects.push(LookupEffect::Run(MetadataLookupRequest {
        repo_id,
        plugin_id: plugin_id.to_string(),
        asset_ids,
        refresh,
    }));
}

/// 查完：记下各素材的结局，有候选写进去时重读目录、摘要和正在看的素材，和批量编辑一样。
/// 整次没跑成时，要查的素材都按同一个原因算没查成。
fn finish(
    model: &mut ShellViewModel,
    repo_id: String,
    result: Result<MetadataLookupResponse, String>,
) {
    let Some(running) = model.lookup.running.take() else {
        eprintln!("Nana 联网查询的结果回来时没有在查：{repo_id}");
        return;
    };
    let ctx = FileContext::from_model(model);
    if ctx.repo_id.as_deref() != Some(repo_id.as_str()) {
        eprintln!("Nana 联网查询的结果回来时已经换了资源库：{repo_id}");
        return;
    }
    let settle = |outcome, unchanged, error: String| Settled {
        plugin_id: running.plugin_id.clone(),
        outcome,
        unchanged,
        error,
    };
    let mut changed = Vec::new();
    match result {
        Ok(response) => {
            for item in response.items {
                let found = item.outcome == LookupOutcome::Found;
                if item.revision_id.is_some() {
                    changed.push(item.asset_id.clone());
                }
                let entry = settle(
                    item.outcome,
                    found && item.revision_id.is_none(),
                    item.error.unwrap_or_default(),
                );
                model.lookup.settled.insert(item.asset_id, entry);
            }
        }
        Err(error) => {
            eprintln!("Nana 联网查询失败：{error}");
            for asset_id in &running.asset_ids {
                let entry = settle(LookupOutcome::Failed, false, error.clone());
                model.lookup.settled.insert(asset_id.clone(), entry);
            }
        }
    }
    model.lookup.last_batch = running.asset_ids;
    if changed.is_empty() {
        return;
    }
    if !ctx.smart_folder && !ctx.category_virtual {
        let path = model.files.current_path.clone();
        model.files.request_browse(&ctx, &path);
    } else {
        model.files.note_rows_stale();
    }
    let current = model.inspect.current_asset_id().map(str::to_string);
    if let Some(asset_id) = current.filter(|current| changed.contains(current)) {
        model.inspect.queue_refresh_asset(repo_id.clone(), asset_id);
    }
    model
        .workspace
        .effects
        .push(WorkspaceEffect::LoadSnapshotSilent { repo_id });
}

/// 采纳一个结果。会动到分组字段时照用户的选择写进整组或只写这个文件。写的就是卡片上列着的字段；这个结果再没有新东西时，同一来源的几个候选一起拿掉：
/// 它们说的是同一首歌的不同版本，用了一个，其余的就没有用了。
fn adopt(model: &mut ShellViewModel, plugin_id: &str, index: usize, key: Option<String>) {
    let Some(asset_id) = model.inspect.current_asset_id().map(str::to_string) else {
        eprintln!("Nana 没有正在看的素材，不能采纳");
        return;
    };
    if view_model::locked(model) {
        eprintln!("Nana 当前文件不能采纳联网查到的信息：{asset_id}");
        return;
    }
    let Some(provider) = lookup_providers(&model.admin.plugins)
        .into_iter()
        .find(|provider| provider.plugin_id == plugin_id)
    else {
        eprintln!("Nana 联网源已经不在：{plugin_id}");
        return;
    };
    let metadata = completion::metadata(model);
    let mut left = match view_model::source_candidates(model, &metadata, &provider.label)
        .into_iter()
        .nth(index)
    {
        Some(candidate) => candidate.fields,
        None => {
            eprintln!("Nana 联网查到的结果下标不存在：{index}");
            return;
        }
    };
    let mut patch = BTreeMap::new();
    match key {
        Some(key) => patch.extend(left.remove_entry(&key)),
        None => patch.append(&mut left),
    }
    if patch.is_empty() {
        eprintln!("Nana 联网查到的结果没有要采纳的字段：{asset_id}");
        return;
    }
    // 候选列表和字段在同一次修订里改，撤销时一起回来。
    let used_up = left.is_empty();
    if used_up {
        let kept = metadata
            .get(CANDIDATES_KEY)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|candidate| {
                candidate.get("source").and_then(Value::as_str) != Some(provider.label.as_str())
            })
            .cloned()
            .collect::<Vec<_>>();
        patch.insert(CANDIDATES_KEY.to_string(), kept.into());
    }
    let result_key = (asset_id.clone(), plugin_id.to_string(), index);
    let whole = !model.lookup.alone.contains(&result_key);
    let grouping = grouping::Grouping::new(model, &metadata);
    let moves = !grouping.moving(&patch).is_empty();
    let plan = grouping.plan(patch, whole);
    match grouping::write(model, &asset_id, plan, NotePlace::Lookup) {
        Ok(()) => {
            model.lookup.refused = None;
            // 选择用过了才从头来；采纳别的字段不动它。
            if moves || used_up {
                model.lookup.alone.remove(&result_key);
            }
            if used_up {
                model.lookup.settled.remove(&asset_id);
                model.lookup.expanded = None;
            }
        }
        Err(error) => model.lookup.refused = Some((asset_id, error)),
    }
}

#[cfg(test)]
mod tests;
