//! 插件提出的改动：列出「旧值 → 新值」请用户确认，确认了才由宿主执行，做完还能撤销。
//!
//! 一次只处理一组：前一组还没处理完时，新提出的一组不排队，说明写在提出它的界面上方。
//! 执行和撤销都在后端逐个核对现在的值，对不上的不动，原因列在对话框里。

use std::collections::{BTreeMap, BTreeSet};

use nana_ui::icons_tabler::PENCIL;
use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, computed, css, each, fields, signal, widget,
};
use nana_ui::runtime::{LengthSpec, ScrollAxes, ScrollView, SemanticColorRole, Stack};
use nana_ui::{ButtonKind, DialogSize};
use nana_ui_core::{SpacingStep, TextWeight};
use serde_json::Value;

use super::session::{Notice, UiCall};
use super::{PluginUiMessage, UiEffect};
use crate::backend::services::repository::{
    OperationAction, OperationOutcome, PluginUiAction, PluginUiActionKind, PluginUiActionsResult,
    PluginUiChange, PluginUiDone,
};
use crate::shell::field_labels::{field_label, field_text};
use crate::shell::files_view::style;
use crate::shell::operations;
use crate::shell::view_part_overlay::dialog::{DialogFrame, action, footer};
use crate::shell::view_part_overlay::session::Projected;
use crate::shell::{ShellMessage, ShellViewModel};

const SIZE: DialogSize = DialogSize::capped(640.0, 92.0);
/// 清单最高多少，超出滚动。
const LIST_HEIGHT: f32 = 320.0;

#[derive(Clone, Debug)]
pub enum ActionsMessage {
    Confirm,
    /// 不执行，或者看完结果关掉。
    Close,
    Undo,
    Applied {
        repo_id: String,
        result: Result<PluginUiActionsResult, String>,
    },
}

/// 正在处理的一组改动。
#[derive(Clone, Debug)]
struct Proposal {
    repo_id: String,
    plugin_id: String,
    plugin_name: String,
    actions: Vec<PluginUiAction>,
    stage: Stage,
    /// 整组没做成的原因，或者逐个的原因。
    failures: Vec<String>,
}

#[derive(Clone, Debug)]
enum Stage {
    Asking,
    Applying,
    Applied(Done),
    /// 正在撤销。
    Undoing(Done),
    /// 撤销了几处。
    Undone(usize),
}

