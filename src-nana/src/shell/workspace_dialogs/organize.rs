//! 整理对话框和整理计划对话框。
//!
//! 整理对话框：选模板、改新位置，按会移动、冲突、缺字段分开看每个文件去哪；有问题的留在原处，不挡住其余文件。
//! 预览列表是虚拟列表，几千个文件只建看得见的那些行。计划对话框问没做完的整理继续还是退回，也说做完的结果。

use std::sync::Arc;

use nana_ui::icons_tabler::{ALERT_TRIANGLE, ARROW_RIGHT};
use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, computed, each_virtual, fields, signal, widget,
};
use nana_ui::runtime::{
    AlignSpec, IconGlyph, LengthSpec, RadiusTier, ScrollAxes, ScrollView, SegmentedControl,
    SegmentedOption, SegmentedOptionChosen, SelectionChrome, SemanticColorRole, Stack,
};
use nana_ui::{ButtonKind, DialogSize};
use nana_ui_core::{SpacingStep, TextWeight};

use super::file_message;
use crate::backend::services::repository::{
    OrganizePlanAction, OrganizePlanStatus, OrganizePreviewStatus,
};
use crate::shell::files::organize::{OrganizeFilter, OrganizeNotice, OrganizeRow, OrganizeState};
use crate::shell::files::{FileDialog, FilesMessage, OrganizeMessage};
use crate::shell::files_view::style;
use crate::shell::view_part_overlay::dialog::{
    Choices, DialogFrame, MODAL_CARD, action, error_line, footer, paragraph, select_field,
    text_field, wrapping_text,
};
use crate::shell::view_part_overlay::session::{Draft, Projected};
use crate::shell::{ShellMessage, ShellViewModel};
use crate::theme_map::tiers::{self, Edge};

const SIZE: DialogSize = DialogSize::capped(900.0, 92.0);
/// 模板下拉的宽度，其余给新位置。
const TEMPLATE_WIDTH: f32 = 280.0;
/// 预览列表最高多少，超出滚动。
const LIST_HEIGHT: f32 = 322.0;
/// 一行的估计高度：一行字加上下内边距和一根发丝线。带原因的行更高，按内容量。
const ROW_HEIGHT: f32 = 38.0;
/// 状态列的宽度。
const STATUS_WIDTH: f32 = 86.0;
/// 自己写新位置时下拉框的值。
const CUSTOM: &str = "";

fn send(message: OrganizeMessage) -> ShellMessage {
    file_message(FilesMessage::Organize(message))
}

/// 对话框要显示的东西。「新位置」的草稿不在这里。
#[derive(Clone, Debug, PartialEq)]
struct OrganizeView {
    title: String,
    template: String,
    choices: Choices,
    filter: OrganizeFilter,
    tabs: [String; 4],
    rows: Arc<Vec<Arc<OrganizeRow>>>,
    /// 列表空着时说明为什么。
    empty: String,
    error: String,
    summary: String,
    submit: String,
    ready: bool,
}

impl OrganizeView {
    fn project(model: &ShellViewModel) -> Option<Self> {
        let files = &model.files;
        if files.dialog != FileDialog::Organize {
            return None;
        }
        let state = &files.organize;
        let rows = state.rows();
        let moving = state.count(OrganizeFilter::Move);
        let mut choices = state
            .templates
            .iter()
            .map(|item| (item.value.clone(), item.label.clone()))
            .collect::<Choices>();
        if state.selected == CUSTOM {
            choices.push((CUSTOM.into(), "自己写".into()));
        }
        Some(Self {
            title: format!("整理 {} 个文件", state.total()),
            template: state.selected.clone(),
            choices,
            filter: state.filter,
            tabs: OrganizeFilter::ALL.map(|filter| {
                let label = match filter {
                    OrganizeFilter::All => return format!("全部 {}", state.total()),
                    OrganizeFilter::Move => "会移动",
                    OrganizeFilter::Conflict => "冲突",
                    OrganizeFilter::Missing => "缺字段",
                };
                format!("{label} {}", state.count(filter))
            }),
            empty: if !rows.is_empty() {
                String::new()
            } else if state.settled() {
                "没有这一类文件".into()
            } else if state.error.is_empty() {
                "正在算新位置...".into()
            } else {
                "先改好新位置".into()
            },
            rows,
            error: state.error.clone(),
            summary: summary(state, moving),
            submit: format!("移动 {moving} 个文件"),
            ready: state.settled() && moving > 0 && !files.mutating,
        })
    }
}

