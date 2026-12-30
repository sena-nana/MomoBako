//! 撤销、重做和「最近做过的事」。
//!
//! 界面里凡是撤销都走这里：Ctrl+Z / Ctrl+Y（[`OperationMessage::Undo`]、[`OperationMessage::Redo`]）、
//! 列表里撤某一件（[`OperationMessage::UndoOne`]），以及批量编辑、插件改动自己的「撤销」按钮（[`start`]）。
//!
//! Ctrl+Z 分两步：先问后端接下来是哪一件，再撤它。只改元数据的不用停下正在放的文件，会动文件的要先放开
//! （`player/yield_files.rs`）。撤完统一在 [`applied`] 里刷新目录、文件夹树、摘要和正在看的素材，没退回的逐件记下，
//! 列表里写在那一行下面，在别处时状态区说一句。

use std::collections::BTreeSet;

use crate::backend::services::repository::{
    OperationAction, OperationFailure, OperationKind, OperationOutcome, OperationRequest,
    OperationSummary,
};

use super::files::FileContext;
use super::player::yield_files;
use super::status::FailureSource;
use super::{
    ShellMessage, ShellViewModel, WorkspacePanel, duplicates, files, gather, plugin_ui, tags,
};

pub(crate) mod view;

/// 撤销、重做和列表的消息。
#[derive(Clone, Debug)]
pub enum OperationMessage {
    /// 撤这个窗口自己做的上一件。
    Undo,
    /// 重做刚撤的那一件。
    Redo,
    /// 撤列表里的这一件。
    UndoOne(String),
    /// 撤刚收进来的那一批，不用在列表里。
    UndoGathered(String),
    /// 后端说接下来是哪一件，没有时为空。
    Found {
        repo_id: String,
        action: OperationAction,
        result: Result<Option<OperationSummary>, String>,
    },
    Applied {
        request: OperationRequest,
        result: Result<OperationOutcome, String>,
    },
    /// 重读列表（出错后的「重试」）。
    Reload,
    Loaded {
        generation: u64,
        result: Result<Vec<OperationSummary>, String>,
    },
}

/// 交给文件浏览服务的读取。撤销和重做本身是文件变更，走 `FilesEffect::ApplyOperation`。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum OperationEffect {
    Find {
        repo_id: String,
        action: OperationAction,
    },
    List {
        repo_id: String,
        generation: u64,
    },
}

/// 「最近做过的事」的状态。
#[derive(Clone, Debug, Default)]
pub struct OperationsState {
    entries: Vec<OperationSummary>,
    loading: bool,
    error: String,
    /// 读取的代次：换仓库、又读了一次以后，先前的结果丢掉。
    generation: u64,
    /// 正在问后端接下来是哪一件，或者正在撤、正在重做。
    busy: bool,
    /// 上一次没走成的：哪一件，逐项的路径和原因。
    failures: Option<(String, Vec<OperationFailure>)>,
    effects: Vec<OperationEffect>,
    /// 验收场景固定的「现在」（Unix 秒），时间不随真实日期变。
    fixed_now: Option<i64>,
}

impl OperationsState {
    /// 可以开始撤销或重做。
    pub(crate) fn idle(&self) -> bool {
        !self.busy
    }

    /// 时间按哪一刻算。
    fn now(&self) -> i64 {
        self.fixed_now.unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_secs() as i64)
                .unwrap_or_default()
        })
    }

    #[cfg(any(test, feature = "acceptance"))]
    pub(super) fn fix_now(&mut self, now: Option<i64>) {
        self.fixed_now = now;
    }

    /// 最近一次读取的代次，场景和测试按它交回结果。
    #[cfg(any(test, feature = "acceptance"))]
    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn take_effects(&mut self) -> Vec<OperationEffect> {
        std::mem::take(&mut self.effects)
    }

    /// 换了仓库：清掉上一个仓库的列表，在途的读取作废。
    pub(super) fn clear(&mut self) {
        *self = Self {
            generation: self.generation.wrapping_add(1),
            fixed_now: self.fixed_now,
            ..Self::default()
        };
    }

    /// 读一次列表。已经有内容时留着旧的，读回来再换。
    fn load(&mut self, repo_id: &str) {
        self.generation = self.generation.wrapping_add(1);
        self.loading = true;
        self.effects.push(OperationEffect::List {
            repo_id: repo_id.to_string(),
            generation: self.generation,
        });
    }

    fn loaded(&mut self, generation: u64, result: Result<Vec<OperationSummary>, String>) {
        if generation != self.generation {
            eprintln!("Nana 丢掉过期的「最近做过的事」：第 {generation} 次读取");
            return;
        }
        self.loading = false;
        match result {
            Ok(entries) => {
                self.error.clear();
                self.entries = entries;
            }
            Err(error) => {
                eprintln!("Nana 读取「最近做过的事」失败：{error}");
                self.error = error;
            }
        }
    }
}

