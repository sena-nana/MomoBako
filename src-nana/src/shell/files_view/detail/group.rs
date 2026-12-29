//! 选中的恰好是折在一张卡片里的一组时，详情写这一组：封面、组名、说明和可以逐个打开的成员，
//! 下面接联网查信息和批量编辑。手动合成的组，名字直接在标题上改，回车或离开输入框时写给整组。

use nana_ui::runtime::view::{AnyView, IntoView, Signal, each, fields, signal, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, FocusWithinChanged, LengthSpec, RadiusTier, SemanticColorRole, Stack,
    TextChanged, TextInput, TextSubmitted,
};
use nana_ui_core::SpacingStep;

use super::super::super::ShellViewModel;
use super::super::super::files::{
    BatchMessage, FileContext, FileRow, FilesMessage, FilesState, Folded, fold,
};
use super::super::batch::{BatchSignals, batch_panel, batch_words};
use super::super::bind::DraftField;
use super::super::cards::{GroupFace, preview_box, view_key};
use super::super::in_collections::HeldSignals;
use super::super::lookup::{LookupSignals, lookup_panel};
use super::super::{file_message, style};
use super::actions::{ActionSignals, action_list, preparing_line, take_list};
use super::{PreviewLook, SummaryView, card, section};

/// 成员列表的一行。
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Member {
    pub path: String,
    pub title: String,
    /// 时长；没有时写大小。
    pub detail: String,
}

/// 组名那一行：手动组才能改。
#[derive(Clone, Debug, Default, PartialEq)]
struct TitleView {
    /// 手动组的编号；专辑、系列这些没有。
    id: Option<String>,
    busy: bool,
}

/// 组名的常驻信号。
#[derive(Clone, Copy)]
pub(super) struct TitleSignals {
    view: Signal<TitleView>,
    draft: DraftField,
}

/// 组名那一行和输入框里的字。
fn title(model: &ShellViewModel) -> (TitleView, String) {
    let files = &model.files;
    let Some((id, now)) = files.group_title(&FileContext::from_model(model)) else {
        return Default::default();
    };
    let draft = files.batch.group_draft.as_ref();
    let text = draft
        .filter(|(group, _)| *group == id)
        .map_or(&now, |(_, text)| text)
        .clone();
    let view = TitleView {
        id: Some(id),
        busy: files.batch_busy(),
    };
    (view, text)
}

impl TitleSignals {
    pub(super) fn new(model: &ShellViewModel) -> Self {
        let (view, text) = title(model);
        Self {
            view: signal(view),
            draft: DraftField::new(&text),
        }
    }

    pub(super) fn write(&self, model: &ShellViewModel) {
        let (view, text) = title(model);
        self.draft.sync(&text);
        self.view.try_set_if_changed(view);
    }
}

/// 改手动组的名字：和标题一样大的输入框，没有框线，回车或离开时写给整组。
fn title_editor(signals: TitleSignals, subline: Signal<SummaryView>) -> AnyView {
    let TitleSignals { view, draft } = signals;
    let batch = |message| file_message(FilesMessage::Batch(message));
    let mut input = TextInput::new(draft.current())
        .placeholder("组名")
        .disabled(view.with_untracked(|view| view.busy));
    style::bare_heading_input(&mut input);
    let input = widget(input)
        .model(draft.signal())
        .prop::<bool, fields::text_input::disabled>(move || view.with(|view| view.busy))
        .key("file-detail-group-name")
        .on_cx(move |_, event: &TextChanged, cx| {
            if let Some(id) = view.with_untracked(|view| view.id.clone()) {
                let text = event.value.to_string();
                cx.dispatch_program_all(batch(BatchMessage::SetGroupTitle(id, text)));
            }
        })
        .on_cx(move |_, _: &TextSubmitted, cx| {
            cx.dispatch_program_all(batch(BatchMessage::RenameGroup));
        })
        .on_cx(move |_, event: &FocusWithinChanged, cx| {
            if !event.focused {
                cx.dispatch_program_all(batch(BatchMessage::RenameGroup));
            }
        });
    widget(
        style::column(SpacingStep::Xs)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .visible(move || view.with(|view| view.id.is_some()))
    .children((
        input,
        widget(style::subline(""))
            .prop::<String, fields::text::value>(move || subline.with(|view| view.subline.clone())),
    ))
    .key("file-detail-group-editor")
    .into_any()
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
    held: HeldSignals,
    lookup: LookupSignals,
    actions: ActionSignals,
    title: TitleSignals,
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
    let head = widget(Stack::column(0.0).width(LengthSpec::Fill))
        .visible(move || title.view.with(|view| view.id.is_none()))
        .children((head,))
        .into_any();
    let head = widget(Stack::column(0.0).width(LengthSpec::Fill))
        .children((head, title_editor(title, summary)))
        .into_any();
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
            batch_words(batch, held),
            take_list(actions),
            preparing_line(actions),
            action_list(actions),
            batch_panel(batch),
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
