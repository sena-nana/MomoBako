//! 选了几项时的批量编辑：评分、标签片、像文字一样的「给 3 项加标签」，读取文件里的信息和结果说明。
//!
//! 标签片和合集片紧跟在「选了几项」下面（[`batch_words`]），评分和读取信息在动作后面（[`batch_panel`]）。
//! 常驻，按字段绑定；标签片和候选是带键的 `each`。标签片写着有几个选中的文件带着它，点一下给其余的也加上，
//! 片尾的关闭钮从全部选中的文件去掉。没有可编辑的文件时整块不占位。

use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, computed, css, each, fields, signal, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, Chip, ChipDismissed, JustifySpec, LengthSpec, Popover, PopoverAlignment,
    PopoverToggled, SemanticColorRole, Stack, TextChanged, TextInput, TextSubmitted,
};
use nana_ui_core::{SpacingStep, TextWeight};

use super::super::files::batch::{common_rating, parser_reads, tag_counts};
use super::super::files::{BatchChange, BatchMessage, FileContext, FilesMessage};
use super::super::inspect_metadata_view::{StarLook, available_tags, stars};
use super::super::sidebar_view::parts::PopoverOpen;
use super::super::tags::old_name::{self, OldNameMessage, old_name_message};
use super::super::tags::old_name_view::{self, OldNameView};
use super::super::{ShellMessage, ShellViewModel};
use super::bind::DraftField;
use super::file_message;
use super::in_collections::{self, HeldSignals};
use super::style::{self, ButtonLook};
use super::words::spaced_trigger_style;
use crate::theme_map::tiers;

/// 最多列几个标签和候选。再多要靠输入框。
const MAX_TAGS: usize = 24;
const MAX_OPTIONS: usize = 12;

/// 标签片：标签、带着它的文件数。
type TagCount = (String, usize);

#[derive(Clone, Debug, Default, PartialEq)]
struct BatchView {
    /// 能编辑的文件数。
    editable: usize,
    /// 选中却不能编辑的：文件夹和在线条目。
    skipped: usize,
    /// 共同的评分，不一致时是 0 颗亮着，标题写「不一致」。
    rating: Option<i64>,
    tags: Vec<TagCount>,
    /// 标签是照其中几个数的：还没读到内容的不算。
    known: usize,
    options: Vec<String>,
    /// 打的是并过的旧名字，在问怎么办。
    old_name: Option<OldNameView>,
    busy: bool,
    note: String,
    can_undo: bool,
    /// 有文件能读出信息，或已经有等确认的候选。
    candidates: bool,
}

impl BatchView {
    fn project(model: &ShellViewModel) -> Self {
        let files = &model.files;
        if files.selected.len() < 2 {
            return Self::default();
        }
        let ctx = FileContext::from_model(model);
        let rows = files.batch_rows(&ctx);
        if rows.is_empty() {
            return Self::default();
        }
        // 全选几万件时只读了前几百件，标签照读到的数。
        let known = rows.iter().filter(|row| !row.blank()).count();
        let mut tags = tag_counts(&rows);
        let keyword = old_name::selection_draft(model).trim().to_lowercase();
        // 候选要扫整个资源库的标签，开始输入才算。
        let options = if keyword.is_empty() {
            Vec::new()
        } else {
            available_tags(model)
                .into_iter()
                .filter(|tag| {
                    tag.to_lowercase().contains(&keyword)
                        && !tags
                            .iter()
                            .any(|(used, count)| used == tag && *count == known)
                })
                .take(MAX_OPTIONS)
                .collect()
        };
        tags.truncate(MAX_TAGS);
        let (note, can_undo) = files.batch_note();
        Self {
            editable: rows.len(),
            known,
            skipped: files.selected.len().saturating_sub(rows.len()),
            rating: common_rating(&rows),
            tags,
            options,
            old_name: OldNameView::selection(model),
            busy: files.batch_busy(),
            note: note.to_string(),
            can_undo,
            candidates: rows.iter().any(|row| {
                let waiting = row.metadata.get("providerCandidates");
                waiting.is_some_and(|list| list.as_array().is_some_and(|list| !list.is_empty()))
                    || row
                        .extension
                        .as_deref()
                        .is_some_and(|item| parser_reads(&model.admin.plugins, item))
            }),
        }
    }
}

/// 批量编辑的常驻信号。
#[derive(Clone, Copy)]
pub(super) struct BatchSignals {
    view: Signal<BatchView>,
    draft: DraftField,
}

impl BatchSignals {
    pub(super) fn new(model: &ShellViewModel) -> Self {
        Self {
            view: signal(BatchView::project(model)),
            draft: DraftField::new(&old_name::selection_draft(model)),
        }
    }