/// 底栏左边的说明。
fn summary(state: &OrganizeState, moving: usize) -> String {
    let follow = "播放集、标签和历史会跟着走，之后可以整批退回。";
    let problems = state.count(OrganizeFilter::Conflict) + state.count(OrganizeFilter::Missing);
    match (moving, problems) {
        (0, 0) if state.settled() => "这些文件已经在新位置了。".into(),
        (0, _) => "没有能移动的文件。".into(),
        (_, 0) => follow.into(),
        _ => format!("只移动 {moving} 个没有问题的文件。{follow}"),
    }
}

/// 整理对话框。
pub(in crate::shell) fn organize_dialog(model: &ShellViewModel) -> Option<AnyView> {
    let view = signal(OrganizeView::project(model)?);
    Projected::register(view, OrganizeView::project);
    let draft = Draft::register(model, |model| {
        (model.files.dialog == FileDialog::Organize).then(|| model.files.organize.pattern.clone())
    });
    let submit = || file_message(FilesMessage::SubmitDialog);
    let close = || file_message(FilesMessage::CloseDialog);
    let template = widget(
        Stack::column(0.0)
            .width(LengthSpec::Px(TEMPLATE_WIDTH))
            .shrink(0.0),
    )
    .children((select_field(
        "模板",
        "organize-template",
        move || view.with(|view| Some(view.template.clone())),
        move || view.with(|view| view.choices.clone()),
        false,
        |value| send(OrganizeMessage::SelectTemplate(value)),
    ),));
    let pattern = widget(
        Stack::column(0.0)
            .grow(1.0)
            .shrink(1.0)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((text_field(
        "新位置",
        "organize-pattern",
        draft,
        "例如 音乐/{艺术家}/{专辑}/{标题}",
        false,
        false,
        |value| send(OrganizeMessage::SetPattern(value)),
        Some(Arc::new(submit)),
    ),));
    let body = widget(
        Stack::column(0.0)
            .gap_step(SpacingStep::Xl)
            .width(LengthSpec::Fill),
    )
    .children((
        widget(style::row(SpacingStep::Xl).width(LengthSpec::Fill)).children((template, pattern)),
        error_line(
            move || view.with(|view| view.error.clone()),
            "organize-error",
        ),
        tabs(view),
        preview_list(view),
    ));
    let note = widget(wrapping_text(13.0, 19.5, SemanticColorRole::Muted))
        .prop::<String, fields::text::value>(move || view.with(|view| view.summary.clone()))
        .key("organize-summary");
    let leading = widget(
        Stack::column(0.0)
            .shrink(1.0)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((note,))
    .into_any();
    let buttons = vec![
        action("取消", ButtonKind::Ghost, false, "organize-cancel", close),
        action(
            move || view.with(|view| view.submit.clone()),
            ButtonKind::Primary,
            move || view.with(|view| !view.ready),
            "organize-submit",
            submit,
        ),
    ];
    Some(
        DialogFrame::new(
            "organize-dialog",
            move || view.with(|view| view.title.clone()),
            close,
        )
        .size(SIZE)
        .close_button()
        .dialog(body, footer(Some(leading), buttons)),
    )
}

/// 四个筛选标签，带计数。
fn tabs(view: Signal<OrganizeView>) -> AnyView {
    let options = OrganizeFilter::ALL
        .into_iter()
        .enumerate()
        .map(|(index, filter)| {
            let label = move || Arc::<str>::from(view.with(|view| view.tabs[index].clone()));
            widget(SegmentedOption::new(
                view.with_untracked(|view| view.tabs[index].clone()),
            ))
            .label(label)
            .selected(move || view.with(|view| view.filter == filter))
            .key(format!("organize-filter-{index}"))
            .on_cx(move |_, _: &SegmentedOptionChosen, cx| {
                cx.dispatch_program_all(send(OrganizeMessage::SetFilter(filter)))
            })
            .into_any()
        })
        .collect::<Vec<_>>();
    widget(
        SegmentedControl::new()
            .chrome(SelectionChrome::Tabs)
            .label("预览里看哪一类"),
    )
    .children(options)
    .key("organize-filters")
    .into_any()
}

/// 每个文件一行：怎么处理、现在的位置、新位置。
fn preview_list(view: Signal<OrganizeView>) -> AnyView {
    let rows = each_virtual(
        computed(move || view.with(|view| view.rows.as_ref().clone())),
        Arc::clone,
        ROW_HEIGHT,
        preview_row,
    )
    .measured()
    .scroll_view(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.width = Some(LengthSpec::Fill);
        layout.max_height = Some(LengthSpec::Px(LIST_HEIGHT));
        layout.min_height = Some(LengthSpec::Px(0.0));
    }))
    .key("organize-rows");
    let empty = widget(style::small_muted(""))
        .prop::<String, fields::text::value>(move || view.with(|view| view.empty.clone()))
        .key("organize-empty");
    let empty = widget(Stack::column(0.0).padding_step(SpacingStep::Xl, SpacingStep::Lg))
        .visible(move || view.with(|view| !view.empty.is_empty()))
        .children((empty,));
    widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .border(SemanticColorRole::Border, tiers::hairline_px())
            .with_layout(|layout| tiers::border(layout, 1))
            .radius(RadiusTier::Sm),
    )
    .children((empty, rows))
    .key("organize-list")
    .into_any()
}

