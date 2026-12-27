//! 按模板整理：给选中的文件算出新位置，看过再移动；以及没做完的整理怎么接着处理、做完的怎么整批退回。
//!
//! 预览由后端算，这里只记用户选的模板、写的新位置和正在看哪一类。改了新位置以后等
//! [`PREVIEW_IDLE_MS`] 没有再改才重算，回来的结果按序号认，过期的丢掉。移动在后台任务里做，对话框先关掉，
//! 进度和取消在任务弹层里；做完弹出结果，能整批退回。
//!
//! 整理断在半路（关掉应用、断电、取消）时计划留在资源库里。打开资源库时和取消以后查一次，有没做完的就问
//! 用户继续还是退回；用户先不管的，这次运行里不再问。

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use super::super::ShellViewModel;
use super::super::field_labels::present_value;
use super::super::input::repository_is_filesystem;
use super::super::player::yield_files;
use super::reduce::queue_snapshot_after_file_change;
use super::{FileContext, FileDialog, FileRow, FilesEffect, FilesState};
use crate::backend::services::repository::{
    OrganizeConfirmedItem, OrganizePlanAction, OrganizePlanRequest, OrganizePlanStatus,
    OrganizePlanSummary, OrganizePreviewItem, OrganizePreviewRequest, OrganizePreviewStatus,
    OrganizeResult, OrganizeRunRequest,
};

mod fields;

pub(in crate::shell) use fields::OrganizeTemplate;
use fields::{FieldNames, FileFacts, templates_for};

/// 停下输入以后等这么久再重算预览。
pub(super) const PREVIEW_IDLE_MS: u64 = 260;
/// 结果里最多列出几个没移成的文件。
const SHOWN_FAILURES: usize = 4;

/// 交给宿主的整理请求。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrganizeEffect {
    Preview {
        seq: u64,
        request: OrganizePreviewRequest,
    },
    Run(OrganizeRunRequest),
    Plan(OrganizePlanRequest),
    LoadPlans {
        repo_id: String,
        epoch: u64,
    },
}

#[derive(Clone, Debug)]
pub enum OrganizeMessage {
    Open,
    SelectTemplate(String),
    SetPattern(String),
    SetFilter(OrganizeFilter),
    Previewed {
        seq: u64,
        result: Result<Vec<OrganizePreviewItem>, String>,
    },
    /// 执行、继续或退回有结果了。
    Finished {
        repo_id: String,
        undo: bool,
        result: Result<OrganizeResult, String>,
    },
    PlansLoaded {
        repo_id: String,
        epoch: u64,
        result: Result<Vec<OrganizePlanSummary>, String>,
    },
    /// 在计划对话框里选了继续或退回。
    Act(OrganizePlanAction),
}

/// 预览列表看哪一类。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OrganizeFilter {
    #[default]
    All,
    Move,
    Conflict,
    Missing,
}

impl OrganizeFilter {
    pub(in crate::shell) const ALL: [Self; 4] =
        [Self::All, Self::Move, Self::Conflict, Self::Missing];

    fn shows(self, status: OrganizePreviewStatus) -> bool {
        match self {
            Self::All => true,
            Self::Move => status == OrganizePreviewStatus::Move,
            Self::Conflict => status == OrganizePreviewStatus::Conflict,
            Self::Missing => status == OrganizePreviewStatus::Missing,
        }
    }
}

/// 预览列表的一行。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::shell) struct OrganizeRow {
    pub status: OrganizePreviewStatus,
    pub path: String,
    /// 新位置；留在原处的写「留在原处」。
    pub target: String,
    /// 为什么不移动，会移动的是空的。
    pub note: String,
    /// 是不是列表里的第一行，第一行上面不画线。
    pub first: bool,
}

/// 计划对话框说的事。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) enum OrganizeNotice {
    /// 上次没做完，问继续还是退回。
    Unfinished(OrganizePlanSummary),
    /// 刚做完的结果。
    Finished {
        plan_id: String,
        undo: bool,
        moved: usize,
        failures: Vec<String>,
        /// 还有文件在新位置，能整批退回。
        can_undo: bool,
    },
}

