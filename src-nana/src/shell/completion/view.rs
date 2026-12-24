//! 「补全」的界面：来源、编号和「查找」一行，下面是候选卡片；读取本地文件、导入 JSON 和保存封面是次要动作。
//!
//! 常驻：输入框受控，值变了才写回；候选按内容做键，变了的那张重建。文件详情和预览页各建一份，读同一组信号。

use std::sync::Arc;

use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{AnyView, IntoView, Signal, computed, each, signal, untrack, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, Button, LengthSpec, RadiusTier, Select, SelectChanged, SelectOption,
    SemanticColorRole, Stack, TextChanged, TextInput,
};
use nana_ui_core::{ControlPadding, ControlSize, SpacingStep, TextWeight};

use super::{CandidateCard, CompletionMessage, CompletionView, completion_message};
use crate::shell::files::{BatchMessage, FilesMessage};
use crate::shell::files_view::bind::DraftField;
use crate::shell::files_view::style::{self, ButtonLook, Height, Inset};
use crate::shell::{ShellMessage, ShellViewModel};
use crate::theme_map::tiers;

/// 来源下拉框的宽度，和编号输入框、「查找」排在一行。
const SOURCE_WIDTH: f32 = 104.0;
/// 候选卡片里字段名那一列的宽度。
const LABEL_WIDTH: f32 = 60.0;

/// 白底细边按钮：「查找」「用作封面」。
const OUTLINE: ButtonLook = ButtonLook {
    height: Height::Control(ControlSize::Medium),
    padding_x: Inset::Control(ControlPadding::Standard),
    background: Some(SemanticColorRole::Background),
    radius: RadiusTier::Md,
    ..ButtonLook::TOOLBAR
};
/// 强调底的主按钮：「写入信息」。
const PRIMARY: ButtonLook = ButtonLook {
    foreground: SemanticColorRole::AccentText,
    background: Some(SemanticColorRole::Accent),
    hover: Some(SemanticColorRole::AccentStrong),
    ..OUTLINE
};

/// 补全的常驻信号。
#[derive(Clone, Copy)]
pub(in crate::shell) struct CompletionSignals {
    view: Signal<CompletionView>,
    id: DraftField,
    import: DraftField,
}

impl CompletionSignals {
    /// 这个文件有没有补全可做；没有时整块不占位。
    pub(in crate::shell) fn shown(&self) -> bool {
        self.view.with(|view| view.shown)
    }

    pub(in crate::shell) fn new(model: &ShellViewModel) -> Self {
        let view = CompletionView::project(model);
        Self {
            id: DraftField::new(&view.id),
            import: DraftField::new(&view.import_draft),
            view: signal(view),
        }
    }

    pub(in crate::shell) fn write(&self, model: &ShellViewModel) {
        let view = CompletionView::project(model);
        self.id.sync(&view.id);
        self.import.sync(&view.import_draft);
        self.view.try_set_if_changed(view);
    }
}

fn send(message: CompletionMessage) -> ShellMessage {
    completion_message(message)
}

fn full(step: SpacingStep) -> Stack {
    style::column(step)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
}

/// 一行控件，放不下时换行。
fn line() -> Stack {
    style::row(SpacingStep::Md)
        .align(AlignSpec::Center)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
}

/// 按钮画一圈细边。
fn bordered(mut button: Button) -> Button {
    button.style.set_border(Some(SemanticColorRole::BorderSoft));
    tiers::border(Arc::make_mut(&mut button.style.layout), 1);
    button
}

/// 「补全」整块，上边一条细线。
/// `ruled`：上面画一条分隔线，和前一块隔开。
pub(in crate::shell) fn completion_section(signals: CompletionSignals, ruled: bool) -> AnyView {
    let view = signals.view;
    let locked = move || view.with(|view| view.locked);
    let cover_locked = move || view.with(|view| view.cover_locked);
    let cards = each(
        computed(move || view.with(|view| view.candidates.clone())),
        CandidateCard::clone,
        move |card| candidate_card(card, locked, cover_locked),
    )
    .visible(move || view.with(|view| !view.candidates.is_empty()));
    let error = widget(style::wrapping(
        style::small_muted("").color(SemanticColorRole::Danger),
    ))
    .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || {
        view.with(|view| view.error.clone())
    })
    .key("completion-error");
    let note = widget(style::subline(""))
        .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || {
            view.with(|view| view.read_note.clone())
        })
        .key("completion-note");
    let mut section = full(SpacingStep::Lg);
    if ruled {
        section = style::top_rule(section, SpacingStep::Xxl);
    }
    widget(section)
        .visible(move || signals.shown())
        .children((
            widget(style::section_title("补全")).key("completion-title"),
            lookup_row(signals),
            error,
            cards,
            more_row(signals),
            note,
            import_form(signals),
        ))
        .key("completion")
        .into_any()
}