impl ShellViewModel {
    /// 「最近做过的事」开着时重读：进入这一页、摘要到了、撤完一件以后调。
    pub(super) fn reload_operations(&mut self) {
        if self.workspace.panel != WorkspacePanel::Operations {
            return;
        }
        if let Some(repo_id) = self.workspace.active_repo_id.clone() {
            self.operations.load(&repo_id);
        }
    }
}

/// 列表里要画的缩略图，和文件列表走同一条解码的路。
pub(super) fn covers(model: &ShellViewModel) -> impl Iterator<Item = String> {
    let shown = model.workspace.panel == WorkspacePanel::Operations;
    let entries = model.operations.entries.iter().filter(move |_| shown);
    entries
        .flat_map(|entry| &entry.samples)
        .filter_map(|sample| sample.thumbnail_path.clone())
}

pub(crate) fn operation_message(message: OperationMessage) -> ShellMessage {
    ShellMessage::Operation(message)
}

/// 归约。
pub(super) fn reduce(model: &mut ShellViewModel, message: OperationMessage) {
    match message {
        OperationMessage::Undo => find(model, OperationAction::Undo),
        OperationMessage::Redo => find(model, OperationAction::Redo),
        OperationMessage::UndoOne(operation_id) => {
            let entries = &model.operations.entries;
            let Some(entry) = entries
                .iter()
                .find(|item| item.operation_id == operation_id)
            else {
                eprintln!("Nana 要撤销的事已经不在列表里：{operation_id}");
                return;
            };
            let moves_files = entry.kind != OperationKind::Metadata;
            begin(model, OperationAction::Undo, operation_id, moves_files);
        }
        OperationMessage::UndoGathered(operation_id) => {
            begin(model, OperationAction::Undo, operation_id, true);
        }
        OperationMessage::Found {
            repo_id,
            action,
            result,
        } => found(model, &repo_id, action, result),
        OperationMessage::Applied { request, result } => applied(model, request, result),
        OperationMessage::Reload => model.reload_operations(),
        OperationMessage::Loaded { generation, result } => {
            model.operations.loaded(generation, result)
        }
    }
}

fn verb(action: OperationAction) -> &'static str {
    match action {
        OperationAction::Undo => "撤销",
        OperationAction::Redo => "重做",
    }
}

/// 第一步：问接下来是哪一件。
fn find(model: &mut ShellViewModel, action: OperationAction) {
    let (Some(repo_id), false) = (
        model.workspace.active_repo_id.clone(),
        model.operations.busy,
    ) else {
        eprintln!(
            "Nana 现在不能{}：没有资源库，或者上一次还没完",
            verb(action)
        );
        return;
    };
    model.operations.busy = true;
    model
        .operations
        .effects
        .push(OperationEffect::Find { repo_id, action });
}

fn found(
    model: &mut ShellViewModel,
    repo_id: &str,
    action: OperationAction,
    result: Result<Option<OperationSummary>, String>,
) {
    if model.workspace.active_repo_id.as_deref() != Some(repo_id) {
        eprintln!("Nana 换了资源库，不再{}：{repo_id}", verb(action));
        return;
    }
    model.operations.busy = false;
    match result {
        Ok(Some(operation)) => {
            let moves_files = operation.kind != OperationKind::Metadata;
            begin(model, action, operation.operation_id, moves_files);
        }
        Ok(None) => model.status.warn(
            FailureSource::Operation,
            format!("没有可以{}的", verb(action)),
        ),
        Err(error) => model.status.fail(
            FailureSource::Operation,
            format!("{}没有成功：{error}", verb(action)),
        ),
    }
}

/// 开始撤销或重做，现在不行时写进状态区。
fn begin(
    model: &mut ShellViewModel,
    action: OperationAction,
    operation_id: String,
    moves_files: bool,
) {
    let started = start(model, action, operation_id, moves_files, BTreeSet::new());
    if let Err(error) = started {
        eprintln!("Nana 现在不能{}：{error}", verb(action));
        model.status.warn(FailureSource::Operation, error);
    }
}

/// 第二步：交出去。期间锁住文件变更，和 `asset_ids` 的编辑（不知道动了哪些时是空的，锁住正在看的那个），
/// 免得带着旧版本号去存。现在不行时返回给用户看的原因。
pub(super) fn start(
    model: &mut ShellViewModel,
    action: OperationAction,
    operation_id: String,
    moves_files: bool,
    mut asset_ids: BTreeSet<String>,
) -> Result<(), String> {
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        return Err("没有打开资源库".into());
    };
    if model.operations.busy || model.files.mutating || model.files.batch_busy() {
        return Err("别的改动还没做完，稍后再试".into());
    }
    if asset_ids.is_empty() {
        asset_ids.extend(model.inspect.current_asset_id().map(str::to_string));
    }
    if !asset_ids.is_empty() {
        model.inspect.begin_batch_write(&repo_id, asset_ids)?;
    }
    model.operations.busy = true;
    model.operations.failures = None;
    let request = OperationRequest {
        repo_id,
        action,
        operation_id: Some(operation_id),
    };
    model.files.apply_operation(request, moves_files);
    Ok(())
}

