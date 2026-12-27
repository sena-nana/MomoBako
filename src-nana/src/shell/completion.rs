//! 补全：给正在看的文件找元数据候选，看过再写进去。
//!
//! 候选来自三处：来源插件按编号联网查、解析器读本地文件、用户导入的 JSON，都存在素材的 `providerCandidates`。
//! 来源由插件声明管哪种库类型（`completion/sources.rs`），宿主不认识具体的网站和编号。
//! 候选读已经存下的元数据，不跟编辑器里还没保存的草稿；写入都经 `InspectState::apply_metadata_patch`，
//! 文件换了就不写，候选不会串到别的文件上。
//! - `completion/candidate.rs`：一条候选怎么读、能写哪些字段；
//! - `completion/card.rs`：一条候选补什么、换什么、要不要写进整组；
//! - `completion/grouping.rs`：写分组字段会不会离组、怎么写进整组，「联网查信息」也用；
//! - `completion/cover.rs`：把候选或文件自己的封面地址下载成缩略图；
//! - `completion/view.rs`、`completion/card_view.rs`：界面，候选卡片单独一份。

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::admin::{AdminEffect, PluginCallOrigin};
use super::files::{EnsuredThumbnail, FileContext, FileRow, NotePlace};
use super::inspect::support::display_value;
use super::{ShellMessage, ShellViewModel};

mod candidate;
mod card;
mod card_view;
mod cover;
pub(super) mod grouping;
mod inline;
mod sources;
mod view;

use candidate::Candidate;
use card::{CandidateCard, CardPick, Cards, Change, Choices};
use cover::CoverButton;
use sources::Source;

pub(super) use card_view::{choice_box, tick};
pub(super) use inline::{FieldOffer, FieldOffers};
pub(super) use view::{CompletionSignals, completion_found, completion_section, completion_tools};

const CANDIDATES_KEY: &str = "providerCandidates";

/// 补全的界面状态。候选写进素材元数据，这里不存仓库数据。
#[derive(Clone, Debug, Default)]
pub struct CompletionState {
    form: Form,
    /// 每种库类型上次选的来源，不跟着文件换；没选过时用第一个。
    chosen: BTreeMap<String, String>,
    /// 正在查的素材：（仓库，素材编号）。
    lookups: BTreeSet<(String, String)>,
    cover: cover::CoverSave,
}

/// 编号、导入框和就近显示的错误，属于 `file` 这条路径：换了文件从头开始，上一个文件填的编号不会拿去查别的文件。
/// 认路径而不认素材编号：详情读回前后路径不变，正在输入的字留着。
#[derive(Clone, Debug, Default)]
struct Form {
    file: Option<String>,
    import_open: bool,
    import_draft: String,
    id: String,
    error: String,
    /// 候选卡片上的勾选。
    choices: Choices,
}

#[derive(Clone, Debug)]
pub enum CompletionMessage {
    SetSource(String),
    SetId(String),
    Lookup,
    /// 来源插件答复了：发起时的仓库和素材，以及插件交回的结果。
    LookupFinished {
        repo_id: String,
        asset_id: String,
        result: Result<Value, String>,
    },
    ToggleImport,
    SetImportDraft(String),
    Import,
    /// 勾选或取消「替换」这个字段。
    SetReplace {
        index: usize,
        key: String,
        on: bool,
    },
    /// 分组字段写进整组，还是只写当前文件。
    SetWhole {
        index: usize,
        on: bool,
    },
    /// 写入第几条候选，序号按存着的列表。
    Apply(usize),
    /// 只写第几条候选的这一个字段。
    ApplyField {
        index: usize,
        key: String,
    },
    /// 把这个 http(s) 地址存成封面。
    SaveCover(String),
    CoverSaved {
        repo_id: String,
        path: String,
        result: Result<EnsuredThumbnail, String>,
    },
}

pub(crate) fn completion_message(message: CompletionMessage) -> ShellMessage {
    ShellMessage::Completion(message)
}

/// 「补全」这一块要显示的东西。
#[derive(Clone, Debug, Default, PartialEq)]
struct CompletionView {
    shown: bool,
    /// 能按编号查的来源：插件编号和名字。
    sources: Vec<(String, String)>,
    source: String,
    /// 空着的编号输入框里写什么。
    example: String,
    id: String,
    looking_up: bool,
    /// 有启用的解析器认得这个扩展名：给「读取文件信息」。
    can_read: bool,
    /// 上一次给这个文件读取的结果。
    read_note: String,
    /// 上一次写进整组的改动还能撤销。
    can_undo: bool,
    /// 不能写入：没读完、虚拟条目、正在保存或有没处理的冲突。
    locked: bool,
    import_open: bool,
    import_draft: String,
    error: String,
    /// 文件自己记着的封面地址。
    cover: Option<CoverButton>,
    /// 现在不能保存封面，或已经有一张在保存。
    cover_locked: bool,
    candidates: Vec<CandidateCard>,
    /// 候选写在字段旁边，不列卡片（视频页，见 `completion/inline.rs`）。
    offers: Option<FieldOffers>,
    /// 各张卡片现在的勾选，键是候选的序号。
    picks: BTreeMap<usize, CardPick>,
}