/// 来源、编号和「查找」。没有管这种素材的来源时不出现；查的时候三个都不能动，按钮写「查找中」。
fn lookup_row(signals: CompletionSignals) -> AnyView {
    let view = signals.view;
    let fetching = move || view.with(|view| view.locked || view.looking_up);
    let label = move || {
        view.with(|view| {
            if view.looking_up {
                "查找中"
            } else {
                "查找"
            }
            .to_string()
        })
    };
    let options = move || -> Vec<SelectOption> {
        view.with(|view| {
            view.sources
                .iter()
                .map(|(id, label)| SelectOption::new(id.clone(), label.clone()))
                .collect()
        })
    };
    let id = signals.id;
    let select = Select::new(view.with_untracked(|view| Some(view.source.clone())))
        .options(untrack(&options))
        .placeholder("来源")
        .size(ControlSize::Medium);
    widget(line())
        .visible(move || view.with(|view| !view.sources.is_empty()))
        .children((
            widget(
                Stack::column(0.0)
                    .width(LengthSpec::Px(SOURCE_WIDTH))
                    .min_width(LengthSpec::Px(SOURCE_WIDTH))
                    .grow(0.0)
                    .shrink(0.0),
            )
            .children((widget(select)
                .prop::<Vec<SelectOption>, fields::select::options>(options)
                .prop::<Option<Arc<str>>, fields::select::value>(move || {
                    Some(Arc::from(view.with(|view| view.source.clone())))
                })
                .prop::<bool, fields::select::disabled>(fetching)
                .key("completion-source")
                .on_cx(|_, event: &SelectChanged, cx| {
                    cx.dispatch_program_all(send(CompletionMessage::SetSource(
                        event.value.to_string(),
                    )));
                }),)),
            widget(filling()).children((widget(
                TextInput::new(id.current())
                    .placeholder(view.with_untracked(|view| view.example.clone()))
                    .size(ControlSize::Medium),
            )
            .model(id.signal())
            .prop::<Arc<str>, fields::text_input::placeholder>(move || {
                Arc::from(view.with(|view| view.example.clone()))
            })
            .prop::<bool, fields::text_input::disabled>(fetching)
            .key("completion-id")
            .on_cx(|_, event: &TextChanged, cx| {
                cx.dispatch_program_all(send(CompletionMessage::SetId(event.value.to_string())))
            }),)),
            widget(bordered(style::styled_button("查找", None, OUTLINE)))
                .prop::<String, fields::button::label>(label)
                .prop::<bool, fields::button::disabled>(fetching)
                .key("completion-lookup")
                .on_cx(|_, _: &Activate, cx| {
                    cx.dispatch_program_all(send(CompletionMessage::Lookup))
                }),
        ))
        .key("completion-lookup-row")
        .into_any()
}

/// 次要动作：读取本地文件、保存已经记着的封面、导入 JSON。
fn more_row(signals: CompletionSignals) -> AnyView {
    let view = signals.view;
    let locked = move || view.with(|view| view.locked);
    let cover_label = move || {
        view.with(|view| {
            let busy = view.cover.as_ref().is_some_and(|cover| cover.busy);
            if busy { "保存中" } else { "保存封面" }.to_string()
        })
    };
    let quiet = |label: &str| widget(style::styled_button(label, None, ButtonLook::QUIET));
    widget(line().wrap(true).gap_theme(SpacingStep::Xs))
        .children((
            quiet("读取文件信息")
                .visible(move || view.with(|view| view.can_read))
                .prop::<bool, fields::button::disabled>(locked)
                .key("completion-read")
                .on_cx(|_, _: &Activate, cx| {
                    cx.dispatch_program_all(ShellMessage::Files(FilesMessage::Batch(
                        BatchMessage::ReadCurrent,
                    )))
                }),
            quiet("保存封面")
                .visible(move || view.with(|view| view.cover.is_some()))
                .prop::<String, fields::button::label>(cover_label)
                .prop::<bool, fields::button::disabled>(move || view.with(|view| view.cover_locked))
                .key("completion-save-cover")
                .on_cx(move |_, _: &Activate, cx| {
                    let url = view
                        .with_untracked(|view| view.cover.as_ref().map(|cover| cover.url.clone()));
                    if let Some(url) = url {
                        cx.dispatch_program_all(send(CompletionMessage::SaveCover(url)));
                    }
                }),
            quiet("导入 JSON")
                .prop::<bool, fields::button::disabled>(locked)
                .key("completion-import")
                .on_cx(|_, _: &Activate, cx| {
                    cx.dispatch_program_all(send(CompletionMessage::ToggleImport))
                }),
        ))
        .key("completion-more")
        .into_any()
}

