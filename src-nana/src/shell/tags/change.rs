//! 改名、合并和删除标签：动手以前先看会改掉什么（[`ChangeCard`]），再交给长任务 `momobako.tag.change`。
//!
//! 长任务跑着时可以离开这一页、换资源库，回来还接得上：自己发起的记在 [`ChangeState::running`]，不随换库清掉。
//! 列表里「没做完的」把正在跑的也算在里面，后端分不清，这里分（[`standing`]）：自己正跑着的、别的程序正跑着的
//! 是「正在改」，其余才是停下了，要给「再写一次」和「整个撤掉」。

use std::collections::BTreeSet;

use crate::backend::services::mutsuki_runner::PROTOCOL_TAG_CHANGE;
use crate::backend::services::repository::{
    AssetSummary, TagChangePreviewRequest, TagChangeRequest, TaskProgressSnapshot,
    UnfinishedTagChange,
};

use super::super::inspect::refresh_asset::selected_asset_id;
use super::super::status::FailureSource;
use super::super::{ShellMessage, ShellViewModel};
use super::{
    Changed, Done, Previewed, TagEditing, TagField, TagsEffect, TagsMessage, tags_message,
};

#[derive(Clone, Debug)]
pub enum ChangeMessage {
    /// 要把 `from` 并进 `into`；没有 `into` 是删掉。先看会改掉什么。
    Ask {
        from: String,
        into: Option<String>,
    },
    Previewed {
        ask: u64,
        result: Previewed,
    },
    /// 反过来，留另一个。
    Swap,
    Dismiss,
    Confirm,
    Finished {
        request: TagChangeRequest,
        result: Changed,
    },
    /// 接着做停下的那一次。
    Retry(String),
    /// 停下的那一次整个撤掉。
    Abandon(String),
    /// 撤刚做成的那一件。
    UndoDone,
}

pub(crate) fn change_message(message: ChangeMessage) -> ShellMessage {
    tags_message(TagsMessage::Change(message))
}

/// 动手以前的那张卡片。
#[derive(Clone, Debug)]
pub(crate) struct ChangeCard {
    pub from: String,
    /// 空的是删掉。
    pub into: Option<String>,
    ask: u64,
    /// 还没算好时没有。
    pub preview: Option<Previewed>,
}

/// 自己发起、还没回来的一次。
#[derive(Clone, Debug)]
struct Running {
    request: TagChangeRequest,
    /// 做的是什么：前面加「正在」或「刚」，做成了后面接「，改了几项」。
    says: String,
}

/// 停下的一次，上一回改成了几项。只有这次开着软件时做的才知道。
#[derive(Clone, Debug)]
struct Wrote {
    change_id: String,
    changed: usize,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ChangeState {
    card: Option<ChangeCard>,
    asks: u64,
    running: Vec<Running>,
    wrote: Vec<Wrote>,
    /// 自己那几次在任务列表里的编号，免得刚做完还挂在列表上时当成别人的。
    own_tasks: BTreeSet<String>,
    /// 上次看时别的程序正在改。
    others: bool,
}

impl ChangeState {
    /// 换了资源库：卡片收掉，跑着的留着。
    pub(super) fn left_repository(self) -> Self {
        Self {
            card: None,
            asks: self.asks.wrapping_add(1),
            ..self
        }
    }

    pub(crate) fn card(&self) -> Option<&ChangeCard> {
        self.card.as_ref()
    }

    fn running_in(&self, repo_id: &str) -> impl Iterator<Item = &Running> {
        let running = self.running.iter();
        running.filter(move |run| run.request.repo_id == repo_id)
    }

    /// 最近一次问会改掉什么的编号，场景和测试按它交回结果。
    #[cfg(any(test, feature = "acceptance"))]
    pub(in crate::shell) fn ask_id(&self) -> u64 {
        self.asks
    }
}

/// 没做完的一次现在怎么样。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Standing {
    Running,
    /// 停下了：取消了、断电了，或者有几处没写进去。
    Stopped,
}

/// 任务列表里正跑着的标签修改。
fn tasks(model: &ShellViewModel) -> impl Iterator<Item = &TaskProgressSnapshot> {
    let tasks = model.task_progress.iter();
    tasks.filter(|task| task.protocol_id == PROTOCOL_TAG_CHANGE)
}

/// 别的程序（插件、命令行）正在改标签。
fn others_running(model: &ShellViewModel) -> bool {
    let state = &model.tags.change;
    state.running.is_empty() && tasks(model).any(|task| !state.own_tasks.contains(&task.task_id))
}

