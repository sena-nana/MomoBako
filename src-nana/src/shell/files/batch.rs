//! 多选时的批量编辑：给选中的文件加减标签、设评分，并能整批撤销（`shell/operations.rs`）。
//!
//! 只作用于有素材 id 的本地文件；文件夹和在线条目跳过。服务逐个写入并报告结果，成功的行当场换上新值，
//! 不重读目录，选择和滚动位置不动。结果和「撤销」只跟着发起时的那份选择，换了选择就不再显示。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use serde_json::Value;

use crate::backend::services::repository::{
    LinkChange, OperationAction, OperationOutcome, PluginManifest,
};

use super::super::ShellViewModel;
use super::super::inspect::refresh_asset::selected_asset_id;
use super::super::inspect::support::{map_rating, map_tags};
use super::super::operations;
use super::super::tags::old_name;
use super::super::workspace::WorkspaceEffect;
use super::{FileContext, FileRow, FilesEffect, FilesState};
use super::{manual_group, source_edit};

/// 整组只改成了一部分时，接在说明后面。
const SPLIT_GROUP: &str = "。没有一起改的文件会分在另一组";

/// 一次批量编辑改什么。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BatchChange {
    /// 0 到 5，0 是清掉评分。
    Rating(i64),
    AddTag(String),
    RemoveTag(String),
    /// 请解析器从文件里读元数据候选，存着等确认。
    ReadCandidates,
    /// 用候选填空着的字段。
    AdoptCandidates,
    /// 逐个素材写的字段，键是素材编号：候选写进整组。
    Fields(BTreeMap<String, BTreeMap<String, Value>>),
    /// 来源网址怎么改，见 `source_edit.rs`。
    Link(LinkChange),
    /// 手动组：没有编号时把选中的合成一组（没有名字就是离开），有编号时给那一整组改名或拆开。
    Group {
        id: Option<String>,
        title: Option<String>,
    },
}

/// 服务报回来的结果：改掉的素材，和能把它们一起撤回去的那条操作记录（读候选没有）。
#[derive(Clone, Debug, Default)]
pub struct BatchOutcome {
    pub operation_id: Option<String>,
    pub changed: Vec<String>,
    pub failures: Vec<String>,
}

#[derive(Clone, Debug)]
pub enum BatchMessage {
    /// 点开或收起标签片后面的「加标签」。
    TypeTag(bool),
    SetTagDraft(String),
    /// 打好的标签名：先看是不是旧名字，再加给选中的。
    SubmitTagDraft(String),
    Apply(BatchChange),
    /// 把选中的合成一组、拆开或拿出来，按现在选中的算。
    ToggleGroup,
    /// 把这一条代表的文件夹改回普通文件夹，或者（`true`）改回一件。
    WholeFolder {
        path: String,
        whole: bool,
    },
    /// 正在改的组名：哪一组，写成了什么。
    SetGroupTitle(String, String),
    /// 把改好的组名写给整组。
    RenameGroup,
    /// 在卡片上给这一个文件打分，不用先选中。
    RateRow {
        path: String,
        rating: i64,
    },
    /// 给正在看的这一个文件读候选。
    ReadCurrent,
    /// 撤销说明里写的那一次。
    Undo,
    Finished {
        repo_id: String,
        result: Result<BatchOutcome, String>,
    },
}

/// 说明里写的那一次还能撤销。
#[derive(Clone, Debug)]
struct BatchUndo {
    operation_id: String,
    /// 改了元数据的素材；批量重命名没有。
    changed: Vec<String>,
    /// 批量重命名动的是文件，撤销前播放器要先放开。
    moves_files: bool,
    /// 这一批是候选写进整组，「撤销」跟在补全的说明后面。
    fields: bool,
}

/// 单独给一个素材读候选或写进整组的结果写在详情的哪一块。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) enum NotePlace {
    /// 「补全」。
    #[default]
    Completion,
    /// 「联网查信息」。
    Lookup,
    /// 不写在详情里：在卡片上打的分，结果就在卡片上。
    Card,
}