fn preview_row(row: Arc<OrganizeRow>) -> AnyView {
    let (icon, label, role) = match row.status {
        OrganizePreviewStatus::Move => (Some(ARROW_RIGHT), "移动", SemanticColorRole::Muted),
        OrganizePreviewStatus::Conflict => {
            (Some(ALERT_TRIANGLE), "冲突", SemanticColorRole::Warning)
        }
        OrganizePreviewStatus::Missing => {
            (Some(ALERT_TRIANGLE), "缺字段", SemanticColorRole::Warning)
        }
        OrganizePreviewStatus::Unchanged => (None, "不用动", SemanticColorRole::Muted),
    };
    let status = widget(
        style::row(SpacingStep::Sm)
            .width(LengthSpec::Px(STATUS_WIDTH))
            .shrink(0.0)
            .align(AlignSpec::Center),
    )
    .children((
        icon.map(|icon| {
            widget(IconGlyph::new(icon).size(style::TOOLBAR_ICON).role(role)).into_any()
        }),
        widget(style::text(label, 13.0, TextWeight::Medium, role, 19.5).nowrap(true)),
    ));
    let path = |text: String| {
        widget(style::wrapping(style::text(
            text,
            13.0,
            TextWeight::Regular,
            SemanticColorRole::Text,
            19.5,
        )))
        .into_any()
    };
    let note = (!row.note.is_empty()).then(|| {
        widget(style::wrapping(style::text(
            row.note.clone(),
            12.0,
            TextWeight::Regular,
            role,
            18.0,
        )))
        .into_any()
    });
    let column = |grow: f32| {
        Stack::column(0.0)
            .grow(grow)
            .shrink(1.0)
            .min_width(LengthSpec::Px(0.0))
            .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0)))
    };
    let line = style::row(SpacingStep::Xl)
        .align(AlignSpec::Center)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
        .padding_step(SpacingStep::Xl, SpacingStep::Md);
    let line = if row.first {
        line
    } else {
        let mut look = line.node_style();
        look.set_border(Some(SemanticColorRole::Border));
        tiers::border_side(Arc::make_mut(&mut look.layout), Edge::Top, 1);
        line.style(look)
    };
    widget(line)
        .children((
            status,
            widget(column(4.0)).children((path(row.path.clone()),)),
            widget(column(5.0)).children((path(row.target.clone()), note)),
        ))
        .into_any()
}