pub(crate) fn standing(model: &ShellViewModel, change: &UnfinishedTagChange) -> Standing {
    let repo_id = model.workspace.active_repo_id.as_deref();
    let mut own = model.tags.change.running_in(repo_id.unwrap_or_default());
    let mine = own.any(|run| {
        let request = &run.request;
        request.change_id.as_ref() == Some(&change.change_id)
            || (request.from == change.from && request.into == change.into)
    });
    if mine || others_running(model) {
        Standing::Running
    } else {
        Standing::Stopped
    }
}

/// 眼前这个资源库里正有标签在改，先不开始下一次。
pub(crate) fn busy(model: &ShellViewModel) -> bool {
    let repo_id = model.workspace.active_repo_id.as_deref();
    let state = &model.tags.change;
    state
        .running_in(repo_id.unwrap_or_default())
        .next()
        .is_some()
        || others_running(model)
}

/// 一次合并或删除做的是什么。
fn describe(from: &[String], into: Option<&str>) -> String {
    let names = from.join("、");
    match into {
        Some(into) => format!("把「{names}」并进「{into}」"),
        None => format!("删掉「{names}」"),
    }
}

/// 正在做的那一次怎么说，和写到第几项。别的程序做的，只有列表里有才知道是哪个。
pub(crate) fn progress(model: &ShellViewModel) -> Option<String> {
    if !busy(model) {
        return None;
    }
    let repo_id = model.workspace.active_repo_id.as_deref();
    let own = model
        .tags
        .change
        .running_in(repo_id.unwrap_or_default())
        .next()
        .map(|run| run.says.clone());
    let listed = || {
        let change = model.tags.unfinished().first()?;
        Some(describe(&change.from, change.into.as_deref()))
    };
    let says = own.or_else(listed).unwrap_or_else(|| "改标签".into());
    let written = tasks(model).find_map(|task| Some((task.current?, task.total?)));
    Some(match written {
        Some((current, total)) if total > 0 => format!("正在{says}，写了 {current} / {total}"),
        _ => format!("正在{says}"),
    })
}

/// 停下来、该在右边说清楚的那一次：没有选着标签，或者选着的正是它的旧名字或新名字。
pub(crate) fn stuck(model: &ShellViewModel) -> Option<&UnfinishedTagChange> {
    let selected = model.tags.selected();
    model.tags.unfinished().iter().find(|change| {
        let about = selected.is_none_or(|name| {
            change.from.iter().any(|from| from == name) || change.into.as_deref() == Some(name)
        });
        about && standing(model, change) == Standing::Stopped
    })
}

/// 停下的那一次还差什么。素材全改好了才轮到条件和标签组，它们写好了才轮到监视规则。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Left {
    /// 几项素材。
    Assets(usize),
    /// 素材都好了，条件、标签组和动作没写进去。它们一起写，要么都成要么都不成。
    Records,
    /// 几条监视规则。
    Rules(usize),
    /// 素材都好了，后面的还没轮到。
    Rest,
}

/// 条件和标签组那几样怎么说。删标签时条件留着原名，不算在里面。
pub(crate) fn records(change: &UnfinishedTagChange) -> &'static str {
    match change.into {
        Some(_) => "条件和标签组",
        None => "标签组和动作",
    }
}

/// 说得出原因的照原因，没有时看旧名字还有几项在用。没写成的里面，素材有编号，监视规则只有盯着的位置，
/// 条件和标签组两样都没有。
pub(crate) fn left(model: &ShellViewModel, change: &UnfinishedTagChange) -> Left {
    let failures = &change.failures;
    let assets = failures.iter().filter(|item| !item.asset_id.is_empty());
    let rules = failures.iter().filter(|item| !item.path.is_empty());
    let used = change.from.iter().filter_map(|name| model.tags.tag(name));
    match (assets.count(), rules.count()) {
        (0, 0) if !failures.is_empty() => Left::Records,
        (0, 0) => match used.map(|tag| tag.count).sum() {
            0 => Left::Rest,
            used => Left::Assets(used),
        },
        (0, rules) => Left::Rules(rules),
        (assets, _) => Left::Assets(assets),
    }
}

/// 上一回改成了几项。
pub(crate) fn wrote_count(model: &ShellViewModel, change_id: &str) -> Option<usize> {
    let mut wrote = model.tags.change.wrote.iter();
    let wrote = wrote.find(|wrote| wrote.change_id == change_id)?;
    Some(wrote.changed)
}

/// 停下的那一次里没写成的素材。
pub(crate) fn failed_assets(model: &ShellViewModel) -> impl Iterator<Item = &AssetSummary> {
    let repo_id = model.workspace.active_repo_id.as_deref();
    let failures = stuck(model).map(|change| &change.failures);
    let assets = model.library.assets_of(repo_id.unwrap_or_default());
    assets.filter(move |asset| {
        failures.is_some_and(|failures| failures.iter().any(|item| item.asset_id == asset.asset_id))
    })
}