/// 批量编辑的界面状态。
#[derive(Clone, Debug, Default)]
pub struct BatchEdit {
    pub(in crate::shell) group_draft: manual_group::TitleDraft,
    /// 等上一次写完再写的整组改名或拆开。
    pub(super) group_waiting: Option<BatchChange>,
    /// 在途的改动；撤销在途时是 `None` 而 `busy` 为真。
    pub(super) pending: Option<BatchChange>,
    pub(super) busy: bool,
    /// 这一批交出去几个素材；后端跟着改的不算。
    sent: usize,
    note: String,
    /// 发起时的选择，结果和撤销只在它没变时显示。
    pub(super) selection: Vec<String>,
    undo: Option<BatchUndo>,
    /// 只给这一个素材读候选，或者从它的候选写进整组时，是它的 id，结果写在 `place`。
    single: Option<String>,
    place: NotePlace,
    /// 在卡片上点了、等前一次写完再写的评分：素材 id 和点的那颗星。
    ratings: VecDeque<(String, i64)>,
    /// 卡片上的评分在写时，之前那次批量编辑的说明和撤销先放在这里，写完放回去。
    held: Option<Box<BatchEdit>>,
    /// 这次卡片上的评分写的正是编辑器里的那个，写之前停住了编辑器。
    editor_held: bool,
}

