//! 详情最下面的动作：图标加字，一行一个，像菜单一样排下去。
//!
//! 选了几项时是移动、合成一组、复制、重命名、整理和删除；回收站里是还原和彻底删除，彻底删除要点两次。
//! 单个素材的动作叠在图上（`detail/hero.rs`）和右键菜单里，这里不重复。

use nana_ui::icons_tabler::{
    CIRCLES_RELATION, COPY, FOLDER, FOLDER_SYMLINK, PENCIL, ROTATE, TRASH,
};
use nana_ui::runtime::view::{AnyView, IntoView, Signal, fields, signal, widget};
use nana_ui::runtime::{Activate, LengthSpec, SemanticColorRole, Stack, TextHorizontalAlignment};
use nana_ui_core::{Icon, RadiusTier, SpacingStep};

use super::super::super::ShellViewModel;
use super::super::super::files::{
    BatchMessage, FileContext, FileDialog, FilesMessage, GroupOffer, OrganizeMessage,
};
use super::super::{file_message, style};

/// 各个动作现在能不能点；`None` 时这一行不占位。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct ActionsView {
    transfer: Option<bool>,
    /// 合成一组、拆开或拿出来，和现在能不能点。
    group: Option<(GroupOffer, bool)>,
    rename: Option<bool>,
    organize: Option<bool>,
    restore: Option<bool>,
    delete: Option<bool>,
    trash: bool,
    /// 彻底删除已经点过一次。
    armed: bool,
}

impl ActionsView {
    fn project(model: &ShellViewModel) -> Self {
        let (files, ctx) = (&model.files, FileContext::from_model(model));
        let many = files.selected.len() > 1;
        let packed = super::super::super::archive_page::inside(model).is_some();
        let editable = many && !ctx.trash && !ctx.smart_folder && !packed;
        Self {
            transfer: (editable && !ctx.category_virtual).then(|| files.can_transfer(&ctx)),
            group: files
                .group_offer(&ctx)
                .filter(|_| many)
                // 改着组名直接点拆开时，改名已经在写；拆开排在它后面，这一行不能先停用。
                .map(|offer| (offer, offer == GroupOffer::Apart || !files.batch_busy())),
            rename: editable.then(|| files.can_rename(&ctx)),
            organize: (editable && files.can_organize(model)).then_some(true),
            restore: ctx.trash.then(|| files.can_restore(&ctx)),
            delete: (ctx.trash || editable).then(|| files.can_delete(&ctx)),
            trash: ctx.trash,
            armed: files.delete_armed(),
        }
    }
}

/// 动作列表的常驻信号。
#[derive(Clone, Copy)]
pub(super) struct ActionSignals(Signal<ActionsView>);

impl ActionSignals {
    pub(super) fn new(model: &ShellViewModel) -> Self {
        Self(signal(ActionsView::project(model)))
    }

    pub(super) fn write(&self, model: &ShellViewModel) {
        self.0.try_set_if_changed(ActionsView::project(model));
    }
}

/// 动作列表。
pub(super) fn action_list(signals: ActionSignals) -> AnyView {
    let view = signals.0;
    let dialog = |dialog| FilesMessage::OpenDialog(dialog);
    widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        action(
            view,
            "restore",
            ROTATE,
            |_| "还原",
            |view| view.restore,
            || FilesMessage::RestoreSelected,
        ),
        action(
            view,
            "move",
            FOLDER,
            |_| "移到别的文件夹",
            |view| view.transfer,
            move || dialog(FileDialog::Move),
        ),
        action(
            view,
            "group",
            CIRCLES_RELATION,
            |view| match view.group {
                Some((GroupOffer::Apart, _)) => "拆开这一组",
                Some((GroupOffer::Leave, _)) => "从组里拿出来",
                Some((GroupOffer::Combine, _)) | None => "合成一组",
            },
            |view| view.group.map(|(_, ready)| ready),
            || FilesMessage::Batch(BatchMessage::ToggleGroup),
        ),
        action(
            view,
            "copy",
            COPY,
            |_| "复制到别处",
            |view| view.transfer,
            move || dialog(FileDialog::Copy),
        ),
        action(
            view,
            "rename",
            PENCIL,
            |_| "批量重命名",
            |view| view.rename,
            move || dialog(FileDialog::Rename),
        ),
        action(
            view,
            "organize",
            FOLDER_SYMLINK,
            |_| "按模板整理",
            |view| view.organize,
            || FilesMessage::Organize(OrganizeMessage::Open),
        ),
        action(
            view,
            "delete",
            TRASH,
            |view| match (view.trash, view.armed) {
                (false, _) => "放进回收站",
                (true, false) => "彻底删除",
                (true, true) => "确认彻底删除？",
            },
            |view| view.delete,
            || FilesMessage::RequestDelete,
        ),
    ))
    .key("file-detail-actions")
    .into_any()
}

/// 一行动作。图标和字靠左，悬停时整行垫底；删除是危险色。
fn action(
    view: Signal<ActionsView>,
    key: &str,
    icon: Icon,
    label: fn(&ActionsView) -> &'static str,
    state: fn(&ActionsView) -> Option<bool>,
    message: impl Fn() -> FilesMessage + Send + 'static,
) -> AnyView {
    let look = style::ButtonLook {
        height: style::Height::Control(nana_ui_core::ControlSize::Large),
        padding_x: style::Inset::None,
        foreground: if key == "delete" {
            SemanticColorRole::Danger
        } else {
            SemanticColorRole::Text
        },
        radius: RadiusTier::Md,
        icon_size: ICON,
        gap: SpacingStep::Lg,
        ..style::ButtonLook::TOOLBAR
    };
    let mut button =
        style::styled_button("", Some(icon), look).content_align(TextHorizontalAlignment::Start);
    std::sync::Arc::make_mut(&mut button.style.layout).width = Some(LengthSpec::Fill);
    widget(button)
        .prop::<String, fields::button::label>(move || view.with(|view| label(view).to_string()))
        .prop::<bool, fields::button::disabled>(move || view.with(state) != Some(true))
        .visible(move || view.with(|view| state(view).is_some()))
        .key(format!("file-selection-{key}"))
        .on_cx(move |_, _: &Activate, cx| cx.dispatch_program_all(file_message(message())))
        .into_any()
}

const ICON: f32 = 16.0;
