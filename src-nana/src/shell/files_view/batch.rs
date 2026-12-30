//! 选了几项时的批量编辑：评分、标签片和片尾的「加标签」，读取文件里的信息和结果说明。
//!
//! 标签片和合集片紧跟在「选了几项」下面（[`batch_words`]），评分和读取信息在动作后面（[`batch_panel`]）。
//! 常驻，按字段绑定；标签片和候选是带键的 `each`。标签片写着「平涂 2/3」，点一下给其余的也加上，关闭钮从全部
//! 选中的文件去掉。没有可编辑的文件时整块不占位。

use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, computed, css, each, fields, signal, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, Chip, JustifySpec, LengthSpec, ListItem, NodeStyle, RadiusTier,
    SemanticColorRole, Stack,
};
use nana_ui_core::{ControlSize, SpacingStep, TextWeight};

use super::super::files::batch::{common_rating, parser_reads, tag_counts};
use super::super::files::{BatchChange, BatchMessage, FileContext, FilesMessage};
use super::super::focus_ring::ItemFocusRing;
use super::super::inspect_metadata_view::{StarLook, TagEntry, available_tags, stars, tag_entry};
use super::super::tags::old_name;
use super::super::tags::old_name_view::{self, OldNameView};
use super::super::{ShellMessage, ShellViewModel};
use super::bind::DraftField;
use super::file_message;
use super::in_collections::{self, HeldSignals};
use super::share_chip;
use super::style::{self, ButtonLook};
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
    /// 「加标签」点开着。
    typing: bool,
    /// 浮层里加打的这个标签的按钮，和有没有打字。
    add_label: String,
    can_add: bool,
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
        let typing = old_name::typing_for_selection(model);
        let draft = old_name::selection_draft(model).trim().to_string();
        let keyword = draft.to_lowercase();
        // 候选要扫整个资源库的标签，点开了才算。全都带着的不用再加。
        let options = if typing {
            let whole = |tag: &String| {
                let mut used = tags.iter();
                used.any(|(used, count)| used == tag && *count == known)
            };
            available_tags(model)
                .into_iter()
                .filter(|tag| tag.to_lowercase().contains(&keyword) && !whole(tag))
                .take(MAX_OPTIONS)
                .collect()
        } else {
            Vec::new()
        };
        tags.truncate(MAX_TAGS);
        let (note, can_undo) = files.batch_note();
        Self {
            editable: rows.len(),
            known,
            skipped: files.selected.len().saturating_sub(rows.len()),
            rating: common_rating(&rows),
            tags,
            typing,
            can_add: !draft.is_empty(),
            add_label: match draft.is_empty() {
                true => format!("给 {} 项加标签", rows.len()),
                false => format!("给 {} 项加上“{draft}”", rows.len()),
            },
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

/// 一排里的一片：标签，或者末尾的「加标签」。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum TagPart {
    Tag(TagCount, usize),
    Add,
}

/// 标签片一枚接一枚，片尾是「加标签」，点了就在原地打字。
fn tag_row(signals: BatchSignals) -> AnyView {
    let view = signals.view;
    let parts = computed(move || {
        view.with(|view| {
            let tags = view.tags.iter().cloned();
            let tags = tags.map(|tag| TagPart::Tag(tag, view.known));
            tags.chain([TagPart::Add]).collect::<Vec<_>>()
        })
    });
    each(parts, TagPart::clone, move |part| match part {
        TagPart::Tag((tag, count), total) => tag_chip(tag, count, total, view),
        TagPart::Add => add_tag(signals),
    })
    .horizontal(tiers::space_px(SpacingStep::Sm))
    .css(css! { flex-wrap: wrap; align-items: center; gap: theme(space-sm); })
    .key("file-batch-tags")
    .into_any()
}