impl FilesState {
    /// 选中的、能批量编辑的行。
    pub(in crate::shell) fn batch_rows<'a>(&'a self, ctx: &FileContext) -> Vec<&'a FileRow> {
        if ctx.trash {
            return Vec::new();
        }
        let selected = self.selected.iter().collect::<HashSet<_>>();
        self.listed_rows(ctx)
            .into_iter()
            .filter(|row| {
                row.kind == "file"
                    && !row.is_virtual
                    && row.asset_id.is_some()
                    && selected.contains(&row.path)
            })
            .collect()
    }

    pub(in crate::shell) fn batch_busy(&self) -> bool {
        self.batch.busy
    }

    /// 上一次批量编辑的结果，和能不能撤销。选择换过以后是空的。
    pub(in crate::shell) fn batch_note(&self) -> (&str, bool) {
        if self.batch.selection != self.selected {
            return ("", false);
        }
        (
            &self.batch.note,
            self.batch.undo.is_some() && !self.batch.busy && !self.mutating,
        )
    }

    /// 正在看的是本地文件，而且有启用的解析器认得它。
    pub(in crate::shell) fn can_read_current(&self, model: &ShellViewModel) -> bool {
        model.inspect.can_edit()
            && parser_reads(&model.admin.plugins, &model.inspect.facts.extension)
    }

    /// 上一次单独给这个素材读候选，或者从它写进整组的结果。
    pub(in crate::shell) fn read_note(&self, asset_id: &str) -> &str {
        if self.batch.single.as_deref() == Some(asset_id) {
            &self.batch.note
        } else {
            ""
        }
    }

    /// 上一次的结果写在哪一块。
    pub(in crate::shell) fn note_place(&self) -> NotePlace {
        self.batch.place
    }

    /// 这个素材又单独改了：它撤不回那一批以前，只撤别的会把整组拆开，所以收起那一批的说明和撤销。
    pub(in crate::shell) fn retire_fields(&mut self, asset_id: &str) {
        let batch = &mut self.batch;
        let holds = batch.undo.as_ref().is_some_and(|undo| {
            undo.fields && undo.changed.iter().any(|changed| changed == asset_id)
        });
        if holds && !batch.busy {
            batch.undo = None;
            batch.note.clear();
        }
    }

    /// 上一次从这个素材写进整组的改动还能撤销。
    pub(in crate::shell) fn can_undo_fields(&self, asset_id: &str) -> bool {
        self.batch.single.as_deref() == Some(asset_id)
            && !self.batch.busy
            && self.batch.undo.as_ref().is_some_and(|undo| undo.fields)
    }

    pub(super) fn apply_batch(
        &mut self,
        ctx: &FileContext,
        change: BatchChange,
        single: Option<String>,
    ) {
        // 只改一个素材时按它自己算，不看选中了哪些。
        let targets = match &single {
            Some(asset_id) => self
                .listed_rows(ctx)
                .into_iter()
                .filter(|row| row.asset_id.as_ref() == Some(asset_id))
                .collect(),
            None => self.batch_rows(ctx),
        };
        let change = match change {
            BatchChange::AddTag(tag) | BatchChange::RemoveTag(tag) if tag.trim().is_empty() => {
                return;
            }
            BatchChange::AddTag(tag) => BatchChange::AddTag(tag.trim().to_string()),
            // 再点当前这一颗星是清掉评分，和单个文件的星级一样。
            BatchChange::Rating(rating) if common_rating(&targets) == Some(rating) => {
                BatchChange::Rating(0)
            }
            change => change,
        };
        let asset_ids = match (&change, &single) {
            (BatchChange::Fields(patches), _) => patches.keys().cloned().collect(),
            // 给整组的改动由后端找齐成员，不带现在选中的，免得把别的文件加进去。
            (BatchChange::Group { id: Some(_), .. }, _) => Vec::new(),
            (_, Some(asset_id)) => vec![asset_id.clone()],
            (_, None) => targets
                .iter()
                .filter_map(|row| row.asset_id.clone())
                .collect::<Vec<_>>(),
        };
        let whole_group = matches!(change, BatchChange::Group { id: Some(_), .. });
        let (Some(repo_id), false, false) = (
            ctx.repo_id.clone(),
            self.batch.busy,
            asset_ids.is_empty() && !whole_group,
        ) else {
            eprintln!("Nana 现在不能批量编辑");
            return;
        };
        self.batch.busy = true;
        self.batch.single = single;
        self.batch.place = NotePlace::Completion;
        self.batch.note = match change {
            BatchChange::ReadCandidates => format!("正在读取 {} 个文件", asset_ids.len()),
            _ if whole_group => "正在更新这一组".into(),
            _ => format!("正在更新 {} 个文件", asset_ids.len()),
        };
        self.batch.undo = None;
        self.batch.selection = self.selected.clone();
        self.batch.pending = Some(change.clone());
        self.batch.sent = asset_ids.len();
        self.effects.push(FilesEffect::BatchMetadata {
            repo_id,
            asset_ids,
            change,
        });
    }

    /// 批量重命名的结果也写在这里，按 `operation_id` 撤销，取代之前那次。
    pub(super) fn note_rename(&mut self, note: String, operation_id: Option<String>) {
        self.batch = BatchEdit {
            group_draft: self.batch.group_draft.take(),
            note,
            undo: operation_id.map(|operation_id| BatchUndo {
                operation_id,
                changed: Vec::new(),
                moves_files: true,
                fields: false,
            }),
            selection: self.selected.clone(),
            ..BatchEdit::default()
        };
    }

    /// 结果写回：改成了的行当场换上新值，说明写进面板。
    fn finish_batch(&mut self, result: Result<BatchOutcome, String>) {
        self.batch.busy = false;
        let pending = self.batch.pending.take();
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(error) => {
                eprintln!("Nana 批量编辑失败：{error}");
                self.batch.note = format!("没有更新：{error}");
                return;
            }
        };
        let changed = outcome
            .changed
            .iter()
            .map(String::as_str)
            .collect::<HashSet<_>>();
        let grouped = matches!(
            pending,
            Some(BatchChange::Fields(_) | BatchChange::Group { .. })
        );
        // 改名写成了，草稿没有再动过就收起来。
        if !changed.is_empty()
            && let Some(BatchChange::Group { title, .. }) = &pending
            && self
                .batch
                .group_draft
                .as_ref()
                .map(|(_, draft)| draft.trim())
                == title.as_deref()
        {
            self.batch.group_draft = None;
        }
        if let Some(change) = &pending {
            let edit = |row: &mut FileRow| {
                // 没读到内容的行不知道原来有哪些标签，不写半截的，等读到。
                if !row.blank() {
                    change.apply(row);
                }
            };
            self.edit_assets(|id| changed.contains(id), edit);
        }
        let mut note = match (changed.len(), &pending) {
            (0, Some(BatchChange::ReadCandidates)) => "没有读到新的信息".to_string(),
            (count, Some(BatchChange::ReadCandidates)) => {
                format!("{count} 个文件读到新的信息，确认后采纳")
            }
            (count, Some(BatchChange::Group { id, title })) if count > 0 => {
                let sent = self.batch.sent.saturating_sub(outcome.failures.len());
                manual_group::done_note(id.as_deref(), title.as_deref(), count, sent)
            }
            (0, _) if outcome.failures.is_empty() => "选中的文件已经是这样".to_string(),
            (0, _) => "没有更新任何文件".to_string(),
            (count, _) => format!("已更新 {count} 个文件"),
        };
        if let Some(first) = outcome.failures.first() {
            for failure in &outcome.failures {
                eprintln!("Nana 批量编辑有文件没有更新：{failure}");
            }
            note.push_str(&format!("，{} 个失败：{first}", outcome.failures.len()));
            let same_group = matches!(pending, Some(BatchChange::Group { id: Some(_), .. }));
            if grouped && !same_group && !changed.is_empty() {
                note.push_str(SPLIT_GROUP);
            }
        }
        self.batch.note = note;
        self.batch.undo = outcome.operation_id.map(|operation_id| BatchUndo {
            operation_id,
            changed: outcome.changed,
            moves_files: false,
            fields: grouped,
        });
    }

    /// 说明里那一次撤销完了，或者在别处撤掉了：换上新的说明。没撤完的留着，处理好那几个文件以后还能再撤。
    fn finish_undo(&mut self, result: &Result<OperationOutcome, String>) {
        let batch = &mut self.batch;
        batch.busy = false;
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(error) => {
                batch.note = format!("没有撤销：{error}");
                return;
            }
        };
        let mut note = match outcome.changed {
            0 => "没有撤销任何文件".to_string(),
            count => format!("已撤销 {count} 个文件"),
        };
        if let Some(first) = outcome.failures.first() {
            note.push_str(&format!(
                "，{} 个失败：{}：{}",
                outcome.failures.len(),
                first.path,
                first.error
            ));
            if outcome.changed > 0 && batch.undo.as_ref().is_some_and(|undo| undo.fields) {
                note.push_str(SPLIT_GROUP);
            }
        }
        batch.note = note;
        if let Some(undo) = &mut batch.undo {
            undo.changed.retain(|id| !outcome.asset_ids.contains(id));
        }
        if !outcome.operation.as_ref().is_some_and(|left| left.can_undo) {
            batch.undo = None;
        }
    }
}

