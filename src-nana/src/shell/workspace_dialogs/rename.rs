//! 批量重命名对话框：名称模板、可插入的字段、查找替换，下面列出每个文件改完以后的名字。
//!
//! 有名称不能用（重复、已存在、缺字段）时主按钮禁用，原因写在那一行。

use std::sync::Arc;

use nana_ui::icons_tabler::PENCIL;
use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, computed, css, each, fields, signal, widget,
};
use nana_ui::runtime::{
    Activate, Chip, LengthSpec, ScrollAxes, ScrollView, SemanticColorRole, Stack,
};
use nana_ui::{ButtonKind, DialogSize};
use nana_ui_core::{SpacingStep, TextWeight};

use super::file_message;
use crate::shell::files::rename_batch::{NAME_TOKEN, NUMBER_TOKEN, RenameBatch, RenamePreview};
use crate::shell::files::{FileDialog, FilesMessage, RenameMessage};
use crate::shell::files_view::style;
use crate::shell::view_part_overlay::dialog::{
    DialogFrame, action, footer, text_field, two_columns,
};
use crate::shell::view_part_overlay::session::{Draft, Projected};
use crate::shell::{ShellMessage, ShellViewModel};

const SIZE: DialogSize = DialogSize::capped(640.0, 92.0);
/// 预览列表最高多少，超出滚动。
const PREVIEW_HEIGHT: f32 = 240.0;

/// 对话框要显示的东西。三个输入框的草稿不在这里。
#[derive(Clone, Debug, PartialEq)]
struct RenameView {
    rows: Vec<RenamePreview>,
    summary: String,
    error: String,
    busy: bool,
    ready: bool,
}

impl RenameView {
    fn project(model: &ShellViewModel) -> Option<Self> {
        let files = &model.files;
        if files.dialog != FileDialog::RenameBatch {
            return None;
        }
        let rows = files.rename_batch.previews();
        let changed = rows.iter().filter(|row| row.name != row.new_name).count();
        let problems = rows.iter().filter(|row| row.problem.is_some()).count();
        Some(Self {
            summary: match (problems, changed) {
                (0, 0) => "名称没有变化".into(),
                (0, _) => format!("将重命名 {changed} 个文件，扩展名不变"),
                _ => format!("{problems} 个名称不能用"),
            },
            error: files.rename_batch.error.clone(),
            busy: files.mutating,
            ready: problems == 0 && changed > 0 && !files.mutating,
            rows,
        })
    }
}

fn send(message: RenameMessage) -> ShellMessage {
    file_message(FilesMessage::RenameBatch(message))
}

