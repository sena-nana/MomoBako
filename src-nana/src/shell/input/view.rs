//! 关闭确认和系统文件拖放。关闭确认是浮层槽位里的确认框，走统一对话框框架；空库页在 `route_empty.rs`。

use std::path::PathBuf;

use super::{HostDragPhase, InputMessage};
use crate::shell::gather::Offered;
use crate::shell::view_part_overlay::dialog::{DialogFrame, MODAL_CARD, intent_button};
use crate::shell::view_part_overlay::session::Projected;
use crate::shell::{MainRegion, ShellMessage, ShellViewModel, WorkspacePanel};
use nana_ui::ButtonKind;
use nana_ui::runtime::view::{AnyView, NodeRef, on_mount, signal};
use nana_ui::runtime::{DragDropEvent, FileDropEvent};
use nana_ui_core::{DropAccepts, DropEffect, DropKind};

/// 挂上拖放时从壳层抄下来的仓库条件。事件回调里不再借壳层；常驻视图把它放进信号，事件到达时现读。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FileDropFlags {
    has_repository: bool,
    missing_repository: bool,
    writable: bool,
    files_panel: bool,
    has_snapshot: bool,
    repo_root: String,
}

pub(crate) fn file_drop_flags(model: &ShellViewModel) -> FileDropFlags {
    let repository = model.workspace.active_repository();
    FileDropFlags {
        has_repository: model.workspace.active_repo_id.is_some(),
        missing_repository: model.navigation_locked(),
        writable: super::super::archive_page::inside(model).is_none()
            && repository.as_ref().is_some_and(|item| {
                crate::shell::files::repository_is_writable(&item.status, &item.capabilities)
            }),
        files_panel: model.workspace.panel == WorkspacePanel::Files,
        has_snapshot: model.workspace.main_region() == MainRegion::HasRepository,
        repo_root: repository.map(|item| item.path.clone()).unwrap_or_default(),
    }
}

/// 把 Nana 的文件拖放收成宿主拖放消息。
pub(crate) fn file_drop_message(flags: &FileDropFlags, event: &FileDropEvent) -> ShellMessage {
    let phase = match event {
        FileDropEvent::Hovered { .. } => HostDragPhase::Over,
        FileDropEvent::Dropped { .. } => HostDragPhase::Drop,
        FileDropEvent::Left => HostDragPhase::Leave,
    };
    let paths = match event {
        FileDropEvent::Hovered { paths, .. } | FileDropEvent::Dropped { paths, .. } => {
            paths.iter().map(path_text).collect()
        }
        FileDropEvent::Left => Vec::new(),
    };
    ShellMessage::Input(InputMessage::HostDrag {
        phase,
        paths,
        has_repository: flags.has_repository,
        missing_repository: flags.missing_repository,
        writable: flags.writable,
        files_panel: flags.files_panel,
        has_snapshot: flags.has_snapshot,
        repo_root: flags.repo_root.clone(),
    })
}

/// 系统文件，和从网页、别的软件拖来的内容，都放得下，效果是复制；`more` 是目标自己另外认的。
/// 不列格式：列了以后没带这些格式的条目拖动会被拒绝，认不认得出东西放下时再看。
pub(crate) fn outside_drops(more: impl IntoIterator<Item = DropKind>) -> DropAccepts {
    let outside = [DropKind::Files, DropKind::Data];
    DropAccepts::new(outside.into_iter().chain(more)).effect(DropEffect::Copy)
}

/// 从网页或别的软件拖来的内容收成归约消息。文件走 `FileDropEvent`，这里不管。
pub(crate) fn data_drop_message(event: &DragDropEvent) -> Option<ShellMessage> {
    let data = |phase, kind: &DropKind, offered| {
        (*kind == DropKind::Data)
            .then(|| ShellMessage::Input(InputMessage::DataDrag { phase, offered }))
    };
    match event {
        DragDropEvent::Entered { kind, .. } => data(HostDragPhase::Enter, kind, Offered::default()),
        // 位置由 `pointer_gesture::routed` 按坐标记，不用每动一下都归约。
        DragDropEvent::Moved { .. } => None,
        DragDropEvent::Left { .. } => {
            data(HostDragPhase::Leave, &DropKind::Data, Offered::default())
        }
        DragDropEvent::Dropped { kind, transfer, .. } => {
            data(HostDragPhase::Drop, kind, Offered::read(transfer))
        }
    }
}

fn path_text(path: &PathBuf) -> String {
    path.to_string_lossy().into_owned()
}

/// `target` 建好后登记成拖放目标，整块子树都算。文件由视图的 `FileDropEvent` 处理器收成 `HostDrag`，
/// 别的内容由 [`data_drop_message`] 收成 `DataDrag`。在建 `target` 的那段视图里调用，跟着它的作用域走。
pub(crate) fn accept_drops(target: NodeRef, accepts: DropAccepts) {
    on_mount(move |cx| {
        let Some(id) = target.get_untracked() else {
            eprintln!("Nana 文件拖放目标没有建出来，不登记拖放");
            return;
        };
        if let Err(error) = cx.set_drop_target_node(id, accepts) {
            eprintln!("Nana 文件拖放目标没有挂上：{error}");
        }
    });
}

/// 关闭确认要显示的说明。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CloseConfirmView {
    pub notice: String,
}

impl CloseConfirmView {
    pub(crate) fn project(model: &ShellViewModel) -> Option<Self> {
        if !model.input.pending_close {
            return None;
        }
        let notice = if model.input.notice.is_empty() {
            "确认关闭 MomoBako？".to_string()
        } else {
            model.input.notice.clone()
        };
        Some(Self { notice })
    }
}

fn answer(accept: bool) -> ShellMessage {
    ShellMessage::Input(InputMessage::ConfirmCloseAnswer(accept))
}

/// 有待确认的关闭时用确认框，放在浮层槽位最上面，停在哪个页面都看得到。取消和三种关闭手势
/// 都是「不关」，「确认关闭」才关窗口。
pub(crate) fn close_prompt(model: &ShellViewModel) -> Option<AnyView> {
    let view = signal(CloseConfirmView::project(model)?);
    Projected::register(view, CloseConfirmView::project);
    let cancel = intent_button("取消", ButtonKind::Ghost, false, "close-confirm-cancel");
    let confirm = intent_button(
        "确认关闭",
        ButtonKind::Primary,
        false,
        "close-confirm-accept",
    );
    Some(
        DialogFrame::new(
            "close-confirm",
            || "关闭 MomoBako".to_string(),
            || answer(false),
        )
        .size(MODAL_CARD)
        .confirm(
            move || view.with(|view| view.notice.clone()),
            cancel,
            confirm,
            || answer(true),
        ),
    )
}