impl BatchChange {
    /// 把改动照后端的规则写到列表行上。
    fn apply(&self, row: &mut FileRow) {
        match self {
            Self::Rating(rating) => {
                row.metadata.insert("rating".into(), Value::from(*rating));
            }
            Self::AddTag(tag) | Self::RemoveTag(tag) => {
                let key = tag.to_lowercase();
                let adding = matches!(self, Self::AddTag(_));
                let mut tags = row_tags(row);
                if !adding {
                    tags.retain(|item| item.to_lowercase() != key);
                } else if !tags.iter().any(|item| item.to_lowercase() == key) {
                    tags.push(tag.clone());
                }
                row.metadata.insert("tagGroups".into(), tags.clone().into());
                row.tags = tags;
            }
            Self::Fields(patches) => {
                let patch = row.asset_id.as_ref().and_then(|id| patches.get(id));
                row.metadata.extend(patch.cloned().into_iter().flatten());
            }
            Self::Group {
                id: Some(_),
                title: Some(title),
            } => manual_group::retitle(row, title),
            // 写进去什么由后端定，随后静默重读目录。
            Self::ReadCandidates | Self::AdoptCandidates | Self::Link(_) | Self::Group { .. } => {}
        }
    }
}

/// 有没有启用的解析器插件（声明了 `contributes.parser.action`）认得这个扩展名。
pub(in crate::shell) fn parser_reads(plugins: &[PluginManifest], extension: &str) -> bool {
    let extension = extension.trim_start_matches('.').to_lowercase();
    plugins.iter().any(|plugin| {
        plugin.enabled
            && !matches!(plugin.status.as_str(), "disabled" | "unavailable" | "error")
            && plugin.contributes.get("parser").is_some_and(|parser| {
                parser.get("action").is_some_and(Value::is_string)
                    && parser
                        .get("extensions")
                        .and_then(Value::as_array)
                        .is_some_and(|list| {
                            list.iter()
                                .any(|item| item.as_str() == Some(extension.as_str()))
                        })
            })
    })
}

