//! 文件页的对话框：重命名、复制到文件夹和导入路径，导出资源库在
//! `shell/workspace_dialogs/export.rs`。它们是浮层槽位里的一块（`OverlayKey::FileDialog` /
//! `OverlayKey::ExportDialog`），外壳走统一对话框框架：文件变更进行中三种关闭手势都不关，
//! 点外面等于取消。
//!
//! 对话框常驻：同一种对话框打开期间只改绑定的字段，输入框用
//! `.model` 加草稿信号受控；换一种对话框时浮层块按身份换块。

use std::sync::Arc;

use nana_ui::icons_tabler::{ARCHIVE, COPY, FILE_PLUS, FOLDER_OPEN, FOLDER_SYMLINK, PENCIL};
use nana_ui::runtime::view::{AnyView, signal};
use nana_ui::{ButtonKind, DialogSize, Icon};

use super::files::{FileDialog, FilesMessage, FilesState};
use super::view_part_overlay::dialog::{DialogFrame, MODAL_CARD, action, footer, text_field};
use super::view_part_overlay::session::{Draft, Projected};
use super::{ShellMessage, ShellViewModel};

mod export;
mod organize;
mod rename;
pub(super) use export::export_dialog;

fn file_message(message: FilesMessage) -> ShellMessage {
    ShellMessage::Files(message)
}

/// 一种文本对话框：标题、宽度、标题图标、字段标签、占位、主按钮文案，以及它改的是哪一份草稿。
struct TextDialog {
    title: Title,
    size: DialogSize,
    icon: Icon,
    label: &'static str,
    placeholder: &'static str,
    submit: &'static str,
    draft: fn(&FilesState) -> &str,
}

/// 文本对话框的标题。Eagle 导入按复制还是剪切换标题。
enum Title {
    Fixed(&'static str),
    Eagle,
}

impl Title {
    fn text(&self, files: &FilesState) -> String {
        match self {
            Self::Fixed(title) => (*title).to_string(),
            Self::Eagle => if files.eagle_mode == "move" {
                "从 Eagle 剪切导入"
            } else {
                "从 Eagle 复制导入"
            }
            .to_string(),
        }
    }
}

fn name_draft(files: &FilesState) -> &str {
    &files.name_draft
}

fn create_name(files: &FilesState) -> &str {
    &files.create_name
}

fn target_draft(files: &FilesState) -> &str {
    &files.target_draft
}

fn import_draft(files: &FilesState) -> &str {
    &files.import_draft
}

/// 重命名对话框宽 `min(460px, 92vw)`。
const RENAME_DIALOG: DialogSize = DialogSize::capped(460.0, 92.0);

/// 文本对话框的配置。关着的时候是 `None`。
///
/// 宽度和标题图标：改名是 `PencilLine`、460 宽，复制是 `Copy`，其余是默认宽。三种导入的
/// 图标按动作取，和文件页别的对话框一样
/// 标题前都有图标。
fn text_dialog_spec(dialog: FileDialog) -> Option<TextDialog> {
    let spec = |title, size, icon, label, placeholder, submit, draft| TextDialog {
        title,
        size,
        icon,
        label,
        placeholder,
        submit,
        draft,
    };
    Some(match dialog {
        FileDialog::CreateFile => spec(
            Title::Fixed("新建文件"),
            RENAME_DIALOG,
            FILE_PLUS,
            "文件名",
            "例如 note.txt",
            "新建",
            create_name,
        ),
        FileDialog::Rename => spec(
            Title::Fixed("改名"),
            RENAME_DIALOG,
            PENCIL,
            "新名称",
            "输入新的文件名",
            "改名",
            name_draft,
        ),
        FileDialog::Copy => spec(
            Title::Fixed("复制到文件夹"),
            MODAL_CARD,
            COPY,
            "目标目录",
            "留空表示根目录",
            "复制",
            target_draft,
        ),
        FileDialog::Move => spec(
            Title::Fixed("移到别的文件夹"),
            MODAL_CARD,
            FOLDER_SYMLINK,
            "目标目录",
            "留空表示根目录",
            "移动",
            target_draft,
        ),
        FileDialog::TakeTo => spec(
            Title::Fixed("取出来放在哪"),
            MODAL_CARD,
            FOLDER_OPEN,
            "目标目录",
            "留空表示根目录",
            "好",
            target_draft,
        ),
        FileDialog::Import => spec(
            Title::Fixed("从文件夹导入"),
            MODAL_CARD,
            FOLDER_OPEN,
            "多个路径用分号分隔",
            "D:/素材/图片; D:/素材/参考",
            "导入",
            import_draft,
        ),
        FileDialog::ImportArchive => spec(
            Title::Fixed("从 ZIP 导入"),
            MODAL_CARD,
            ARCHIVE,
            "压缩包路径",
            "D:/素材/归档.zip",
            "导入",
            import_draft,
        ),
        FileDialog::ImportEagle => spec(
            Title::Eagle,
            MODAL_CARD,
            FOLDER_OPEN,
            "Eagle 资源库路径",
            "D:/素材/示例.library",
            "导入",
            import_draft,
        ),
        FileDialog::RenameBatch
        | FileDialog::Organize
        | FileDialog::OrganizePlan
        | FileDialog::Closed => return None,
    })
}

/// 文本对话框要显示的东西。草稿不在这里，见 [`Draft`]。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TextDialogView {
    pub title: String,
    /// 文件变更进行中：取消和主按钮禁用，主按钮写「处理中...」，三种关闭手势都不关。
    /// 输入框跟不跟着禁用由对话框种类决定，不在这份投影里。
    pub busy: bool,
    pub submit: String,
}