impl CompletionView {
    /// 没有候选、也没有办法得到候选的文件只剩上一次的说明，没有说明时整块不占位。
    fn project(model: &ShellViewModel) -> Self {
        let metadata = metadata(model);
        let sources = current_sources(model);
        let can_read = model.files.can_read_current(model);
        let state = &model.completion;
        let form = state.form_for(model.inspect.open_path());
        let reader = Cards::new(model, &metadata);
        let cards = reader.project(&sources, &form.choices);
        let cover = cover::offer(model, &metadata);
        let asset = model.inspect.current_asset_id();
        // 从「联网查信息」写的，结果写在那一块；预览页没有那一块，照旧写在这里。
        let noted = asset.filter(|_| {
            model.files.note_place() == NotePlace::Completion
                || super::files_view::previewing(model)
        });
        let read_note = noted
            .map(|asset| model.files.read_note(asset).to_string())
            .unwrap_or_default();
        let can_undo = noted.is_some_and(|asset| model.files.can_undo_fields(asset));
        let locked = editable_asset(model).is_none();
        if sources.is_empty() && !can_read && cards.is_empty() && cover.is_none() {
            // 没有可补的，从组里拿出来的说明和撤销仍写在这里。
            return Self {
                read_note,
                can_undo,
                locked,
                ..Self::default()
            };
        }
        let (listed, picks): (Vec<_>, Vec<_>) = cards.into_iter().unzip();
        let offers = inline::offers(model, &reader, &listed, &sources);
        let picks = listed
            .iter()
            .zip(picks)
            .map(|(card, pick)| (card.index, pick))
            .collect();
        let source = chosen(model, &sources);
        Self {
            shown: true,
            source: source
                .map(|source| source.plugin_id.clone())
                .unwrap_or_default(),
            example: source
                .map(|source| source.example.clone())
                .unwrap_or_default(),
            id: source
                .map(|source| wanted_id(&form, source, &metadata))
                .unwrap_or_default(),
            sources: sources
                .iter()
                .map(|source| (source.plugin_id.clone(), source.label.clone()))
                .collect(),
            looking_up: model
                .inspect
                .current_repo_id()
                .zip(asset)
                .is_some_and(|(repo, asset)| {
                    let key = (repo.to_string(), asset.to_string());
                    state.lookups.contains(&key)
                }),
            can_read,
            read_note,
            can_undo,
            locked,
            import_open: form.import_open,
            import_draft: form.import_draft,
            error: form.error,
            cover,
            cover_locked: cover::busy(model) || !cover::editable_for_button(model),
            candidates: listed,
            offers,
            picks,
        }
    }
}

/// 正在看的文件有候选会动到分组字段：写之前要知道同组有哪些文件。
pub(super) fn needs_group(model: &ShellViewModel) -> bool {
    // 每次归约都会问：先看类型会不会成组，多数文件到这里就停，不去合元数据。
    model.inspect.current_asset_id().is_some() && grouping::groups(model) && {
        let metadata = metadata(model);
        !candidate::stored(&metadata).is_empty() && Cards::new(model, &metadata).touches_group()
    }
}

/// 候选读的元数据：列表或播放集条目上的，盖上已经读回的素材详情。不跟未保存的草稿。
/// 列表上有这一条时，编号对不上的详情不用。
pub(super) fn metadata(model: &ShellViewModel) -> BTreeMap<String, Value> {
    let mut metadata = super::inspect_metadata_view::current_card_metadata(model);
    let asset_id = listed_row(model)
        .and_then(|row| row.asset_id)
        .or_else(|| model.inspect.current_asset_id().map(str::to_string));
    if let Some(detail) = model.files.detail_metadata(asset_id.as_deref()) {
        metadata.extend(detail.clone());
    }
    metadata
}

/// 当前列表里的这一条。
fn listed_row(model: &ShellViewModel) -> Option<FileRow> {
    let path = model.inspect.open_path()?;
    let context = FileContext::from_model(model);
    let mut rows = model.files.listed_rows(&context).into_iter();
    rows.find(|row| row.path == path).cloned()
}

/// 正在看的素材的主类型：读回的详情优先，还没读回时用列表行上的。
pub(super) fn current_kind(model: &ShellViewModel) -> Option<String> {
    if let Some(kind) = model.inspect.current_asset_kind() {
        return Some(kind.to_string());
    }
    listed_row(model)?.asset_kind
}