/// 列表行的标签：元数据的标签组，没有时用索引标签。
pub(in crate::shell) fn row_tags(row: &FileRow) -> Vec<String> {
    map_tags(&row.metadata).unwrap_or_else(|| row.tags.clone())
}

/// 这些行共同的评分；不一致或有一行读不到时为 `None`。
pub(in crate::shell) fn common_rating(rows: &[&FileRow]) -> Option<i64> {
    // 还没读到内容的不知道打了几分。
    if rows.iter().any(|row| row.blank()) {
        return None;
    }
    let mut ratings = rows.iter().map(|row| map_rating(&row.metadata));
    let first = ratings.next()??;
    ratings.all(|rating| rating == Some(first)).then_some(first)
}

/// 这些行用到的标签和各有几个文件，多的在前，一样多按字排。
pub(in crate::shell) fn tag_counts(rows: &[&FileRow]) -> Vec<(String, usize)> {
    let mut counts = HashMap::<String, (String, usize)>::new();
    for row in rows {
        let mut seen = BTreeSet::new();
        for tag in row_tags(row) {
            let key = tag.to_lowercase();
            if seen.insert(key.clone()) {
                counts.entry(key).or_insert((tag, 0)).1 += 1;
            }
        }
    }
    let mut counts = counts.into_values().collect::<Vec<_>>();
    counts.sort_by(|(left, a), (right, b)| {
        b.cmp(a)
            .then_with(|| super::super::search_collate::compare_zh(left, right))
    });
    counts
}

/// 从 `asset_id`（正在看的素材）的候选写进整组：每个素材写自己的那几个字段。
/// 结果和「撤销」写在它的 `place`。现在不能写时返回原因。
pub(in crate::shell) fn write_fields(
    model: &mut ShellViewModel,
    asset_id: &str,
    patches: BTreeMap<String, BTreeMap<String, Value>>,
    place: NotePlace,
) -> Result<(), String> {
    let ctx = FileContext::from_model(model);
    let ready = ctx.repo_id.as_deref();
    let ready = ready.filter(|_| !model.files.batch.busy && !patches.is_empty());
    let Some(repo_id) = ready else {
        return Err("现在不能写进整组，稍后再试".into());
    };
    model
        .inspect
        .begin_batch_write(repo_id, patches.keys().cloned().collect())?;
    let single = Some(asset_id.to_string());
    model
        .files
        .apply_batch(&ctx, BatchChange::Fields(patches), single);
    model.files.batch.place = place;
    Ok(())
}

/// 写下一个在卡片上点的评分。别的批量编辑在途时先等着，它写完再来。
///
/// 评分借用批量编辑的写入，但不占它的说明和撤销：之前那次的先收起来，写完由 [`restore_held`] 放回去。
fn write_next_rating(model: &mut ShellViewModel, ctx: &FileContext) {
    let Some(repo_id) = ctx.repo_id.as_deref() else {
        return;
    };
    while !model.files.batch.busy
        && let Some((asset_id, rating)) = model.files.batch.ratings.pop_front()
    {
        // 编辑器里就是它时先停住，免得备注带着旧版本号去存。别的文件不碰：编辑器可能还在等上一次的重读。
        let current = model.inspect.current_asset_id();
        let editor_held = current.or(selected_asset_id(&model.files)) == Some(&asset_id);
        let stopped = if editor_held {
            let ids = BTreeSet::from([asset_id.clone()]);
            model.inspect.begin_batch_write(repo_id, ids)
        } else {
            Ok(())
        };
        if let Err(error) = stopped {
            model
                .player
                .note_failure(format!("评分没有写进去：{error}"));
            continue;
        }
        let batch = &mut model.files.batch;
        let mut held = std::mem::take(batch);
        batch.ratings = std::mem::take(&mut held.ratings);
        batch.group_draft = held.group_draft.take();
        batch.group_waiting = held.group_waiting.take();
        batch.held = Some(Box::new(held));
        model
            .files
            .apply_batch(ctx, BatchChange::Rating(rating), Some(asset_id));
        if model.files.batch.busy {
            model.files.batch.place = NotePlace::Card;
            model.files.batch.editor_held = editor_held;
        } else {
            restore_held(model, &[]);
            if editor_held {
                model.inspect.end_batch_write(repo_id, None);
            }
        }
    }
}