impl TextDialogView {
    pub(crate) fn project(model: &ShellViewModel) -> Option<Self> {
        let files = &model.files;
        let spec = text_dialog_spec(files.dialog)?;
        Some(Self {
            title: spec.title.text(files),
            busy: files.mutating,
            submit: if files.mutating {
                "处理中...".to_string()
            } else {
                spec.submit.to_string()
            },
        })
    }
}

/// 文件变更对话框。没有打开时不占位。
pub(super) fn file_dialog(model: &ShellViewModel) -> Option<AnyView> {
    match model.files.dialog {
        FileDialog::RenameBatch => rename::rename_dialog(model),
        FileDialog::Organize => organize::organize_dialog(model),
        FileDialog::OrganizePlan => organize::plan_dialog(model),
        dialog => text_dialog(model, dialog),
    }
}

/// 一个输入框的对话框：字段标签、输入，底部取消和主操作。回车提交。
///
/// 复制到文件夹的目标目录不禁用，复制进行中仍可改下一份路径；
/// 已经发出的请求用提交当时的目录。重命名文件的输入框在变更中保持禁用，导入对话框同样锁住输入。
fn text_dialog(model: &ShellViewModel, dialog: FileDialog) -> Option<AnyView> {
    let spec = text_dialog_spec(dialog)?;
    let view = signal(TextDialogView::project(model)?);
    Projected::register(view, TextDialogView::project);
    let read = spec.draft;
    let draft = Draft::register(model, move |model| {
        (model.files.dialog == dialog).then(|| read(&model.files).to_string())
    });
    let busy = move || view.with(|view| view.busy);
    let lock_input = !matches!(dialog, FileDialog::Copy | FileDialog::Move);
    let submit = || file_message(FilesMessage::SubmitDialog);
    let close = || file_message(FilesMessage::CloseDialog);
    let body = text_field(
        spec.label,
        "file-dialog-input",
        draft,
        spec.placeholder,
        false,
        move || lock_input && view.with(|view| view.busy),
        |value| file_message(FilesMessage::DraftChanged(value)),
        Some(Arc::new(submit)),
    );
    let buttons = vec![
        action("取消", ButtonKind::Ghost, busy, "file-dialog-cancel", close),
        action(
            move || view.with(|view| view.submit.clone()),
            ButtonKind::Primary,
            busy,
            "file-dialog-submit",
            submit,
        ),
    ];
    Some(
        DialogFrame::new(
            "file-dialog",
            move || view.with(|view| view.title.clone()),
            close,
        )
        .size(spec.size)
        .title_icon(spec.icon)
        .busy(busy)
        .dialog(body, footer(None, buttons)),
    )
}

#[cfg(test)]
mod tests;