/// 批量重命名对话框。
pub(in crate::shell) fn rename_dialog(model: &ShellViewModel) -> Option<AnyView> {
    let view = signal(RenameView::project(model)?);
    Projected::register(view, RenameView::project);
    let busy = move || view.with(|view| view.busy);
    let draft = |read: fn(&RenameBatch) -> &String| {
        Draft::register(model, move |model| {
            (model.files.dialog == FileDialog::RenameBatch)
                .then(|| read(&model.files.rename_batch).clone())
        })
    };
    let submit = || file_message(FilesMessage::SubmitDialog);
    let close = || file_message(FilesMessage::CloseDialog);
    let input =
        |label, key, read, placeholder: &'static str, change: fn(String) -> RenameMessage| {
            text_field(
                label,
                key,
                draft(read),
                placeholder,
                false,
                busy,
                move |value| send(change(value)),
                Some(Arc::new(submit)),
            )
        };
    let tokens = [("原名", NAME_TOKEN), ("序号", NUMBER_TOKEN)]
        .into_iter()
        .map(|(label, token)| (label.to_string(), token.to_string()))
        .chain(
            model
                .files
                .rename_batch
                .shared_fields()
                .into_iter()
                .map(|label| (label.clone(), label)),
        )
        .map(|(label, token)| {
            widget(Chip::new(format!("+ {label}")))
                .prop::<bool, fields::chip::disabled>(busy)
                .key(format!("rename-token-{}", style::key_part(&token)))
                .on_cx(move |_, _: &Activate, cx| {
                    cx.dispatch_program_all(send(RenameMessage::Insert(token.clone())))
                })
                .into_any()
        })
        .collect::<Vec<_>>();
    let tokens = widget(style::row(SpacingStep::Md).width(LengthSpec::Fill))
        .css(css! { flex-wrap: wrap; })
        .children(tokens)
        .key("rename-tokens");
    let line = |read: fn(&RenameView) -> &String, role, key: &'static str| {
        widget(style::text("", 12.0, TextWeight::Regular, role, 18.6))
            .prop::<String, fields::text::value>(move || view.with(|view| read(view).clone()))
            .visible(move || view.with(|view| !read(view).is_empty()))
            .key(key)
    };
    let body = widget(
        Stack::column(0.0)
            .gap_step(SpacingStep::Lg)
            .width(LengthSpec::Fill),
    )
    .children((
        input(
            "名称模板",
            "rename-pattern",
            |batch| &batch.pattern,
            "例如 {艺术家} - {原名}",
            RenameMessage::SetPattern,
        ),
        tokens,
        two_columns(
            "rename-replace-grid",
            SpacingStep::Lg,
            vec![
                input(
                    "在原名里查找",
                    "rename-find",
                    |batch| &batch.find,
                    "留空不替换",
                    RenameMessage::SetFind,
                ),
                input(
                    "替换为",
                    "rename-replace",
                    |batch| &batch.replace,
                    "留空表示删掉",
                    RenameMessage::SetReplace,
                ),
            ],
        ),
        line(
            |view| &view.summary,
            SemanticColorRole::Muted,
            "rename-summary",
        ),
        line(
            |view| &view.error,
            SemanticColorRole::Danger,
            "rename-error",
        ),
        preview_list(view),
    ));
    let buttons = vec![
        action("取消", ButtonKind::Ghost, busy, "rename-cancel", close),
        action(
            move || if busy() { "处理中..." } else { "重命名" }.to_string(),
            ButtonKind::Primary,
            move || view.with(|view| !view.ready),
            "rename-submit",
            submit,
        ),
    ];
    Some(
        DialogFrame::new("rename-batch-dialog", || "批量重命名".to_string(), close)
            .size(SIZE)
            .title_icon(PENCIL)
            .busy(busy)
            .dialog(body, footer(None, buttons)),
    )
}

/// 预览：每个文件一行，上面是新名字，下面是旧名字或不能用的原因。
fn preview_list(view: Signal<RenameView>) -> AnyView {
    let rows = each(
        computed(move || view.with(|view| view.rows.clone())),
        RenamePreview::clone,
        |row| {
            let (note, role) = match &row.problem {
                Some(problem) => (
                    format!("{} · {problem}", row.name),
                    SemanticColorRole::Danger,
                ),
                None if row.name == row.new_name => ("不变".to_string(), SemanticColorRole::Muted),
                None => (row.name.clone(), SemanticColorRole::Muted),
            };
            widget(
                Stack::column(0.0)
                    .width(LengthSpec::Fill)
                    .min_width(LengthSpec::Px(0.0)),
            )
            .children((
                widget(style::text(
                    row.new_name,
                    13.0,
                    TextWeight::Medium,
                    SemanticColorRole::Text,
                    19.5,
                )),
                widget(style::text(note, 12.0, TextWeight::Regular, role, 18.0)),
            ))
            .into_any()
        },
    )
    .css(css! { gap: theme(space-md); })
    .key("rename-previews");
    widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.width = Some(LengthSpec::Fill);
        layout.max_height = Some(LengthSpec::Px(PREVIEW_HEIGHT));
        layout.min_height = Some(LengthSpec::Px(0.0));
    }))
    .key("rename-preview-scroll")
    .children((rows,))
    .into_any()
}