/// 按模板整理的界面状态。
#[derive(Clone, Debug, Default)]
pub struct OrganizeState {
    pub(in crate::shell) templates: Vec<OrganizeTemplate>,
    /// 选中的模板；空串是自己写的。
    pub(in crate::shell) selected: String,
    /// 「新位置」框里的字，字段写中文名。
    pub(in crate::shell) pattern: String,
    pub(in crate::shell) filter: OrganizeFilter,
    /// 预览算不出来的原因。
    pub(in crate::shell) error: String,
    pub(in crate::shell) notice: Option<OrganizeNotice>,
    paths: Vec<String>,
    /// 打开时有文件还没读到内容，模板要等读到再挑一次。
    unread: bool,
    names: FieldNames,
    items: Vec<OrganizePreviewItem>,
    /// 算出 `items` 的模板（字段 key 写法），移动时原样交回去。
    previewed: Option<String>,
    /// 虚拟列表每次同步都克隆全部行，放在 `Arc` 里只加引用计数。
    rows: Arc<Vec<Arc<OrganizeRow>>>,
    counts: [usize; 4],
    /// 等着重算的到点时刻，和 `prefetch_clock` 同一只钟。
    due_ms: Option<u64>,
    /// 最近一次发出的预览。
    seq: u64,
    /// 开始执行、换仓库时加一，之前发出的计划读取作废。
    plans_epoch: u64,
    /// 正在整理的资源库。换走再换回来时还在跑的不当成没做完来问。
    running: BTreeSet<String>,
    /// 这次运行里用户说过先不管的计划。
    dismissed: BTreeSet<String>,
}

impl OrganizeState {
    pub(super) fn paths(&self) -> &[String] {
        &self.paths
    }

    /// 选中了几个文件。
    pub(in crate::shell) fn total(&self) -> usize {
        self.paths.len()
    }

    pub(in crate::shell) fn count(&self, filter: OrganizeFilter) -> usize {
        self.counts[filter as usize]
    }

    pub(in crate::shell) fn rows(&self) -> Arc<Vec<Arc<OrganizeRow>>> {
        self.rows.clone()
    }

    /// 列表是按现在写着的新位置算出来的。
    pub(in crate::shell) fn settled(&self) -> bool {
        self.previewed.is_some()
    }

    /// 重算还要等多少毫秒。
    pub(super) fn due_in(&self, now_ms: u64) -> Option<u64> {
        self.due_ms.map(|due| due.saturating_sub(now_ms))
    }

    pub(super) fn waiting(&self) -> bool {
        self.due_ms.is_some()
    }

    /// 按现在的预览和筛选重排列表。
    fn refresh_rows(&mut self) {
        self.counts = OrganizeFilter::ALL.map(|filter| {
            self.items
                .iter()
                .filter(|item| filter.shows(item.status))
                .count()
        });
        let mut rows = self
            .items
            .iter()
            .filter(|item| self.filter.shows(item.status))
            .map(|item| self.row(item))
            .collect::<Vec<_>>();
        if let Some(first) = rows.first_mut() {
            first.first = true;
        }
        self.rows = Arc::new(rows.into_iter().map(Arc::new).collect());
    }

    fn row(&self, item: &OrganizePreviewItem) -> OrganizeRow {
        let missing = item
            .missing_fields
            .iter()
            .map(|field| self.names.label(field))
            .collect::<Vec<_>>();
        OrganizeRow {
            status: item.status,
            path: item.path.clone(),
            target: match (&item.to_path, item.status) {
                (_, OrganizePreviewStatus::Missing) | (None, _) => "留在原处".into(),
                (Some(to), _) => to.clone(),
            },
            note: match item.status {
                OrganizePreviewStatus::Missing => format!("没有{}", join_names(&missing)),
                OrganizePreviewStatus::Conflict => item.reason.clone().unwrap_or_default(),
                _ => String::new(),
            },
            first: false,
        }
    }
}