/// 整理计划对话框：没做完的问继续还是退回，做完的说移动了几个、哪些没动。
///
/// 打开期间内容不变：选了继续或退回就关掉，有结果再重新打开。
pub(in crate::shell) fn plan_dialog(model: &ShellViewModel) -> Option<AnyView> {
    if model.files.dialog != FileDialog::OrganizePlan {
        return None;
    }
    let close = || file_message(FilesMessage::CloseDialog);
    let act = |label: &'static str, kind, key, action_kind: OrganizePlanAction| {
        action(label, kind, false, key, move || {
            send(OrganizeMessage::Act(action_kind))
        })
    };
    let (undo, resume) = ("organize-plan-undo", "organize-plan-continue");
    let (title, copy, failures, buttons) = match model.files.organize.notice.as_ref()? {
        OrganizeNotice::Unfinished(plan) => {
            let later = action(
                "以后再说",
                ButtonKind::Ghost,
                false,
                "organize-plan-later",
                close,
            );
            let (title, copy, choices) = if plan.status == OrganizePlanStatus::Undoing {
                (
                    "上次退回没有做完",
                    format!("还有 {} 个文件在整理后的位置。", plan.moved),
                    vec![act(
                        "继续退回",
                        ButtonKind::Primary,
                        undo,
                        OrganizePlanAction::Undo,
                    )],
                )
            } else {
                (
                    "上次的整理没有做完",
                    format!(
                        "{} 个文件里移动了 {} 个。可以接着移动其余的，也可以把移动过的退回原处。",
                        plan.total, plan.moved
                    ),
                    vec![
                        act("退回", ButtonKind::Ghost, undo, OrganizePlanAction::Undo),
                        act(
                            "继续",
                            ButtonKind::Primary,
                            resume,
                            OrganizePlanAction::Continue,
                        ),
                    ],
                )
            };
            let buttons = std::iter::once(later).chain(choices).collect();
            (title.to_string(), copy, Vec::new(), buttons)
        }
        OrganizeNotice::Finished {
            undo: undone,
            moved,
            failures,
            can_undo,
            ..
        } => {
            let verb = if *undone { "退回" } else { "移动" };
            let copy = match (failures.is_empty(), *undone) {
                (true, true) => "文件都回到了原来的位置。",
                (true, false) => "播放集、标签和历史都跟过去了。",
                (false, _) => "下面这些没有动，还在原来的地方。",
            };
            let again = if *undone {
                "再试一次"
            } else {
                "整批退回"
            };
            let mut buttons = Vec::new();
            if *can_undo {
                buttons.push(act(
                    again,
                    ButtonKind::Ghost,
                    undo,
                    OrganizePlanAction::Undo,
                ));
            }
            buttons.push(action(
                "完成",
                ButtonKind::Primary,
                false,
                "organize-plan-done",
                close,
            ));
            (
                format!("已{verb} {moved} 个文件"),
                copy.to_string(),
                failures.clone(),
                buttons,
            )
        }
    };
    let failures = failures
        .into_iter()
        .map(|line| {
            widget(style::wrapping(style::text(
                line,
                12.0,
                TextWeight::Regular,
                SemanticColorRole::Warning,
                18.0,
            )))
            .into_any()
        })
        .collect::<Vec<_>>();
    let body = widget(
        Stack::column(0.0)
            .gap_step(SpacingStep::Md)
            .width(LengthSpec::Fill),
    )
    .children((
        paragraph(copy, false, "organize-plan-copy"),
        widget(style::column(SpacingStep::Xs).width(LengthSpec::Fill))
            .children(failures)
            .key("organize-plan-failures"),
    ));
    Some(
        DialogFrame::new("organize-plan-dialog", move || title.clone(), close)
            .size(MODAL_CARD)
            .dialog(body, footer(None, buttons)),
    )
}