fn current_sources(model: &ShellViewModel) -> Vec<Source> {
    sources::sources(&model.admin.plugins, current_kind(model).as_deref())
}

/// 这种素材上次选的来源；没选过，或者它已经停用，用第一个。
fn chosen<'a>(model: &ShellViewModel, sources: &'a [Source]) -> Option<&'a Source> {
    let kind = current_kind(model)?;
    let picked = model.completion.chosen.get(&kind);
    sources
        .iter()
        .find(|source| Some(&source.plugin_id) == picked)
        .or_else(|| sources.first())
}

/// 要查的编号：手填的优先，没填时用文件上已有的。
fn wanted_id(form: &Form, source: &Source, metadata: &BTreeMap<String, Value>) -> String {
    if !form.id.is_empty() {
        return form.id.clone();
    }
    source
        .id_fields
        .iter()
        .filter_map(|key| metadata.get(key))
        .map(|value| display_value(value).trim().to_string())
        .find(|text| !text.is_empty())
        .unwrap_or_default()
}

/// 正在看的素材，前提是候选能写：读完了、不是虚拟条目、没在保存或批量编辑、没有没处理的冲突。
fn editable_asset(model: &ShellViewModel) -> Option<(String, String)> {
    let inspect = &model.inspect;
    if !inspect.can_edit() || !inspect.conflict.is_empty() || model.files.batch_busy() {
        return None;
    }
    Some((
        inspect.current_repo_id()?.to_string(),
        inspect.current_asset_id()?.to_string(),
    ))
}

impl CompletionState {
    /// 属于这条路径的表单；手上的属于别的文件时是空的。
    fn form_for(&self, file: Option<&str>) -> Form {
        if self.form.file.as_deref() == file {
            self.form.clone()
        } else {
            Form {
                file: file.map(str::to_string),
                ..Form::default()
            }
        }
    }
}

fn form_mut(model: &mut ShellViewModel) -> &mut Form {
    let file = model.inspect.open_path();
    if model.completion.form.file.as_deref() != file {
        model.completion.form = model.completion.form_for(file);
    }
    &mut model.completion.form
}

pub(super) fn reduce(model: &mut ShellViewModel, message: CompletionMessage) {
    match message {
        CompletionMessage::SetSource(plugin_id) => {
            if let Some(kind) = current_kind(model) {
                model.completion.chosen.insert(kind, plugin_id);
            }
        }
        CompletionMessage::SetId(value) => form_mut(model).id = value,
        CompletionMessage::Lookup => lookup(model),
        CompletionMessage::LookupFinished {
            repo_id,
            asset_id,
            result,
        } => finish_lookup(model, repo_id, asset_id, result),
        CompletionMessage::ToggleImport => {
            let form = form_mut(model);
            form.import_open = !form.import_open;
            form.error.clear();
        }
        CompletionMessage::SetImportDraft(value) => form_mut(model).import_draft = value,
        CompletionMessage::Import => import(model),
        CompletionMessage::SetReplace { index, key, on } => {
            choose(model, index, Change::Replace(key, on));
        }
        CompletionMessage::SetWhole { index, on } => choose(model, index, Change::Whole(on)),
        CompletionMessage::Apply(index) => apply(model, index, None),
        CompletionMessage::ApplyField { index, key } => apply(model, index, Some(&key)),
        CompletionMessage::SaveCover(url) => cover::begin(model, url),
        CompletionMessage::CoverSaved {
            repo_id,
            path,
            result,
        } => cover::finish(model, repo_id, path, result),
    }
}

/// 「查找」：调来源插件，载荷 `{ id }`，不带仓库（候选插件不是仓库的来源插件）。同一个素材已经在查时不再发。
fn lookup(model: &mut ShellViewModel) {
    let Some((repo_id, asset_id)) = editable_asset(model) else {
        eprintln!("Nana 当前文件不能查找候选");
        return;
    };
    let sources = current_sources(model);
    let Some(source) = chosen(model, &sources).cloned() else {
        eprintln!("Nana 没有管这种素材的来源：{asset_id}");
        return;
    };
    let form = model.completion.form_for(model.inspect.open_path());
    let id = wanted_id(&form, &source, &metadata(model))
        .trim()
        .to_string();
    if id.is_empty() {
        form_mut(model).error = if source.example.is_empty() {
            "先填编号".into()
        } else {
            format!("先填编号，例如 {}", source.example)
        };
        return;
    }
    let key = (repo_id.clone(), asset_id.clone());
    if !model.completion.lookups.insert(key) {
        eprintln!("Nana 这个文件的候选还在查：{asset_id}");
        return;
    }
    form_mut(model).error.clear();
    model.admin.push_effect(AdminEffect::CallPlugin {
        plugin_id: source.plugin_id,
        method: source.action,
        payload: serde_json::json!({ "id": id }),
        repository_id: None,
        origin: PluginCallOrigin::Completion { repo_id, asset_id },
    });
}