/// 「艺术家」「艺术家和专辑」「艺术家、专辑和音轨号」。
fn join_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [only] => only.clone(),
        [rest @ .., last] => format!("{}和{last}", rest.join("、")),
    }
}

impl FilesState {
    /// 选中的文件能按模板整理：本机文件夹资源库、可写、不在回收站，至少有一个索引里的文件。
    pub(in crate::shell) fn can_organize(&self, model: &ShellViewModel) -> bool {
        let ctx = FileContext::from_model(model);
        let local = model
            .workspace
            .active_repository()
            .is_some_and(repository_is_filesystem);
        local
            && ctx.writable
            && !ctx.missing
            && !ctx.trash
            && !self.mutating
            && !self.batch_rows(&ctx).is_empty()
    }

    /// 改了新位置：列表先留着，停一会儿再算。
    fn schedule_organize_preview(&mut self) {
        self.organize.previewed = None;
        self.organize.error.clear();
        self.organize.due_ms = Some(self.prefetch_clock.saturating_add(PREVIEW_IDLE_MS));
    }

    /// 到点就请后端重算。对话框已经关了就不算。
    pub(crate) fn poll_organize_preview(&mut self, repo_id: Option<&str>, now_ms: u64) {
        if self.organize.due_ms.is_none_or(|due| now_ms < due) {
            return;
        }
        self.organize.due_ms = None;
        let Some(repo_id) = repo_id.filter(|_| self.dialog == FileDialog::Organize) else {
            return;
        };
        self.request_organize_preview(repo_id);
    }

    fn request_organize_preview(&mut self, repo_id: &str) {
        let expected = self.expected_of(&self.organize.paths);
        let state = &mut self.organize;
        state.seq += 1;
        state.previewed = None;
        state.due_ms = None;
        if state.pattern.trim().is_empty() {
            state.error = "还没有写新位置".into();
            return;
        }
        match state.names.parse(&state.pattern) {
            Ok(template) => self
                .effects
                .push(FilesEffect::Organize(OrganizeEffect::Preview {
                    seq: state.seq,
                    request: OrganizePreviewRequest {
                        repo_id: repo_id.to_string(),
                        paths: state.paths.clone(),
                        template,
                        expected,
                    },
                })),
            Err(error) => state.error = error,
        }
    }

    /// 移动会移动的那些。对话框当场关掉，进度在任务弹层里。
    pub(super) fn submit_organize(&mut self, ctx: &FileContext) -> bool {
        let state = &self.organize;
        let (Some(repo_id), Some(template), false) =
            (ctx.repo_id.clone(), state.previewed.clone(), self.mutating)
        else {
            eprintln!("Nana 整理的预览还没算好，或者正在变更文件，不提交");
            return false;
        };
        let items = state
            .items
            .iter()
            .filter(|item| item.status == OrganizePreviewStatus::Move)
            .filter_map(|item| {
                Some(OrganizeConfirmedItem {
                    path: item.path.clone(),
                    to_path: item.to_path.clone()?,
                    size_bytes: item.size_bytes,
                    modified_at: item.modified_at.clone(),
                })
            })
            .collect::<Vec<_>>();
        if items.is_empty() {
            eprintln!("Nana 没有可以整理的文件，不提交");
            return false;
        }
        self.begin_organize(OrganizeEffect::Run(OrganizeRunRequest {
            repo_id,
            template,
            items,
        }));
        true
    }

    fn begin_organize(&mut self, effect: OrganizeEffect) {
        let repo_id = match &effect {
            OrganizeEffect::Run(request) => Some(request.repo_id.clone()),
            OrganizeEffect::Plan(request) => Some(request.repo_id.clone()),
            _ => None,
        };
        self.organize.running.extend(repo_id);
        self.dialog = FileDialog::Closed;
        self.organize.plans_epoch += 1;
        self.organize.notice = None;
        // 任务自己在任务弹层里有一行，能看进度、能取消，不另占仓库操作行。
        self.begin(None);
        self.effects.push(FilesEffect::Organize(effect));
    }