/// 做成了的，和整组撤回去要用的操作记录。
#[derive(Clone, Debug)]
struct Done {
    count: usize,
    operation_id: Option<String>,
    /// 改过名或移动过，撤销前播放器要先放开文件。
    moves_files: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ActionsState {
    current: Option<Proposal>,
}

/// 有改动等着处理，对话框开着。
pub(in crate::shell) fn confirming(model: &ShellViewModel) -> bool {
    let active = model.workspace.active_repo_id.as_deref();
    let current = model.plugin_ui.actions.current.as_ref();
    current.is_some_and(|proposal| active == Some(proposal.repo_id.as_str()))
}

/// 插件提出一组改动。
pub(super) fn propose(model: &mut ShellViewModel, call: &UiCall, actions: Vec<PluginUiAction>) {
    if model.plugin_ui.actions.current.is_some() {
        eprintln!("Nana 上一组改动还没处理，插件 {} 的不接", call.plugin_id);
        let notice = Notice::new("先处理完上一组改动，再试一次。", false);
        model.plugin_ui.note(&call.target, Some(notice));
        return;
    }
    model.plugin_ui.actions.current = Some(Proposal {
        repo_id: call.repo_id.clone(),
        plugin_id: call.plugin_id.clone(),
        plugin_name: call.plugin_name.clone(),
        actions,
        stage: Stage::Asking,
        failures: Vec::new(),
    });
}

/// 换了资源库，上一个资源库的改动不再问。已经在执行的留到做完：期间换回去照常显示结果，没换回去就只记日志。
pub(super) fn settle(model: &mut ShellViewModel) {
    let active = model.workspace.active_repo_id.as_deref();
    let actions = &mut model.plugin_ui.actions;
    let left = |proposal: &Proposal| !proposal.busy() && active != Some(proposal.repo_id.as_str());
    if actions.current.as_ref().is_some_and(left) {
        actions.current = None;
    }
}

pub(super) fn reduce(model: &mut ShellViewModel, message: ActionsMessage) {
    let Some(proposal) = model.plugin_ui.actions.current.as_mut() else {
        if let ActionsMessage::Applied { result, .. } = message {
            eprintln!("Nana 插件改动做完时已经换了资源库：{result:?}");
        }
        return;
    };
    match message {
        ActionsMessage::Confirm if matches!(proposal.stage, Stage::Asking) => {
            proposal.stage = Stage::Applying;
            let effect = UiEffect::Apply {
                repo_id: proposal.repo_id.clone(),
                plugin_id: proposal.plugin_id.clone(),
                actions: proposal.actions.clone(),
            };
            model.plugin_ui.push_effect(effect);
        }
        ActionsMessage::Undo => {
            let Stage::Applied(done) = &proposal.stage else {
                return;
            };
            let (done, Some(operation_id)) = (done.clone(), done.operation_id.clone()) else {
                eprintln!("Nana 这组插件改动没有留下操作记录，不能撤销");
                return;
            };
            undo(model, done, operation_id);
        }
        ActionsMessage::Close if !proposal.busy() => model.plugin_ui.actions.current = None,
        ActionsMessage::Confirm | ActionsMessage::Close => {}
        ActionsMessage::Applied { repo_id, result } => {
            if repo_id != proposal.repo_id || !matches!(proposal.stage, Stage::Applying) {
                return;
            }
            let (operation_id, done, failures) = outcome(result);
            let start = proposal.actions.iter().rev();
            let start = start
                .map(|action| (action.asset_id.clone(), action.path.clone()))
                .collect();
            proposal.failures = failures;
            proposal.stage = Stage::Applied(Done {
                count: done.len(),
                operation_id,
                moves_files: done
                    .iter()
                    .any(|done| done.action.kind != PluginUiActionKind::UpdateMetadata),
            });
            refresh(model, &repo_id, start, &done);
        }
    }
}

/// 把整组交给操作记录去撤。现在不行时原因写在对话框里。
fn undo(model: &mut ShellViewModel, done: Done, operation_id: String) {
    let started = operations::start(
        model,
        OperationAction::Undo,
        operation_id,
        done.moves_files,
        BTreeSet::new(),
    );
    let Some(proposal) = model.plugin_ui.actions.current.as_mut() else {
        return;
    };
    match started {
        Ok(()) => proposal.stage = Stage::Undoing(done),
        Err(error) => {
            eprintln!("Nana 现在不撤销插件改动：{error}");
            proposal.failures = vec![error];
        }
    }
}

/// 一件事撤销完了：正是对话框里这一组时写上结果。列表和详情由操作记录统一重读。
pub(in crate::shell) fn undone(
    model: &mut ShellViewModel,
    repo_id: &str,
    operation_id: &str,
    result: &Result<OperationOutcome, String>,
) {
    let current = model.plugin_ui.actions.current.as_mut();
    let Some(proposal) = current.filter(|proposal| proposal.repo_id == repo_id) else {
        return;
    };
    let Stage::Undoing(done) = &proposal.stage else {
        return;
    };
    if done.operation_id.as_deref() != Some(operation_id) {
        return;
    }
    let (count, failures) = match result {
        Ok(outcome) => {
            let failures = outcome.failures.iter();
            let failures = failures.map(|failure| format!("{}：{}", failure.path, failure.error));
            (outcome.changed, failures.collect())
        }
        Err(error) => (0, vec![error.clone()]),
    };
    proposal.failures = failures;
    proposal.stage = Stage::Undone(count);
}

fn outcome(
    result: Result<PluginUiActionsResult, String>,
) -> (Option<String>, Vec<PluginUiDone>, Vec<String>) {
    match result {
        Ok(result) => {
            for failure in &result.failures {
                eprintln!("Nana 插件改动有一处没成：{failure}");
            }
            (result.operation_id, result.done, result.failures)
        }
        Err(error) => {
            eprintln!("Nana 插件改动执行失败：{error}");
            (None, Vec::new(), vec![error])
        }
    }
}

/// 改完以后：换了位置的行和正在看的文件跟到新路径，再重读列表、详情和摘要。
///
/// `start` 是每个素材（按动作里的编号）动手以前的路径。一个素材可以先改名再移动，几个素材还能互换名字，
/// 所以只取每个素材的起点和终点，全部一次换上，不逐步跟。
fn refresh(
    model: &mut ShellViewModel,
    repo_id: &str,
    start: BTreeMap<String, String>,
    done: &[PluginUiDone],
) {
    if done.is_empty() {
        return;
    }
    // 两个资源库里可能有路径和编号都一样的文件，别动现在这个的。换回去时会重新读。
    if model.workspace.active_repo_id.as_deref() != Some(repo_id) {
        eprintln!("Nana 插件改动做完时已经换了资源库，不重读：{repo_id}");
        return;
    }
    let ends = done
        .iter()
        .map(|done| (done.action.asset_id.as_str(), done))
        .collect::<BTreeMap<_, _>>();
    let moved = ends
        .iter()
        .filter_map(|(asset_id, done)| Some((start.get(*asset_id)?.clone(), done.path.clone())))
        .filter(|(from, to)| from != to)
        .collect::<Vec<_>>();
    model.files.move_renamed(&moved);
    let open = model.inspect.target_path.as_ref();
    let followed = moved.iter().find(|(from, _)| Some(from) == open);
    if let Some((_, to)) = followed {
        model.inspect.target_path = Some(to.clone());
    }
    model.reload_after_mutation(repo_id);
    model.sidebar.query_active_smart_folder();
    // 非本地资源库改路径会换素材编号，详情用新的重读。
    let current = model.inspect.current_asset_id();
    let current = current.and_then(|current| {
        let touched = done
            .iter()
            .rev()
            .find(|done| current == done.action.asset_id || current == done.asset_id);
        touched.map(|done| done.asset_id.clone())
    });
    if let Some(asset_id) = current {
        model
            .inspect
            .queue_refresh_asset(repo_id.to_string(), asset_id);
    }
}

impl Proposal {
    fn busy(&self) -> bool {
        matches!(self.stage, Stage::Applying | Stage::Undoing(_))
    }
}

/// 清单里的一行。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Line {
    at: usize,
    title: String,
    detail: String,
    failed: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct ActionsView {
    title: String,
    summary: String,
    lines: Vec<Line>,
    busy: bool,
    asking: bool,
    can_undo: bool,
}

impl ActionsView {
    fn project(model: &ShellViewModel) -> Option<Self> {
        let proposal = model.plugin_ui.actions.current.as_ref()?;
        let asking = matches!(proposal.stage, Stage::Asking | Stage::Applying);
        let summary = match &proposal.stage {
            Stage::Asking => format!("共 {} 处改动，确认后才会执行。", proposal.actions.len()),
            Stage::Applying => "正在执行...".into(),
            Stage::Undoing(_) => "正在撤销...".into(),
            Stage::Applied(done) => settled("改好", done.count, proposal.failures.len()),
            Stage::Undone(count) => settled("撤销", *count, proposal.failures.len()),
        };
        let mut lines: Vec<Line> = Vec::new();
        for failure in &proposal.failures {
            push(&mut lines, "没有做成".into(), failure.clone(), true);
        }
        if asking {
            for action in &proposal.actions {
                for change in &action.changes {
                    push(
                        &mut lines,
                        action.name.clone(),
                        describe(action, change),
                        false,
                    );
                }
            }
        }
        Some(Self {
            title: format!("{} 想要修改素材", proposal.plugin_name),
            summary,
            lines,
            busy: proposal.busy(),
            asking,
            can_undo: matches!(&proposal.stage, Stage::Applied(done) if done.operation_id.is_some()),
        })
    }
}

fn push(lines: &mut Vec<Line>, title: String, detail: String, failed: bool) {
    lines.push(Line {
        at: lines.len(),
        title,
        detail,
        failed,
    });
}

fn settled(what: &str, done: usize, failed: usize) -> String {
    if failed == 0 {
        format!("已{what} {done} 处。")
    } else {
        format!("已{what} {done} 处，{failed} 处没有做成。")
    }
}

/// 「标题：旧 → 新」。
fn describe(action: &PluginUiAction, change: &PluginUiChange) -> String {
    let label = match action.kind {
        PluginUiActionKind::UpdateMetadata => field_label(&change.field),
        PluginUiActionKind::Rename => "名称",
        PluginUiActionKind::Move => "文件夹",
    };
    let shown = |value: &Value| {
        let text = field_text(&change.field, value);
        match (text.is_empty(), action.kind) {
            // 对象没有短文字，写成 JSON 也要让用户看到改了什么。
            _ if has_object(value) => value.to_string(),
            (false, _) => text,
            (true, PluginUiActionKind::Move) => "根目录".into(),
            (true, _) => "空".into(),
        }
    };
    format!(
        "{label}：{} → {}",
        shown(&change.before),
        shown(&change.after)
    )
}

/// 值里任一层有对象。
fn has_object(value: &Value) -> bool {
    match value {
        Value::Object(_) => true,
        Value::Array(items) => items.iter().any(has_object),
        _ => false,
    }
}

fn send(message: ActionsMessage) -> ShellMessage {
    ShellMessage::PluginUi(PluginUiMessage::Actions(message))
}

/// 确认和结果用同一个对话框：先列改动，做完换成结果和「撤销」。
pub(in crate::shell) fn actions_dialog(model: &ShellViewModel) -> Option<AnyView> {
    let first = ActionsView::project(model)?;
    let view = signal(first);
    Projected::register(view, ActionsView::project);
    let busy = move || view.with(|view| view.busy);
    let summary = widget(style::text(
        "",
        12.0,
        TextWeight::Regular,
        SemanticColorRole::Muted,
        18.6,
    ))
    .prop::<String, fields::text::value>(move || view.with(|view| view.summary.clone()))
    .key("plugin-actions-summary");
    let body = widget(
        Stack::column(0.0)
            .gap_step(SpacingStep::Lg)
            .width(LengthSpec::Fill),
    )
    .children((summary, list(view)));
    // 左边的按钮：问的时候是取消，做完是撤销；右边的：执行，做完是完成。
    let left = action(
        move || view.with(|view| if view.asking { "取消" } else { "撤销" }.to_string()),
        ButtonKind::Ghost,
        move || view.with(|view| view.busy || !(view.asking || view.can_undo)),
        "plugin-actions-secondary",
        move || {
            let asking = view.with_untracked(|view| view.asking);
            send(if asking {
                ActionsMessage::Close
            } else {
                ActionsMessage::Undo
            })
        },
    );
    let right = action(
        move || view.with(|view| if view.asking { "执行" } else { "完成" }.to_string()),
        ButtonKind::Primary,
        busy,
        "plugin-actions-primary",
        move || {
            let asking = view.with_untracked(|view| view.asking);
            send(if asking {
                ActionsMessage::Confirm
            } else {
                ActionsMessage::Close
            })
        },
    );
    Some(
        DialogFrame::new(
            "plugin-actions-dialog",
            move || view.with(|view| view.title.clone()),
            || send(ActionsMessage::Close),
        )
        .size(SIZE)
        .title_icon(PENCIL)
        .busy(busy)
        .dialog(body, footer(None, vec![left, right])),
    )
}

/// 每处改动一行：上面是素材名，下面是「字段：旧 → 新」。
fn list(view: Signal<ActionsView>) -> AnyView {
    let rows = each(
        computed(move || view.with(|view| view.lines.clone())),
        Line::clone,
        |line| {
            let role = if line.failed {
                SemanticColorRole::Danger
            } else {
                SemanticColorRole::Muted
            };
            widget(
                Stack::column(0.0)
                    .width(LengthSpec::Fill)
                    .min_width(LengthSpec::Px(0.0)),
            )
            .children((
                widget(style::text(
                    line.title,
                    13.0,
                    TextWeight::Medium,
                    SemanticColorRole::Text,
                    19.5,
                )),
                widget(style::text(
                    line.detail,
                    12.0,
                    TextWeight::Regular,
                    role,
                    18.0,
                )),
            ))
            .into_any()
        },
    )
    .css(css! { gap: theme(space-md); })
    .key("plugin-actions-lines");
    widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.width = Some(LengthSpec::Fill);
        layout.max_height = Some(LengthSpec::Px(LIST_HEIGHT));
        layout.min_height = Some(LengthSpec::Px(0.0));
    }))
    .visible(move || view.with(|view| !view.lines.is_empty()))
    .key("plugin-actions-scroll")
    .children((rows,))
    .into_any()
}