/// 导入框：候选 JSON 和「导入」。
fn import_form(signals: CompletionSignals) -> AnyView {
    let view = signals.view;
    let locked = move || view.with(|view| view.locked);
    let json = signals.import;
    widget(line())
        .visible(move || view.with(|view| view.import_open))
        .children((
            widget(filling()).children((widget(
                TextInput::new(json.current())
                    .placeholder("候选 JSON")
                    .size(ControlSize::Medium),
            )
            .model(json.signal())
            .prop::<bool, fields::text_input::disabled>(locked)
            .key("completion-import-json")
            .on_cx(|_, event: &TextChanged, cx| {
                cx.dispatch_program_all(send(CompletionMessage::SetImportDraft(
                    event.value.to_string(),
                )))
            }),)),
            widget(bordered(style::styled_button("导入", None, OUTLINE)))
                .prop::<bool, fields::button::disabled>(locked)
                .key("completion-import-submit")
                .on_cx(|_, _: &Activate, cx| {
                    cx.dispatch_program_all(send(CompletionMessage::Import))
                }),
        ))
        .key("completion-import-form")
        .into_any()
}

/// 占满一行里剩下的宽度。
fn filling() -> Stack {
    Stack::column(0.0)
        .grow(1.0)
        .shrink(1.0)
        .min_width(LengthSpec::Px(0.0))
        .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0)))
}

/// 一条候选：标题、来源和要写入的字段，下面「写入信息」和「用作封面」。
fn candidate_card(
    card: CandidateCard,
    locked: impl Fn() -> bool + Send + 'static,
    cover_locked: impl Fn() -> bool + Send + 'static,
) -> AnyView {
    let index = card.index;
    let applied = card.applied;
    let mut rows = vec![
        widget(style::wrapping(style::text(
            &card.title,
            13.0,
            TextWeight::Semibold,
            SemanticColorRole::Text,
            13.0 * style::LINE_BODY,
        )))
        .key(format!("completion-candidate-{index}-title"))
        .into_any(),
    ];
    rows.extend(card.rows.iter().enumerate().map(|(row, (label, value))| {
        widget(line().align(AlignSpec::Start).gap(0.0))
            .children((
                widget(
                    Stack::column(0.0)
                        .width(LengthSpec::Px(LABEL_WIDTH))
                        .min_width(LengthSpec::Px(LABEL_WIDTH))
                        .grow(0.0)
                        .shrink(0.0),
                )
                .children((widget(small(label, SemanticColorRole::Muted)),)),
                widget(filling()).children((widget(style::wrapping(small(
                    value,
                    SemanticColorRole::Text,
                ))),)),
            ))
            .key(format!("completion-candidate-{index}-row-{row}"))
            .into_any()
    }));
    if !card.skipped.is_empty() {
        rows.push(
            widget(style::wrapping(style::small_muted(format!(
                "不写入 {}",
                card.skipped.join("、")
            ))))
            .key(format!("completion-candidate-{index}-skipped"))
            .into_any(),
        );
    }
    let mut actions = vec![
        widget(style::styled_button(
            if applied { "已写入" } else { "写入信息" },
            None,
            if applied { OUTLINE } else { PRIMARY },
        ))
        .prop::<bool, fields::button::disabled>(move || applied || locked())
        .key(format!("completion-apply-{index}"))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(send(CompletionMessage::Apply(index)))
        })
        .into_any(),
    ];
    if let Some(url) = card.cover_url {
        actions.push(
            widget(bordered(style::styled_button("用作封面", None, OUTLINE)))
                .prop::<bool, fields::button::disabled>(cover_locked)
                .key(format!("completion-cover-{index}"))
                .on_cx(move |_, _: &Activate, cx| {
                    cx.dispatch_program_all(send(CompletionMessage::SaveCover(url.clone())))
                })
                .into_any(),
        );
    }
    rows.push(
        widget(line().wrap(true))
            .children(actions)
            .key(format!("completion-candidate-{index}-actions"))
            .into_any(),
    );
    let frame = full(SpacingStep::Sm)
        .surface(SemanticColorRole::Subtle)
        .radius(RadiusTier::Lg);
    widget(tiers::pad_xy(frame, SpacingStep::Xl, SpacingStep::Xl))
        .children(rows)
        .key(format!("completion-candidate-{index}"))
        .into_any()
}

fn small(label: &str, role: SemanticColorRole) -> nana_ui::runtime::Text {
    style::text(
        label,
        13.0,
        TextWeight::Regular,
        role,
        13.0 * style::LINE_BODY,
    )
}