    /// 查有没有断在半路的整理。
    pub(in crate::shell) fn check_organize_plans(&mut self, repo_id: &str) {
        self.effects
            .push(FilesEffect::Organize(OrganizeEffect::LoadPlans {
                repo_id: repo_id.to_string(),
                epoch: self.organize.plans_epoch,
            }));
    }

    /// 换仓库：上一个仓库的预览和计划都不要了，已经发出的读取作废。
    pub(super) fn reset_organize(&mut self) {
        self.organize = OrganizeState {
            seq: self.organize.seq + 1,
            plans_epoch: self.organize.plans_epoch + 1,
            dismissed: std::mem::take(&mut self.organize.dismissed),
            running: std::mem::take(&mut self.organize.running),
            ..OrganizeState::default()
        };
    }

    fn act_on_plan(&mut self, ctx: &FileContext, action: OrganizePlanAction) {
        let plan_id = match &self.organize.notice {
            Some(OrganizeNotice::Unfinished(plan)) => plan.plan_id.clone(),
            Some(OrganizeNotice::Finished { plan_id, .. }) => plan_id.clone(),
            None => {
                eprintln!("Nana 没有可以处理的整理计划");
                return;
            }
        };
        let (Some(repo_id), false) = (ctx.repo_id.clone(), self.mutating) else {
            eprintln!("Nana 现在不能处理整理计划");
            return;
        };
        self.begin_organize(OrganizeEffect::Plan(OrganizePlanRequest {
            repo_id,
            plan_id,
            action,
        }));
    }

    /// 读到的计划里有没做完的就问用户。别的对话框开着时不打断，等下次读；硬链接确认让一让，关掉以后再回来。
    fn note_plans(&mut self, plans: Vec<OrganizePlanSummary>) {
        let unfinished = plans.into_iter().find(|plan| {
            matches!(
                plan.status,
                OrganizePlanStatus::Running | OrganizePlanStatus::Undoing
            ) && !self.organize.dismissed.contains(&plan.plan_id)
        });
        let Some(plan) = unfinished else {
            return;
        };
        let free = match self.dialog {
            FileDialog::Closed => true,
            FileDialog::Hardlink => !self.hardlink_busy(),
            _ => false,
        };
        if self.mutating || !free {
            eprintln!(
                "Nana 有没做完的整理，现在开着别的对话框，先不问：{}",
                plan.plan_id
            );
            return;
        }
        self.organize.notice = Some(OrganizeNotice::Unfinished(plan));
        self.dialog = FileDialog::OrganizePlan;
    }

    /// 关掉计划对话框，先不处理。排着硬链接确认时把它放回来。
    pub(super) fn dismiss_plan(&mut self) {
        if let Some(OrganizeNotice::Unfinished(plan)) = self.organize.notice.take() {
            self.organize.dismissed.insert(plan.plan_id);
        }
        self.dialog = if self.current_hardlink().is_some() {
            FileDialog::Hardlink
        } else {
            FileDialog::Closed
        };
    }
}

/// 这些文件能用的模板，和字段的中文名。
fn offers(model: &ShellViewModel, rows: &[&FileRow]) -> (Vec<OrganizeTemplate>, FieldNames) {
    let facts = rows
        .iter()
        .map(|row| FileFacts {
            extension: row
                .extension
                .as_deref()
                .map(|item| item.trim_start_matches('.')),
            fields: row
                .metadata
                .iter()
                .filter(|(_, value)| present_value(value))
                .map(|(key, _)| key.as_str())
                .collect(),
        })
        .collect::<Vec<_>>();
    templates_for(&model.admin.plugins, &facts)
}