/// 有结果了：行、选择、预览和播放队列跟到新路径，重读受影响的，没走成的说清楚，再让发起的面板收尾。
///
/// 出错（多半是取消）时也可能已经动了一部分，照样重读。
fn applied(
    model: &mut ShellViewModel,
    request: OperationRequest,
    result: Result<OperationOutcome, String>,
) {
    let repo_id = &request.repo_id;
    let moved = result
        .iter()
        .flat_map(|outcome| &outcome.moved)
        .map(|item| (item.path.clone(), item.new_path.clone()))
        .collect::<Vec<_>>();
    yield_files::settled(model, repo_id, result.is_ok(), Some(&moved));
    model.files.end_left_running(repo_id);
    let operation_id = request.operation_id.as_deref().unwrap_or_default();
    if request.action == OperationAction::Undo {
        plugin_ui::undone(model, repo_id, operation_id, &result);
    }
    if model.workspace.active_repo_id.as_deref() != Some(repo_id.as_str()) {
        eprintln!(
            "Nana {}的结果回来时已经换了资源库：{repo_id}",
            verb(request.action)
        );
        model.inspect.end_batch_write(repo_id, None);
        return;
    }
    model.operations.busy = false;
    model.files.finish_operation(result.is_ok(), &moved);
    if request.action == OperationAction::Undo {
        files::undone(model, operation_id, &result);
        if result.is_ok() {
            gather::undone(model, operation_id);
            tags::undone(model, operation_id);
        }
    }
    // 没走完的不知道动了哪些记录，都重读。
    let kinds = result
        .as_ref()
        .ok()
        .map(|outcome| outcome.record_kinds.clone());
    tags::reread_records(model, repo_id, kinds.as_deref());
    refresh(model, repo_id, &result);
    report(model, &request, result);
    model.reload_operations();
    duplicates::reread_records(model, kinds.as_deref());
}

/// 重读：动了文件的连文件夹树一起，正在看的素材改了的读回新的版本号再放开编辑。
fn refresh(model: &mut ShellViewModel, repo_id: &str, result: &Result<OperationOutcome, String>) {
    let current = model.inspect.current_asset_id().map(str::to_string);
    // 没走完的不知道动了哪些，当它改了。
    let current = current.filter(|current| {
        result
            .as_ref()
            .map_or(true, |outcome| outcome.asset_ids.contains(current))
    });
    model.inspect.end_batch_write(repo_id, current.as_deref());
    if result.as_ref().is_ok_and(|outcome| outcome.changed == 0) {
        return;
    }
    if let Some(asset_id) = current {
        model
            .inspect
            .queue_refresh_asset(repo_id.to_string(), asset_id);
    }
    if result.as_ref().map_or(true, |outcome| {
        super::collections::follows(&outcome.record_kinds)
    }) {
        model.collections.reload();
    }
    let files_changed = !result.as_ref().is_ok_and(|outcome| !outcome.files_changed);
    reread(model, repo_id, files_changed);
}

/// 资源库里多了、少了、改了东西：重读看着的目录和摘要，动了文件的连文件夹树一起。
pub(super) fn reread(model: &mut ShellViewModel, repo_id: &str, files_changed: bool) {
    model.reload_after_mutation(repo_id);
    let ctx = FileContext::from_model(model);
    if ctx.trash {
        let path = model.files.current_path.clone();
        model.files.request_browse(&ctx, &path);
    } else if ctx.is_virtual() {
        model.files.note_rows_stale();
        // 智能文件夹和筛选结果是查出来的，摘要重读不会带回新的。
        model.sidebar.requery_quietly();
    }
    if files_changed {
        model.sidebar.reload_folder_tree(repo_id);
    }
    // 分组字段可能变了，不等摘要回来就重读同组。
    model.group_list.mark_stale();
}

/// 没走成的逐项记下，状态区说一句。
fn report(
    model: &mut ShellViewModel,
    request: &OperationRequest,
    result: Result<OperationOutcome, String>,
) {
    let verb = verb(request.action);
    let outcome = match result {
        Ok(outcome) => outcome,
        // 取消不是出错，停在哪算哪，剩下的还能再撤。
        Err(error) if error.contains("cancelled") => {
            eprintln!("Nana {verb}已取消：{error}");
            return;
        }
        Err(error) => {
            let message = format!("{verb}没有成功：{error}");
            model.status.fail(FailureSource::Operation, message);
            return;
        }
    };
    for failure in &outcome.failures {
        eprintln!("Nana 有一项没有{verb}：{}：{}", failure.path, failure.error);
    }
    let (Some(first), Some(operation)) = (outcome.failures.first(), &outcome.operation) else {
        return;
    };
    let count = outcome.failures.len();
    let mut message = format!(
        "{}，{count} 项没有{verb}：{}：{}",
        operation.summary, first.path, first.error
    );
    if count > 1 {
        message.push_str("。其余的在「最近做过的事」里");
    }
    model.status.warn(FailureSource::Operation, message);
    model.operations.failures = Some((operation.operation_id.clone(), outcome.failures));
}

#[cfg(test)]
pub(in crate::shell) mod tests;