pub(super) fn reduce(model: &mut ShellViewModel, message: ChangeMessage) {
    match message {
        ChangeMessage::Ask { from, into } => ask(model, from, into),
        ChangeMessage::Previewed { ask, result } => {
            let card = model.tags.change.card.as_mut();
            match card.filter(|card| card.ask == ask) {
                Some(card) => {
                    if let Err(error) = &result {
                        eprintln!("Nana 算不出改标签会动到哪些：{error}");
                    }
                    card.preview = Some(result);
                }
                None => eprintln!("Nana 丢掉过期的改动预览：第 {ask} 次"),
            }
        }
        ChangeMessage::Swap => {
            let card = model.tags.change.card.take();
            if let Some((into, from)) = card.and_then(|card| Some((card.from, card.into?))) {
                ask(model, from, Some(into));
            }
        }
        ChangeMessage::Dismiss => model.tags.change.card = None,
        ChangeMessage::Confirm => {
            let Some(card) = model.tags.change.card.clone() else {
                eprintln!("Nana 改标签的卡片已经收起来了");
                return;
            };
            let from = vec![card.from];
            let says = describe(&from, card.into.as_deref());
            // 卡片就是问过了。
            start(model, from, (card.into, true), None, says);
        }
        ChangeMessage::Finished { request, result } => finished(model, request, result),
        ChangeMessage::Retry(change_id) => {
            let mut unfinished = model.tags.unfinished().iter();
            let Some(change) = unfinished.find(|change| change.change_id == change_id) else {
                eprintln!("Nana 要接着做的那一次已经没有了：{change_id}");
                model.reload_tags();
                return;
            };
            let (from, into) = (change.from.clone(), change.into.clone());
            let says = describe(&from, into.as_deref());
            start(model, from, (into, true), Some(change_id), says);
        }
        ChangeMessage::Abandon(change_id) => {
            let mut unfinished = model.tags.unfinished().iter();
            let change = unfinished.find(|change| change.change_id == change_id);
            match change.map(|change| change.operation_id.clone()) {
                Some(operation_id) => super::undo(model, operation_id),
                None => {
                    eprintln!("Nana 要撤掉的那一次已经没有了：{change_id}");
                    model.reload_tags();
                }
            }
        }
        ChangeMessage::UndoDone => {
            let done = model.tags.done.clone();
            match done.and_then(|done| done.operation_id) {
                Some(operation_id) => super::undo(model, operation_id),
                None => eprintln!("Nana 没有刚做的标签修改可以撤"),
            }
        }
    }
}

/// 摆出卡片，问后端会改掉什么。
fn ask(model: &mut ShellViewModel, from: String, into: Option<String>) {
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        eprintln!("Nana 没有打开资源库，不改标签");
        return;
    };
    if into.as_ref() == Some(&from) {
        return;
    }
    if refuse_busy(model) {
        return;
    }
    let state = &mut model.tags;
    state.editing = None;
    state.old_name.close();
    let change = &mut state.change;
    change.asks = change.asks.wrapping_add(1);
    change.card = Some(ChangeCard {
        from: from.clone(),
        into: into.clone(),
        ask: change.asks,
        preview: None,
    });
    state.effects.push(TagsEffect::Preview {
        request: TagChangePreviewRequest {
            repo_id,
            from: vec![from],
            into,
        },
        ask: change.asks,
    });
}

/// 正有一次在改时说一声，不开始。
fn refuse_busy(model: &mut ShellViewModel) -> bool {
    let busy = busy(model);
    if busy {
        eprintln!("Nana 上一次改标签还没做完，不开始下一次");
        let message = "正在改别的标签，改完再来".to_string();
        model.status.warn(FailureSource::Tags, message);
    }
    busy
}

/// 名字打好了。已经有这个标签时是合并，先给卡片；别的先问后端是不是旧名字（[`super::old_name`]）。
/// 现在改不了时打的字留着。
pub(super) fn rename(model: &mut ShellViewModel, name: String, typed: String) {
    if settled_name(model, &name, &typed) {
        return;
    }
    if !refuse_busy(model) {
        let place = super::old_name::Place::Rename(name);
        super::old_name::ask(model, place, typed);
    }
}

/// 标签 `name` 要叫 `typed`，不用改名就有着落的在这里办完：没有变的收起来；已经有这个标签的是合并，用它原来的
/// 写法摆出卡片，让用户看过再动。只改自己的大小写仍是改名。返回办没办完。
pub(super) fn settled_name(model: &mut ShellViewModel, name: &str, typed: &str) -> bool {
    if typed.is_empty() || typed == name {
        super::forget_draft(model, TagField::Name, name);
        let editing = TagEditing {
            field: TagField::Name,
            of: name.to_string(),
        };
        if model.tags.editing == Some(editing) {
            model.tags.editing = None;
        }
        return true;
    }
    let known = model.tags.same_tag(typed).map(|tag| tag.name.clone());
    let Some(known) = known.filter(|known| known != name) else {
        return false;
    };
    ask(model, name.to_string(), Some(known));
    true
}