/// 打开时还没读到内容的都读到了：按字段重新挑模板。用户没换过模板时跟着换成新的第一个。
pub(super) fn note_read(model: &mut ShellViewModel) {
    if !model.files.organize.unread || model.files.dialog != FileDialog::Organize {
        return;
    }
    let ctx = FileContext::from_model(model);
    let files = &model.files;
    let sources = files.organize.paths.iter().map(String::as_str);
    let sources = sources.collect::<BTreeSet<_>>();
    let mut rows = files.listed_rows(&ctx);
    rows.retain(|row| sources.contains(row.path.as_str()));
    if rows.iter().any(|row| files.awaits_content(row)) {
        return;
    }
    let (templates, names) = offers(model, &rows);
    let state = &mut model.files.organize;
    state.unread = false;
    let opened = state.templates.first();
    let untouched = opened.is_some_and(|first| first.value == state.selected);
    let first = templates.first().filter(|_| untouched);
    let changed = first.map(|first| (first.value.clone(), names.display(&first.template)));
    state.templates = templates;
    state.names = names;
    if let Some((value, pattern)) = changed.filter(|(value, _)| *value != state.selected) {
        (state.selected, state.pattern) = (value, pattern);
        if let Some(repo_id) = &ctx.repo_id {
            model.files.request_organize_preview(repo_id);
        }
    }
}

/// 打开对话框：记下选中的文件，按它们的类型选好第一个模板，马上算一次。
fn open(model: &mut ShellViewModel, ctx: &FileContext) {
    if !model.files.can_organize(model) || model.files.dialog != FileDialog::Closed {
        eprintln!("Nana 当前选择不能按模板整理");
        return;
    }
    let Some(repo_id) = ctx.repo_id.clone() else {
        return;
    };
    let files = &model.files;
    let rows = files.batch_rows(ctx);
    let unread = rows.iter().any(|row| files.awaits_content(row));
    let (templates, names) = offers(model, &rows);
    let paths = rows.iter().map(|row| row.path.clone()).collect::<Vec<_>>();
    let files = &mut model.files;
    files.close_entry_menu();
    files.reset_organize();
    let first = templates.first();
    files.organize.selected = first.map(|item| item.value.clone()).unwrap_or_default();
    files.organize.pattern = first
        .map(|item| names.display(&item.template))
        .unwrap_or_default();
    files.organize.templates = templates;
    files.organize.names = names;
    files.organize.unread = unread;
    files.organize.paths = paths;
    files.dialog = FileDialog::Organize;
    files.request_organize_preview(&repo_id);
}

/// 整理的消息。
pub(super) fn reduce(model: &mut ShellViewModel, message: OrganizeMessage) {
    let ctx = FileContext::from_model(model);
    let files = &mut model.files;
    match message {
        OrganizeMessage::Open => open(model, &ctx),
        OrganizeMessage::SelectTemplate(value) => {
            let state = &mut files.organize;
            if let Some(template) = state.templates.iter().find(|item| item.value == value) {
                state.pattern = state.names.display(&template.template);
                state.selected = value;
                if let Some(repo_id) = &ctx.repo_id {
                    files.request_organize_preview(repo_id);
                }
            } else {
                state.selected.clear();
            }
        }
        OrganizeMessage::SetPattern(value) => {
            if files.organize.pattern == value {
                return;
            }
            files.organize.pattern = value;
            files.organize.selected.clear();
            files.schedule_organize_preview();
        }
        OrganizeMessage::SetFilter(filter) => {
            files.organize.filter = filter;
            files.organize.refresh_rows();
        }
        OrganizeMessage::Previewed { seq, result } => {
            let state = &mut files.organize;
            if seq != state.seq || state.due_ms.is_some() {
                eprintln!("Nana 整理预览已经过期，不采用：{seq}");
                return;
            }
            match result {
                Ok(items) => {
                    state.previewed = state.names.parse(&state.pattern).ok();
                    state.error.clear();
                    state.items = items;
                }
                Err(error) => {
                    eprintln!("Nana 整理预览失败：{error}");
                    state.error = error;
                    state.items.clear();
                }
            }
            state.refresh_rows();
        }
        OrganizeMessage::PlansLoaded {
            repo_id,
            epoch,
            result,
        } => {
            if ctx.repo_id.as_deref() != Some(repo_id.as_str())
                || epoch != files.organize.plans_epoch
            {
                eprintln!("Nana 整理计划的读取已经过期，不采用：{repo_id}");
                return;
            }
            if files.organize.running.contains(&repo_id) {
                eprintln!("Nana 这个资源库的整理还在跑，不问没做完的计划：{repo_id}");
                return;
            }
            match result {
                Ok(plans) => files.note_plans(plans),
                Err(error) => eprintln!("Nana 读取整理计划失败：{error}"),
            }
        }
        OrganizeMessage::Act(action) => files.act_on_plan(&ctx, action),
        OrganizeMessage::Finished {
            repo_id,
            undo,
            result,
        } => finish(model, &ctx, repo_id, undo, result),
    }
}