    pub(super) fn write(&self, model: &ShellViewModel) {
        self.view.try_set_if_changed(BatchView::project(model));
        self.draft.sync(&old_name::selection_draft(model));
    }
}

/// 输入框和它下面的浮层：打的是并过的旧名字时才开，问怎么办。
fn old_name_menu(view: Signal<BatchView>, input: AnyView) -> AnyView {
    let mut look = spaced_trigger_style(&[]);
    std::sync::Arc::make_mut(&mut look.layout).width = Some(LengthSpec::Fill);
    let popover = Popover::new()
        .trigger("加标签")
        .bare_trigger(true)
        .toggle_on_activate(false)
        .alignment(PopoverAlignment::Start)
        .padding(tiers::space_px(SpacingStep::Md))
        .width(300.0)
        .trigger_style(look);
    widget(popover)
        .prop::<bool, PopoverOpen>(move || view.with(|view| view.old_name.is_some()))
        .trigger(input)
        .children((old_name_view::options(move || {
            view.with(|view| view.old_name.clone())
        }),))
        .key("file-batch-old-name")
        .on_cx(|_, toggled: &PopoverToggled, cx| {
            if !toggled.open {
                cx.dispatch_program_all(old_name_message(OldNameMessage::Close));
            }
        })
        .into_any()
}

fn batch(message: BatchMessage) -> ShellMessage {
    file_message(FilesMessage::Batch(message))
}

/// 选中的共有的标签和在哪几个合集里，刚改完什么写在下面。
pub(super) fn batch_words(signals: BatchSignals, held: HeldSignals) -> AnyView {
    let view = signals.view;
    let shown = move || view.with(|view| view.editable > 0);
    widget(block())
        .children((
            widget(block())
                .visible(shown)
                .children((tag_row(signals),))
                .into_any(),
            in_collections::several(held),
            widget(block())
                .visible(shown)
                .children((result_line(view), skipped_line(view)))
                .into_any(),
        ))
        .key("file-batch-words")
        .into_any()
}

fn block() -> Stack {
    style::column(SpacingStep::Md)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
}

