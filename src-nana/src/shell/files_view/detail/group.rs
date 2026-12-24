//! 选中的恰好是折在一张卡片里的一组时，详情写这一组：封面、组名、说明和可以逐个打开的成员，
//! 下面接联网查信息和批量编辑。

use nana_ui::runtime::view::{AnyView, IntoView, Signal, each, widget};
use nana_ui::runtime::{Activate, AlignSpec, LengthSpec, RadiusTier, SemanticColorRole, Stack};
use nana_ui_core::SpacingStep;

use super::super::super::files::{FileRow, FilesMessage, FilesState, Folded, fold};
use super::super::batch::{BatchSignals, batch_panel};
use super::super::cards::{GroupFace, preview_box, view_key};
use super::super::lookup::{LookupSignals, lookup_panel};
use super::super::{file_message, style};
use super::actions::{ActionSignals, action_list};
use super::{PreviewLook, SummaryView, card, section};

/// 成员列表的一行。
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Member {
    pub path: String,
    pub title: String,
    /// 时长；没有时写大小。
    pub detail: String,
}

/// 选中的这些正好是一整组时给出这张卡片。
pub(super) fn chosen_group<'a>(files: &FilesState, chosen: &[&'a FileRow]) -> Option<Folded<'a>> {
    let mut cards = fold(chosen.iter().copied(), files.folds_groups());
    let only = cards.pop()?;
    (cards.is_empty() && only.grouped()).then_some(only)
}

/// 组名、说明、封面和成员。
pub(super) fn project(card: &Folded<'_>) -> Option<(SummaryView, PreviewLook, Vec<Member>)> {
    let face = GroupFace::of(card)?;
    let members = card
        .members
        .iter()
        .map(|row| {
            let length = GroupFace::length(row);
            Member {
                path: row.path.clone(),
                title: row.display_title(),
                detail: if length.is_empty() {
                    row.size_label.clone()
                } else {
                    length
                },
            }
        })
        .collect();
    let summary = SummaryView {
        title: face.title,
        subline: face.subtitle,
    };
    Some((summary, GroupFace::cover(card), members))
}

/// 组的详情卡片。
pub(super) fn group_card(
    summary: Signal<SummaryView>,
    preview: Signal<PreviewLook>,
    members: Signal<Vec<Member>>,
    batch: BatchSignals,
    lookup: LookupSignals,
    actions: ActionSignals,
    key: &str,
) -> AnyView {
    let cover = widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((preview_box(
        move || preview.get(),
        None,
        190.0,
        34.0,
        RadiusTier::Lg,
        key,
    ),))
    .key("file-detail-preview")
    .into_any();
    let head = section(
        move || summary.with(|view| view.title.clone()),
        move || summary.with(|view| view.subline.clone()),
        "file-detail-group",
    );
    let list = widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((each(members, Member::clone, member_row),))
    .key("file-detail-members")
    .into_any();
    card(
        vec![
            cover,
            head,
            list,
            batch_panel(batch),
            action_list(actions),
            lookup_panel(lookup),
        ],
        "file-detail-card",
    )
}

/// 一个成员：点了打开它。
fn member_row(member: Member) -> AnyView {
    let path = member.path.clone();
    let look = style::ButtonLook {
        foreground: SemanticColorRole::Text,
        ..style::ButtonLook::QUIET
    };
    let mut button = style::styled_button(member.title, None, look);
    {
        // 名字长时让出右边的时长，自己截断。
        let layout = std::sync::Arc::make_mut(&mut button.style.layout);
        layout.flex_shrink = Some(1.0);
        layout.min_width = Some(LengthSpec::Px(0.0));
    }
    let open = widget(button)
        .key(view_key("file-detail-member", &member.path))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(file_message(FilesMessage::OpenRow(path.clone())));
        });
    widget(
        style::row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .justify(nana_ui::runtime::JustifySpec::SpaceBetween)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((open, widget(style::small_muted(member.detail).nowrap(true))))
    .into_any()
}