/// 新名字能用，开始改名。
pub(super) fn rename_to(model: &mut ShellViewModel, name: String, typed: String) {
    let says = format!("把「{name}」改名叫「{typed}」");
    start(model, vec![name], (Some(typed), false), None, says);
}

/// 交给长任务。`merge` 是问过用户要并过去的，没问过时后端碰到已经有的标签不动手。`change_id` 有时是接着做没做完的那一次。
fn start(
    model: &mut ShellViewModel,
    from: Vec<String>,
    (into, merge): (Option<String>, bool),
    change_id: Option<String>,
    says: String,
) {
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        eprintln!("Nana 没有打开资源库，不改标签");
        return;
    };
    if refuse_busy(model) {
        return;
    }
    for name in &from {
        super::forget_draft(model, TagField::Name, name);
    }
    let request = TagChangeRequest {
        repo_id,
        from,
        into,
        merge,
        change_id,
    };
    let state = &mut model.tags;
    state.change.card = None;
    state.editing = None;
    state.done = None;
    state.change.running.push(Running {
        request: request.clone(),
        says,
    });
    state.effects.push(TagsEffect::Run(request));
}

/// 做完了，或者停下了。停下的也已经改了一部分，照样重读。
fn finished(model: &mut ShellViewModel, request: TagChangeRequest, result: Changed) {
    let running = &mut model.tags.change.running;
    let index = running.iter().position(|run| run.request == request);
    let says = index
        .map(|index| running.remove(index).says)
        .unwrap_or_default();
    let repo_id = &request.repo_id;
    match &result {
        Ok(response) => {
            for failure in &response.failures {
                eprintln!("Nana 标签有一处没改成：{}：{}", failure.path, failure.error);
            }
            let wrote = &mut model.tags.change.wrote;
            if let Some(change_id) = response.change_id.clone() {
                wrote.retain(|item| item.change_id != change_id);
                let changed = response.changed;
                wrote.push(Wrote { change_id, changed });
            }
        }
        Err(error) if error.contains("cancelled") => {
            eprintln!("Nana 改标签取消了，停在哪算哪：{error}")
        }
        Err(error) => {
            let message = format!("标签没有改完：{error}");
            model.status.fail(FailureSource::Tags, message);
        }
    }
    if model.workspace.active_repo_id.as_ref() != Some(repo_id) {
        eprintln!("Nana 标签改完时已经换了资源库，回去时再读：{repo_id}");
        return;
    }
    let state = &mut model.tags;
    if let Ok(response) = &result
        && response.change_id.is_none()
    {
        state.done = Some(Done {
            says: format!("刚{says}，改了 {} 项", response.changed),
            operation_id: response.operation_id.clone(),
        });
    }
    // 旧名字没有了，接着看新的那个。
    let selected = state.selected.clone();
    if selected.is_some_and(|name| request.from.contains(&name)) && result.is_ok() {
        state.choose(repo_id, request.into.clone());
    }
    reread(model, repo_id);
}

/// 很多素材的标签变了，还有条件、规则和动作：看得见的都重读。正在看的素材读回新的版本号，没存的改动并进去。
fn reread(model: &mut ShellViewModel, repo_id: &str) {
    let current = model.inspect.current_asset_id();
    let current = current.or(selected_asset_id(&model.files));
    if let Some(asset_id) = current.map(str::to_string) {
        model
            .inspect
            .queue_refresh_asset(repo_id.to_string(), asset_id);
    }
    super::super::operations::reread(model, repo_id, false);
    super::reread_records(model, repo_id, None);
}

/// 归约结束：记下自己那几次的任务编号；别的程序改完了标签，这边重读。
pub(super) fn follow_task(model: &mut ShellViewModel) {
    let ids = tasks(model)
        .map(|task| task.task_id.clone())
        .collect::<BTreeSet<_>>();
    let state = &mut model.tags.change;
    if ids.is_empty() && state.running.is_empty() {
        state.own_tasks.clear();
    } else if !state.running.is_empty() {
        state.own_tasks.extend(ids);
    }
    let others = others_running(model);
    let before = std::mem::replace(&mut model.tags.change.others, others);
    if before && !others {
        if let Some(repo_id) = model.workspace.active_repo_id.clone() {
            reread(model, &repo_id);
        }
    }
}