/// 卡片上的评分写完了，放回之前那次批量编辑的说明和撤销。`written` 是评分改了的素材，
/// 那次的撤销里有它们时已经撤不干净，一起收起来。
fn restore_held(model: &mut ShellViewModel, written: &[String]) {
    let batch = &mut model.files.batch;
    if let Some(mut held) = batch.held.take() {
        held.ratings = std::mem::take(&mut batch.ratings);
        held.group_draft = batch.group_draft.take();
        held.group_waiting = batch.group_waiting.take();
        *batch = *held;
        let stale = batch.undo.as_ref().is_some_and(|undo| {
            undo.changed
                .iter()
                .any(|asset_id| written.contains(asset_id))
        });
        if stale {
            batch.undo = None;
            batch.note.clear();
        }
    }
}

/// 撤销说明里写的那一次：把它动过的素材的编辑器先停住，再交给操作记录去撤。
fn undo(model: &mut ShellViewModel) {
    let Some(undo) = model.files.batch.undo.clone() else {
        eprintln!("Nana 没有可以撤销的批量编辑");
        return;
    };
    let started = operations::start(
        model,
        OperationAction::Undo,
        undo.operation_id,
        undo.moves_files,
        undo.changed.into_iter().collect(),
    );
    let batch = &mut model.files.batch;
    match started {
        Ok(()) => {
            batch.busy = true;
            batch.note = "正在撤销".into();
        }
        Err(error) => {
            eprintln!("Nana 现在不撤销批量编辑：{error}");
            batch.note = error;
        }
    }
}

/// 一件事撤销完了（不管从哪撤的）：说明里写的正是它时收尾，再接着写等着的整组改名和评分。
pub(in crate::shell) fn undone(
    model: &mut ShellViewModel,
    operation_id: &str,
    result: &Result<OperationOutcome, String>,
) {
    let noted = model.files.batch.undo.as_ref();
    if noted.is_some_and(|undo| undo.operation_id == operation_id) {
        model.files.finish_undo(result);
    }
    let ctx = FileContext::from_model(model);
    manual_group::write_waiting(model, &ctx);
    write_next_rating(model, &ctx);
}

/// 别的领域定好了改什么（[`old_name`] 的标签名）：和面板上点的一样写。`single` 有时只写那一个素材。
pub(in crate::shell) fn write_batch(
    model: &mut ShellViewModel,
    ctx: &FileContext,
    change: BatchChange,
    single: Option<String>,
) {
    model.files.apply_batch(ctx, change, single);
}

