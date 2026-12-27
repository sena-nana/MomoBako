//! 导出对话框：和详情里那张卡片同一句话（`files_view/take_card.rs`），按钮在底栏。右键的「导出」、快捷键和
//! 资源库弹层的「导出整个资源库」都开这一个。
//!
//! 导出中也能关，关了接着导；重新打开还看得到进度。

use nana_ui::icons_tabler::DOWNLOAD;
use nana_ui::runtime::view::{AnyView, IntoView, fields, signal, widget};
use nana_ui::runtime::{LengthSpec, Stack};
use nana_ui::{ButtonKind, DialogSize};
use nana_ui_core::SpacingStep;

use crate::shell::ShellViewModel;
use crate::shell::files_view::take_card::{estimate, limits, outcome, progress, sentence};
use crate::shell::take::{ExportMessage, ExportView, TakeMessage, message};
use crate::shell::view_part_overlay::dialog::{DialogFrame, action_button, footer};
use crate::shell::view_part_overlay::session::Projected;
use crate::theme_map::tiers::{self, Edge};

/// 导出对话框。没开时为 `None`。
pub(crate) fn export_dialog(model: &ShellViewModel) -> Option<AnyView> {
    let view = signal(ExportView::dialog(model)?);
    Projected::register(view, ExportView::dialog);
    let running = move || view.with(|view| view.running.is_some());
    let send = |export| message(TakeMessage::Export(export));
    let body = widget(
        Stack::column(0.0)
            .gap_step(SpacingStep::Xl)
            .width(LengthSpec::Fill)
            // 折行以后最后一行词下面的细线贴着正文区底边，留一点才不被裁掉。
            .with_layout(|layout| tiers::padding(layout, &[Edge::Bottom], SpacingStep::Xxs)),
    )
    .children((sentence(view), limits(view), progress(view), outcome(view)));
    let buttons = vec![
        action_button(
            move || view.with(|view| view.button.clone()),
            ButtonKind::Primary,
            running,
            "take-dialog-run",
            move || send(ExportMessage::Run),
        )
        .prop::<bool, fields::button::loading>(running)
        .into_any(),
    ];
    Some(
        DialogFrame::new(
            "export-dialog",
            || "导出".to_string(),
            move || send(ExportMessage::Close),
        )
        .size(DialogSize::capped(560.0, 92.0))
        .title_icon(DOWNLOAD)
        .close_button()
        .dialog(body, footer(Some(estimate(view)), buttons)),
    )
}