/// 片尾的「加标签」。浮层里是加打的这个、已有的标签；打的是并过的旧名字时只剩怎么办的两个选择。
fn add_tag(signals: BatchSignals) -> AnyView {
    let BatchSignals { view, draft } = signals;
    let locked = move || view.with(|view| view.busy);
    let asking = move || view.with(|view| view.old_name.is_some());
    let label = move || view.with(|view| view.add_label.clone());
    let create = widget(style::styled_button(
        untrack(label),
        None,
        ButtonLook {
            height: style::Height::Control(ControlSize::Medium),
            ..ButtonLook::TOOLBAR
        },
    ))
    .prop::<String, fields::button::label>(label)
    .prop::<bool, fields::button::disabled>(move || view.with(|view| !view.can_add) || locked())
    .visible(move || !asking())
    .key("file-batch-add-create")
    .on_cx(move |_, _: &Activate, cx| {
        cx.dispatch_program_all(batch(BatchMessage::SubmitTagDraft(
            draft.current().trim().to_string(),
        )));
    });
    let options = each(
        computed(move || view.with(|view| view.options.clone())),
        String::clone,
        move |tag| {
            let add = tag.clone();
            widget(Chip::new(tag.clone()))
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
    .css(css! { flex-wrap: wrap; gap: theme(space-md); })
    .visible(move || !asking() && view.with(|view| !view.options.is_empty()))
    .key("file-batch-options");
    let body = widget(style::column(SpacingStep::Lg).width(LengthSpec::Fill))
        .children((
            old_name_view::options(move || view.with(|view| view.old_name.clone())),
            create,
            options,
        ))
        .key("file-batch-add-panel");
    tag_entry(
        TagEntry {
            prefix: "file-batch-add",
            draft,
            toggled: |open| batch(BatchMessage::TypeTag(open)),
            typed: |text| batch(BatchMessage::SetTagDraft(text)),
            submitted: |text| batch(BatchMessage::SubmitTagDraft(text)),
        },
        move || view.with(|view| view.typing),
        locked,
        body,
    )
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

/// 一枚标签片，后面写着选中的里几分之几带着它。点名字给其余的也加上，点叉从全部选中的去掉。
fn tag_chip(tag: String, count: usize, total: usize, view: Signal<BatchView>) -> AnyView {
    let locked = move || view.with(|view| view.busy);
    let key = style::key_part(&tag);
    let share = format!("{count}/{total}");
    let mut bare = NodeStyle::default();
    bare.layout = style::row(SpacingStep::Sm).node_style().layout;
    bare.set_radius(Some(RadiusTier::Sm));
    bare.painter = Some(
        ItemFocusRing {
            radius: RadiusTier::Sm,
        }
        .into(),
    );
    let name = widget(ListItem::new(format!("{tag} {share}")).style(bare))
        .content(
            widget(style::row(SpacingStep::Sm).align(AlignSpec::Center)).children((
                widget(share_chip::words(tag.clone(), SemanticColorRole::Text)),
                widget(share_chip::words(share, SemanticColorRole::Muted)),
            )),
        )
        .prop::<bool, fields::list_item::disabled>(locked)
        .key(format!("file-batch-tag-{key}"));
    let (add, remove) = (tag.clone(), tag.clone());
    let cross = share_chip::cross(format!("从全部选中的文件移除标签“{tag}”"));
    widget(share_chip::frame(true))
        .children((
            name.on_cx(move |_, _: &Activate, cx| {
                cx.dispatch_program_all(batch(BatchMessage::Apply(BatchChange::AddTag(
                    add.clone(),
                ))))
            }),
            widget(cross)
                .prop::<bool, fields::icon_button::disabled>(locked)
                .key(format!("file-batch-untag-{key}"))
                .on_cx(move |_, _: &Activate, cx| {
                    cx.dispatch_program_all(batch(BatchMessage::Apply(BatchChange::RemoveTag(
                        remove.clone(),
                    ))))
                }),
        ))
        .into_any()
}
