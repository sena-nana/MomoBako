//! 插件提出的改动：列出「旧值 → 新值」请用户确认，确认了才由宿主执行，做完还能撤销。
//!
//! 一次只处理一组：前一组还没处理完时，新提出的一组不排队，说明写在提出它的界面上方。
//! 执行和撤销都在后端逐个核对现在的值，对不上的不动，原因列在对话框里。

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
    PluginUiAction, PluginUiActionKind, PluginUiActionsResult, PluginUiChange, PluginUiDone,
};
use crate::shell::field_labels::{field_label, field_text};
use crate::shell::files_view::style;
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
    Undone {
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
    Applied(Vec<PluginUiDone>),
    Undoing,
    /// 撤销了几处。
    Undone(usize),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ActionsState {
    current: Option<Proposal>,
}

/// 有改动等着处理，对话框开着。
pub(in crate::shell) fn confirming(model: &ShellViewModel) -> bool {
    model.plugin_ui.actions.current.is_some()
}

/// 插件提出一组改动。
pub(super) fn propose(model: &mut ShellViewModel, call: &UiCall, actions: Vec<PluginUiAction>) {
    if confirming(model) {
        eprintln!("Nana 上一组改动还没处理，插件 {} 的不接", call.plugin_id);
        let notice = Notice::new("先处理完上一组改动，再试一次。", false);
        model.plugin_ui.note(call.ui, Some(notice));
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

/// 换了资源库，上一个资源库的改动不再问。已经在执行的照常执行完，结果只记日志。
pub(super) fn settle(model: &mut ShellViewModel) {
    let active = model.workspace.active_repo_id.as_deref();
    let actions = &mut model.plugin_ui.actions;
    let left = |proposal: &Proposal| active != Some(proposal.repo_id.as_str());
    if actions.current.as_ref().is_some_and(left) {
        actions.current = None;
    }
}

pub(super) fn reduce(model: &mut ShellViewModel, message: ActionsMessage) {
    let Some(proposal) = model.plugin_ui.actions.current.as_mut() else {
        if let ActionsMessage::Applied { result, .. } | ActionsMessage::Undone { result, .. } =
            message
        {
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
            let done = done.clone();
            let effect = UiEffect::Undo {
                repo_id: proposal.repo_id.clone(),
                done,
            };
            proposal.stage = Stage::Undoing;
            model.plugin_ui.push_effect(effect);
        }
        ActionsMessage::Close if !proposal.busy() => model.plugin_ui.actions.current = None,
        ActionsMessage::Confirm | ActionsMessage::Close => {}
        ActionsMessage::Applied { repo_id, result } => {
            if repo_id != proposal.repo_id || !matches!(proposal.stage, Stage::Applying) {
                return;
            }
            let (done, failures) = outcome(result, "插件改动执行");
            proposal.failures = failures;
            proposal.stage = Stage::Applied(done.clone());
            refresh(model, &repo_id, done.iter().map(|done| &done.action), false);
        }
        ActionsMessage::Undone { repo_id, result } => {
            if repo_id != proposal.repo_id || !matches!(proposal.stage, Stage::Undoing) {
                return;
            }
            let (done, failures) = outcome(result, "插件改动撤销");
            proposal.failures = failures;
            proposal.stage = Stage::Undone(done.len());
            refresh(model, &repo_id, done.iter().map(|done| &done.action), true);
        }
    }
}

fn outcome(
    result: Result<PluginUiActionsResult, String>,
    what: &str,
) -> (Vec<PluginUiDone>, Vec<String>) {
    match result {
        Ok(result) => {
            for failure in &result.failures {
                eprintln!("Nana {what}有一处没成：{failure}");
            }
            (result.done, result.failures)
        }
        Err(error) => {
            eprintln!("Nana {what}失败：{error}");
            (Vec::new(), vec![error])
        }
    }
}

/// 改完以后：换了位置的行和正在看的文件跟到新路径，再重读列表、详情和摘要。
fn refresh<'a>(
    model: &mut ShellViewModel,
    repo_id: &str,
    actions: impl Iterator<Item = &'a PluginUiAction>,
    undo: bool,
) {
    let mut touched = Vec::new();
    let mut moved = Vec::new();
    for action in actions {
        touched.push(action.asset_id.as_str());
        if let Some(target) = target_path(action) {
            let pair = (action.path.clone(), target);
            moved.push(if undo { (pair.1, pair.0) } else { pair });
        }
    }
    if touched.is_empty() {
        return;
    }
    // 一个素材先改名再移动是两步，逐步跟；撤销的结果已经是从后往前排的。
    for pair in &moved {
        model.files.move_renamed(std::slice::from_ref(pair));
        if model.inspect.target_path.as_deref() == Some(pair.0.as_str()) {
            model.inspect.target_path = Some(pair.1.clone());
        }
    }
    model.reload_after_mutation(repo_id);
    model.sidebar.query_active_smart_folder();
    let current = model.inspect.current_asset_id().map(str::to_string);
    if let Some(asset_id) = current.filter(|current| touched.contains(&current.as_str())) {
        let repo_id = repo_id.to_string();
        model.inspect.queue_refresh_asset(repo_id, asset_id);
    }
}

/// 改名和移动以后的路径，改元数据时为空。
fn target_path(action: &PluginUiAction) -> Option<String> {
    let after = action.changes.first()?.after.as_str()?;
    let (directory, file) = action.path.rsplit_once('/').unwrap_or(("", &action.path));
    let (directory, file) = match action.kind {
        PluginUiActionKind::UpdateMetadata => return None,
        PluginUiActionKind::Move => (after, file.to_string()),
        PluginUiActionKind::Rename => {
            let extension = file
                .rsplit_once('.')
                .filter(|(stem, _)| !stem.is_empty())
                .map(|(_, extension)| format!(".{extension}"))
                .unwrap_or_default();
            (directory, format!("{after}{extension}"))
        }
    };
    Some(if directory.is_empty() {
        file
    } else {
        format!("{directory}/{file}")
    })
}

impl Proposal {
    fn busy(&self) -> bool {
        matches!(self.stage, Stage::Applying | Stage::Undoing)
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
            Stage::Undoing => "正在撤销...".into(),
            Stage::Applied(done) => settled("改好", done.len(), proposal.failures.len()),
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
            can_undo: matches!(&proposal.stage, Stage::Applied(done) if !done.is_empty()),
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
            (false, _) => text,
            (true, PluginUiActionKind::Move) => "根目录".into(),
            // 对象没有短文字，写成 JSON 也要让用户看到改了什么。
            (true, _) if value.is_object() => value.to_string(),
            (true, _) => "空".into(),
        }
    };
    format!(
        "{label}：{} → {}",
        shown(&change.before),
        shown(&change.after)
    )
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