/// 批量编辑的消息。结果回来以后重读摘要（标签计数和筛选候选跟着变），检视里正是改过的素材时重读它的详情，
/// 免得编辑器拿着旧版本号去保存。
pub(super) fn reduce(model: &mut ShellViewModel, message: BatchMessage) {
    let ctx = FileContext::from_model(model);
    match message {
        BatchMessage::TypeTag(open) => old_name::type_for_selection(model, open),
        BatchMessage::SetTagDraft(value) => old_name::set_selection_draft(model, value),
        BatchMessage::SubmitTagDraft(value) => {
            old_name::ask_for_selection(model, value);
        }
        BatchMessage::Apply(change) => {
            // 点了候选，找它用的那几个字就用完了。
            if matches!(change, BatchChange::AddTag(_)) {
                old_name::set_selection_draft(model, String::new());
            }
            model.files.apply_batch(&ctx, change, None);
        }
        BatchMessage::ToggleGroup => manual_group::toggle(model),
        BatchMessage::WholeFolder { path, whole } => {
            super::whole_folder::set_whole(model, &ctx, &path, whole);
        }
        BatchMessage::SetGroupTitle(id, title) => {
            model.files.batch.group_draft = Some((id, title));
        }
        BatchMessage::RenameGroup => manual_group::rename(model),
        BatchMessage::RateRow { path, rating } => {
            let asset_id = model
                .files
                .listed_rows(&ctx)
                .into_iter()
                .find(|row| row.path == path && row.kind == "file" && !row.is_virtual)
                .and_then(|row| row.asset_id.clone())
                .filter(|_| !ctx.trash);
            let Some(asset_id) = asset_id else {
                eprintln!("Nana 这个条目不能打分：{path}");
                return;
            };
            // 同一个文件连着点，只写最后一次。
            let ratings = &mut model.files.batch.ratings;
            ratings.retain(|(waiting, _)| *waiting != asset_id);
            ratings.push_back((asset_id, rating));
            write_next_rating(model, &ctx);
        }
        BatchMessage::ReadCurrent => match model.inspect.current_asset_id().map(str::to_string) {
            Some(asset_id) => {
                model
                    .files
                    .apply_batch(&ctx, BatchChange::ReadCandidates, Some(asset_id))
            }
            None => eprintln!("Nana 没有正在看的素材，不读取文件信息"),
        },
        BatchMessage::Undo => undo(model),
        BatchMessage::Finished { repo_id, result } => {
            // 一件也没写进去的也算没写成。
            let error = match &result {
                Ok(outcome) if outcome.changed.is_empty() => outcome.failures.first(),
                Ok(_) => None,
                Err(error) => Some(error),
            };
            let error = error.map(String::as_str);
            source_edit::finished(model, &repo_id, error);
            if ctx.repo_id.as_deref() != Some(repo_id.as_str()) {
                eprintln!("Nana 批量编辑的结果回来时已经换了资源库：{repo_id}");
                // 说明、撤销和等着写的在换资源库时已经收掉，手上的是现在这个资源库的。
                model.inspect.end_batch_write(&repo_id, None);
                return;
            }
            let changed = result
                .as_ref()
                .map(|outcome| outcome.changed.clone())
                .unwrap_or_default();
            let reload = matches!(
                model.files.batch.pending,
                Some(
                    BatchChange::ReadCandidates
                        | BatchChange::AdoptCandidates
                        | BatchChange::Fields(_)
                        | BatchChange::Link(_)
                        | BatchChange::Group { .. }
                )
            );
            // 在卡片上打的分没有地方写说明，没写成就交给状态区。
            if model.files.batch.place == NotePlace::Card {
                let failure = match &result {
                    Ok(outcome) => outcome.failures.first(),
                    Err(error) => Some(error),
                };
                if let Some(error) = failure {
                    model
                        .player
                        .note_failure(format!("评分没有写进去：{error}"));
                }
            }
            model.files.finish_batch(result);
            let release =
                model.files.batch.place != NotePlace::Card || model.files.batch.editor_held;
            if model.files.batch.place == NotePlace::Card {
                restore_held(model, &changed);
            }
            // 刚换的文件详情还没读回时，照列表上选中的那一行认。
            let selected = selected_asset_id(&model.files);
            let current = model.inspect.current_asset_id().or(selected);
            let current = current.map(str::to_string);
            let current = current.filter(|current| changed.contains(current));
            if release {
                model.inspect.end_batch_write(&repo_id, current.as_deref());
            }
            if changed.is_empty() {
                manual_group::write_waiting(model, &ctx);
                write_next_rating(model, &ctx);
                return;
            }
            if reload && !ctx.smart_folder && !model.files.off_directory(&ctx) {
                let path = model.files.current_path.clone();
                model.files.request_browse(&ctx, &path);
            } else if reload {
                model.files.note_rows_stale();
                // 智能文件夹和筛选结果是查出来的，摘要重读不会带回新的。
                if ctx.smart_folder {
                    model.sidebar.requery_quietly();
                }
            }
            // 分组字段可能变了，不等摘要回来就重读同组。
            model.group_list.mark_stale();
            if let Some(asset_id) = current {
                model.inspect.queue_refresh_asset(repo_id.clone(), asset_id);
            }
            model
                .workspace
                .effects
                .push(WorkspaceEffect::LoadSnapshotSilent { repo_id });
            manual_group::write_waiting(model, &ctx);
            write_next_rating(model, &ctx);
        }
    }
}

#[cfg(test)]
#[path = "batch_tests.rs"]
mod tests;
