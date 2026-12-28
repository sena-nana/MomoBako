//! 新建或编辑智能文件夹的对话框。
//!
//! 只问名称和放在谁下面，条件打开以后在那句话里改（`files_view/smart_sentence.rs`）。名称框有一份草稿信号，按
//! `ModelField` 的规矩回写；父级候选、错误、主按钮文案和禁用放在一个投影信号里。

use std::sync::Arc;

use crate::shell::sidebar::{SidebarSmartFolder, SmartFolderField};
use crate::shell::view_part_overlay::dialog::{
    Choices, DialogFrame, MessageFn, action, action_button, error_line, footer, select_field,
    text_field,
};
use crate::shell::view_part_overlay::session::{Draft, Projected};
use crate::shell::{ShellMessage, ShellViewModel, SidebarMessage};
use nana_ui::runtime::view::{AnyView, IntoView, Signal, fields, signal, widget};
use nana_ui::runtime::{LengthSpec, Stack};
use nana_ui::{ButtonKind, DialogSize};
use nana_ui_core::SpacingStep;

const SIZE: DialogSize = DialogSize::capped(460.0, 92.0);

/// 智能文件夹对话框要显示的东西。各输入框的草稿不在这里，见 [`Draft`]。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SmartDialogView {
    pub title: &'static str,
    pub action: &'static str,
    pub busy: bool,
    /// 保存中或名称为空时主按钮不可用。
    pub blocked: bool,
    /// 父级候选：顶层，加上除了正在编辑的自己以外、按树序列出的智能文件夹。
    pub parents: Choices,
    pub parent: String,
    pub error: String,
}

impl SmartDialogView {
    pub(crate) fn project(model: &ShellViewModel) -> Option<Self> {
        let draft = &model.sidebar.smart_draft;
        if !draft.open {
            return None;
        }
        let mut parents = vec![(String::new(), "顶层智能文件夹".to_string())];
        flatten(&model.sidebar.smart_folders, &draft.target_id, &mut parents);
        Some(Self {
            title: model.sidebar.smart_dialog_title(),
            action: draft.action_label(),
            busy: draft.busy,
            blocked: draft.busy || draft.name.trim().is_empty(),
            parents,
            parent: draft.value(SmartFolderField::Parent).to_string(),
            error: draft.error.clone(),
        })
    }
}

/// 父级候选：除了正在编辑的自己，按树序列出所有智能文件夹。
fn flatten(folders: &[SidebarSmartFolder], exclude: &str, out: &mut Vec<(String, String)>) {
    for folder in folders {
        if folder.id != exclude {
            out.push((folder.id.clone(), folder.name.clone()));
        }
        flatten(&folder.children, exclude, out);
    }
}

fn set_field(field: SmartFolderField) -> impl Fn(String) -> ShellMessage + Send + Sync + 'static {
    move |value| ShellMessage::Sidebar(SidebarMessage::SetSmartFolderField { field, value })
}

/// 一个字段的草稿：对话框开着时读草稿里这一项。
fn draft(model: &ShellViewModel, field: SmartFolderField) -> Signal<String> {
    Draft::register(model, move |model| {
        let draft = &model.sidebar.smart_draft;
        draft.open.then(|| draft.value(field).to_string())
    })
}

/// 新建或编辑智能文件夹。名称为空或保存中时主按钮不可用，取消也不可用；输入框不禁用。
/// 名称框里按回车和点主按钮一样提交，保存中回车不再提交。
pub fn smart_folder_dialog(model: &ShellViewModel) -> Option<AnyView> {
    let view = signal(SmartDialogView::project(model)?);
    Projected::register(view, SmartDialogView::project);
    let busy = move || view.with(|view| view.busy);
    let submit: MessageFn = Arc::new(submit_message);
    let body = vec![
        text_field(
            "名称",
            "smart-field-name",
            draft(model, SmartFolderField::Name),
            "例如 高评分参考",
            false,
            false,
            set_field(SmartFolderField::Name),
            Some(submit),
        ),
        select_field(
            "放在",
            "smart-field-parent",
            move || Some(view.with(|view| view.parent.clone())),
            move || view.with(|view| view.parents.clone()),
            false,
            set_field(SmartFolderField::Parent),
        ),
        error_line(
            move || view.with(|view| view.error.clone()),
            "smart-dialog-error",
        ),
    ];
    let column = Stack::column(0.0)
        .gap_step(SpacingStep::Xl)
        .width(LengthSpec::Fill);
    let close = || ShellMessage::Sidebar(SidebarMessage::CloseSmartFolderDialog);
    let buttons = vec![
        action(
            "取消",
            ButtonKind::Ghost,
            busy,
            "smart-dialog-cancel",
            close,
        ),
        smart_submit(view),
    ];
    Some(
        DialogFrame::new(
            "smart-folder-dialog",
            move || view.with(|view| view.title.to_string()),
            close,
        )
        .size(SIZE)
        .busy(busy)
        .dialog(widget(column).children(body), footer(None, buttons)),
    )
}

/// 提交对话框：名称为空或保存中由归约拦下。
fn submit_message() -> ShellMessage {
    ShellMessage::Sidebar(SidebarMessage::SubmitSmartFolder)
}

/// 「创建 / 保存」：保存中转圈并标忙。
fn smart_submit(view: Signal<SmartDialogView>) -> AnyView {
    action_button(
        move || view.with(|view| view.action.to_string()),
        ButtonKind::Primary,
        move || view.with(|view| view.blocked),
        "smart-create-submit",
        submit_message,
    )
    .prop::<bool, fields::button::loading>(move || view.with(|view| view.busy))
    .into_any()
}