/// 移动或退回有结果了：弹出结果，重读目录、文件夹树和摘要。没做完（取消、出错）时去查计划，由计划对话框接着问。
fn finish(
    model: &mut ShellViewModel,
    ctx: &FileContext,
    repo_id: String,
    undo: bool,
    result: Result<OrganizeResult, String>,
) {
    model.files.organize.running.remove(&repo_id);
    model.files.end_left_running(&repo_id);
    let renamed = result
        .iter()
        .flat_map(|result| &result.moved)
        .map(|item| (item.path.clone(), item.new_path.clone()))
        .collect::<Vec<_>>();
    yield_files::settled(model, &repo_id, result.is_ok(), Some(&renamed));
    if ctx.repo_id.as_deref() != Some(repo_id.as_str()) {
        eprintln!("Nana 整理的结果回来时已经换了资源库：{repo_id}");
        return;
    }
    let files = &mut model.files;
    files.mutating = false;
    files.settle_mutation(result.is_ok());
    match result {
        Ok(result) => {
            for failure in &result.failures {
                eprintln!("Nana 整理有文件没有动：{}：{}", failure.path, failure.error);
            }
            files.move_renamed(&renamed);
            if matches!(
                result.status,
                OrganizePlanStatus::Running | OrganizePlanStatus::Undoing
            ) {
                files.check_organize_plans(&repo_id);
            } else {
                files.organize.notice = Some(finished_notice(result, undo));
                files.dialog = FileDialog::OrganizePlan;
            }
        }
        Err(error) => {
            // 取消不是出错，计划对话框会接着问。
            if error.contains("cancelled") {
                eprintln!("Nana 整理已取消：{error}");
            } else {
                files.note_error(format!("整理没有做完：{error}"));
            }
            files.check_organize_plans(&repo_id);
        }
    }
    if !ctx.is_virtual() {
        let path = files.current_path.clone();
        files.request_browse(ctx, &path);
    } else {
        files.note_rows_stale();
    }
    model.sidebar.reload_folder_tree(&repo_id);
    queue_snapshot_after_file_change(model, false);
}

fn finished_notice(result: OrganizeResult, undo: bool) -> OrganizeNotice {
    let mut failures = result
        .failures
        .iter()
        .take(SHOWN_FAILURES)
        .map(|failure| format!("{}：{}", failure.path, failure.error))
        .collect::<Vec<_>>();
    let hidden = result.failures.len().saturating_sub(SHOWN_FAILURES);
    if hidden > 0 {
        // 同一个原因的合起来说，几百个冲突也只有一两行。
        let mut reasons = HashMap::<&str, usize>::new();
        for failure in &result.failures[SHOWN_FAILURES..] {
            *reasons.entry(&failure.error).or_default() += 1;
        }
        let mut reasons = reasons.into_iter().collect::<Vec<_>>();
        reasons.sort_by(|left, right| right.1.cmp(&left.1).then(left.0.cmp(right.0)));
        let reasons = reasons
            .iter()
            .take(2)
            .map(|(reason, count)| format!("{reason}（{count} 个）"))
            .collect::<Vec<_>>();
        failures.push(format!("还有 {hidden} 个：{}", reasons.join("、")));
    }
    OrganizeNotice::Finished {
        can_undo: result.status == OrganizePlanStatus::Done
            && (undo && !result.failures.is_empty() || !undo && !result.moved.is_empty()),
        plan_id: result.plan_id,
        undo,
        moved: result.moved.len(),
        failures,
    }
}

#[cfg(test)]
#[path = "organize_tests.rs"]
mod tests;