/// 标签片、加标签的输入框和候选。
fn tag_row(signals: BatchSignals) -> AnyView {
    let BatchSignals { view, draft } = signals;
    let locked = move || view.with(|view| view.busy);
    let input = {
        let text = move || view.with(|view| format!("给 {} 项加标签", view.editable));
        let mut input = TextInput::new(draft.current())
            .placeholder(nana_ui::runtime::view::untrack(text))
            .disabled(view.with_untracked(|view| view.busy));
        style::bare_input(&mut input);
        widget(input)
            .model(draft.signal())
            .prop::<bool, fields::text_input::disabled>(locked)
            .prop::<std::sync::Arc<str>, fields::text_input::placeholder>(move || text().into())
            .key("file-batch-tag-draft")
            .on_cx(|_, event: &TextChanged, cx| {
                cx.dispatch_program_all(batch(BatchMessage::SetTagDraft(event.value.to_string())))
            })
            .on_cx(|_, event: &TextSubmitted, cx| {
                cx.dispatch_program_all(batch(BatchMessage::SubmitTagDraft(event.value.clone())))
            })
    };
    let input = old_name_menu(view, input.into_any());
    let wrap = || css! { flex-wrap: wrap; gap: theme(space-md); };
    let tags = each(
        computed(move || {
            view.with(|view| {
                view.tags
                    .iter()
                    .map(|tag| (tag.clone(), view.known))
                    .collect::<Vec<_>>()
            })
        }),
        |item: &(TagCount, usize)| item.clone(),
        move |((tag, count), total)| tag_chip(tag, count, total, view),
    )
    .horizontal(tiers::space_px(SpacingStep::Md))
    .css(wrap())
    .visible(move || view.with(|view| !view.tags.is_empty()))
    .key("file-batch-tags");
    let options = each(
        computed(move || view.with(|view| view.options.clone())),
        String::clone,
        move |tag| {
            let add = tag.clone();
            widget(Chip::new(format!("+ {tag}")))
                .prop::<bool, fields::chip::disabled>(locked)
                .key(format!("file-batch-option-{}", style::key_part(&tag)))
                .on_cx(move |_, _: &Activate, cx| {
                    cx.dispatch_program_all(batch(BatchMessage::Apply(BatchChange::AddTag(
                        add.clone(),
                    ))))
                })
                .into_any()
        },
    )
    .horizontal(tiers::space_px(SpacingStep::Md))
    .css(wrap())
    .visible(move || view.with(|view| !view.options.is_empty()))
    .key("file-batch-options");
    widget(
        style::column(SpacingStep::Sm)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((tags, input, options))
    .key("file-batch-tags-row")
    .into_any()
}

/// 刚改完什么，能撤的后面有撤销。
fn result_line(view: Signal<BatchView>) -> AnyView {
    widget(
        style::row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .justify(JustifySpec::SpaceBetween)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .visible(move || view.with(|view| !view.note.is_empty()))
    .children((
        widget(style::text(
            view.with_untracked(|view| view.note.clone()),
            12.0,
            TextWeight::Regular,
            SemanticColorRole::Muted,
            18.6,
        ))
        .prop::<String, fields::text::value>(move || view.with(|view| view.note.clone()))
        .key("file-batch-note"),
        widget(style::styled_button(
            "撤销这次修改",
            None,
            ButtonLook::QUIET,
        ))
        .visible(move || view.with(|view| view.can_undo))
        .key("file-batch-undo")
        .on_cx(|_, _: &Activate, cx| cx.dispatch_program_all(batch(BatchMessage::Undo))),
    ))
    .key("file-batch-result")
    .into_any()
}

/// 跳过了几项。
fn skipped_line(view: Signal<BatchView>) -> AnyView {
    widget(style::subline(""))
        .prop::<String, fields::text::value>(move || {
            let skipped = view.with(|view| view.skipped);
            format!("文件夹和在线条目不能批量编辑，跳过 {skipped} 项。")
        })
        .visible(move || view.with(|view| view.skipped > 0))
        .key("file-batch-skipped")
        .into_any()
}

/// 批量改评分，和读文件里的信息。
pub(super) fn batch_panel(signals: BatchSignals) -> AnyView {
    let view = signals.view;
    let locked = move || view.with(|view| view.busy);
    // 再点当前这一颗是清掉评分，和单个文件一样；换算在归约里做，这里只报点了第几颗。
    let rating = widget(style::row(SpacingStep::Md).align(AlignSpec::Center))
        .children((
            widget(style::row(SpacingStep::Xxs).align(AlignSpec::Center))
                .children(stars(
                    move || view.with(|view| view.rating.unwrap_or(0)),
                    locked,
                    "file-batch-rate",
                    StarLook::DETAIL,
                    |value| batch(BatchMessage::Apply(BatchChange::Rating(value))),
                ))
                .key("file-batch-stars"),
            widget(style::small_muted("评分不一致"))
                .visible(move || view.with(|view| view.rating.is_none()))
                .key("file-batch-rating-mixed"),
        ))
        .key("file-batch-rating");
    let action = |text: &'static str, key: &'static str, change: BatchChange| {
        style::text_action(
            key,
            move || text.to_string(),
            SemanticColorRole::Accent,
            move || Some(!locked()),
            move || Some(batch(BatchMessage::Apply(change.clone()))),
        )
    };
    // 先读、看过再采纳：读出来的只是候选，采纳也只填空着的字段。
    let candidates = widget(
        style::row(SpacingStep::Xs)
            .wrap(true)
            .align(AlignSpec::Center),
    )
    .visible(move || view.with(|view| view.candidates))
    .children((
        widget(style::row_label("文件里的信息")).key("file-batch-candidates-label"),
        action("读取", "file-batch-read", BatchChange::ReadCandidates),
        action(
            "采纳到空字段",
            "file-batch-adopt",
            BatchChange::AdoptCandidates,
        ),
    ))
    .key("file-batch-candidates");
    widget(
        style::column(SpacingStep::Xl)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .visible(move || view.with(|view| view.editable > 0))
    .children((rating, candidates))
    .key("file-batch")
    .into_any()
}

/// 一枚标签片。不是每个选中的文件都有时写出几分之几。
fn tag_chip(tag: String, count: usize, total: usize, view: Signal<BatchView>) -> AnyView {
    let text = if count == total {
        tag.clone()
    } else {
        format!("{tag} {count}/{total}")
    };
    let (add, remove) = (tag.clone(), tag.clone());
    widget(
        Chip::new(text)
            .dismissible(true)
            .close_label(format!("从全部选中的文件移除标签“{tag}”")),
    )
    .prop::<bool, fields::chip::disabled>(move || view.with(|view| view.busy))
    .key(format!("file-batch-tag-{}", style::key_part(&tag)))
    .on_cx(move |_, _: &Activate, cx| {
        cx.dispatch_program_all(batch(BatchMessage::Apply(BatchChange::AddTag(add.clone()))))
    })
    .on_cx(move |_, _: &ChipDismissed, cx| {
        cx.dispatch_program_all(batch(BatchMessage::Apply(BatchChange::RemoveTag(
            remove.clone(),
        ))))
    })
    .into_any()
}