/// 答复回来时还是正在看的那个素材，就把候选存进去；换了文件就丢掉。没查成时把原因写在编号下面。
fn finish_lookup(
    model: &mut ShellViewModel,
    repo_id: String,
    asset_id: String,
    result: Result<Value, String>,
) {
    let current = model.inspect.current_asset_id() == Some(asset_id.as_str())
        && model.inspect.current_repo_id() == Some(repo_id.as_str());
    model
        .completion
        .lookups
        .remove(&(repo_id, asset_id.clone()));
    if !current {
        eprintln!("Nana 候选回来时已经换了文件，不写入：{asset_id}");
        return;
    }
    let outcome = result
        .map_err(|error| format!("没查成：{error}"))
        .and_then(|payload| Candidate::looked_up(&payload))
        .and_then(|candidate| {
            // 同一来源再查一次，换掉上一次的。
            let mut stored = candidate::stored(&metadata(model));
            stored.retain(|kept| {
                Candidate::read(kept).is_none_or(|kept| kept.source != candidate.source)
            });
            store(model, &asset_id, stored, candidate)
        });
    if let Err(error) = &outcome {
        eprintln!("Nana 查到的候选没有写入：{error}");
    }
    form_mut(model).error = outcome.err().unwrap_or_default();
}

/// 导入框里的 JSON 加在已有的候选后面，成功后收起导入框。
fn import(model: &mut ShellViewModel) {
    let Some((repo_id, asset_id)) = editable_asset(model) else {
        eprintln!("Nana 当前文件不能导入候选");
        return;
    };
    // 查到的结果会接在读回的那份候选后面整份写回，两边同时存会丢掉一边。
    if model
        .completion
        .lookups
        .iter()
        .any(|(_, looking)| *looking == asset_id)
    {
        form_mut(model).error = "正在查找，查完再导入".into();
        return;
    }
    let draft = form_mut(model).import_draft.clone();
    let outcome = Candidate::imported(&draft).and_then(|candidate| {
        let stored = candidate::stored(&metadata(model));
        let fields = candidate.fields.clone();
        store(model, &asset_id, stored, candidate)?;
        let cover = &mut model.completion.cover;
        cover.note_pasted(&repo_id, &asset_id, &fields);
        Ok(())
    });
    let form = form_mut(model);
    match outcome {
        Ok(()) => {
            form.import_draft.clear();
            form.import_open = false;
            form.error.clear();
        }
        Err(error) => {
            eprintln!("Nana 导入候选失败：{error}");
            form.error = error;
        }
    }
}

/// 把候选接在 `list` 后面存进素材。
fn store(
    model: &mut ShellViewModel,
    asset_id: &str,
    mut list: Vec<Value>,
    candidate: Candidate,
) -> Result<(), String> {
    list.push(candidate.to_value());
    let patch = BTreeMap::from([(CANDIDATES_KEY.to_string(), Value::Array(list))]);
    model.inspect.apply_metadata_patch(asset_id, patch)
}

/// 改一处勾选。
fn choose(model: &mut ShellViewModel, index: usize, change: Change) {
    let metadata = metadata(model);
    let form = model.completion.form_for(model.inspect.open_path());
    let mut choices = form.choices;
    match Cards::new(model, &metadata).change(&mut choices, index, change) {
        Ok(()) => form_mut(model).choices = choices,
        Err(error) => eprintln!("Nana 没有记下候选的勾选：{error}"),
    }
}

/// 「写入 N 项」：空着的补上，勾了的替换，按原始 JSON 类型写。写进整组时走批量编辑，能一起撤销。
/// 给了 `field` 时只写这一个字段。
fn apply(model: &mut ShellViewModel, index: usize, field: Option<&str>) {
    let Some((_, asset_id)) = editable_asset(model) else {
        eprintln!("Nana 当前文件不能写入候选");
        return;
    };
    let metadata = metadata(model);
    let form = model.completion.form_for(model.inspect.open_path());
    let cards = Cards::new(model, &metadata);
    let plan = match field {
        Some(key) => cards.plan_field(index, key),
        None => cards.plan(&form.choices, index),
    };
    let outcome = grouping::write(model, &asset_id, plan, NotePlace::Completion);
    let form = form_mut(model);
    if outcome.is_ok() {
        form.choices.remove(&index);
    }
    form.error = outcome.err().unwrap_or_default();
}

#[cfg(test)]
mod tests;
