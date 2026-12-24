//! 多选详情里的批量编辑：评分、标签片、加标签的输入和结果说明。
//!
//! 常驻，按字段绑定；标签片和候选是带键的 `each`。标签片写着有几个选中的文件带着它，点一下给其余的也加上，
//! 片尾的关闭钮从全部选中的文件去掉。没有可编辑的文件时整块不占位。

use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, computed, css, each, fields, signal, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, Chip, ChipDismissed, JustifySpec, LengthSpec, SemanticColorRole,
    TextChanged, TextInput, TextSubmitted,
};
use nana_ui_core::{SpacingStep, TextWeight};

use super::super::files::batch::{common_rating, parser_reads, tag_counts};
use super::super::files::{BatchChange, BatchMessage, FileContext, FilesMessage, OrganizeMessage};
use super::super::inspect_metadata_view::{available_tags, stars};
use super::super::{ShellMessage, ShellViewModel};
use super::bind::DraftField;
use super::file_message;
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
    options: Vec<String>,
    busy: bool,
    note: String,
    can_undo: bool,
    /// 能按模板整理。
    organize: bool,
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
        let mut tags = tag_counts(&rows);
        let keyword = files.batch.tag_draft.trim().to_lowercase();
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
                            .any(|(used, count)| used == tag && *count == rows.len())
                })
                .take(MAX_OPTIONS)
                .collect()
        };
        tags.truncate(MAX_TAGS);
        let (note, can_undo) = files.batch_note();
        Self {
            editable: rows.len(),
            skipped: files.selected.len().saturating_sub(rows.len()),
            rating: common_rating(&rows),
            tags,
            options,
            busy: files.batch_busy(),
            note: note.to_string(),
            can_undo,
            organize: files.can_organize(model),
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
            draft: DraftField::new(&model.files.batch.tag_draft),
        }
    }

    pub(super) fn write(&self, model: &ShellViewModel) {
        self.view.try_set_if_changed(BatchView::project(model));
        self.draft.sync(&model.files.batch.tag_draft);
    }
}

fn batch(message: BatchMessage) -> ShellMessage {
    file_message(FilesMessage::Batch(message))
}

/// 批量编辑块。
pub(super) fn batch_panel(signals: BatchSignals) -> AnyView {
    let BatchSignals { view, draft } = signals;
    let locked = move || view.with(|view| view.busy);
    let read = move |pick: fn(&BatchView) -> String| move || view.with(|view| pick(view));
    let label = |text: fn(&BatchView) -> String, key: &'static str| {
        widget(style::row_label(&view.with_untracked(text)))
            .prop::<String, fields::text::value>(read(text))
            .key(key)
    };
    let rating = widget(style::meta_row(true))
        .children((
            label(
                |view| match view.rating {
                    Some(_) => "评分".into(),
                    None => "评分（不一致）".into(),
                },
                "file-batch-rating-label",
            ),
            widget(style::row(SpacingStep::Xs).align(AlignSpec::Center))
                .children(stars(
                    move || view.with(|view| view.rating.unwrap_or(0)),
                    locked,
                    "file-batch-rate",
                    |value| batch(BatchMessage::Apply(BatchChange::Rating(value))),
                ))
                .key("file-batch-stars"),
        ))
        .key("file-batch-rating");
    // 再点当前这一颗是清掉评分，和单个文件一样；换算在归约里做，这里只报点了第几颗。
    let input = {
        let mut input = TextInput::new(draft.current())
            .placeholder("输入标签，回车加到全部")
            .disabled(view.with_untracked(|view| view.busy));
        let layout = std::sync::Arc::make_mut(&mut input.style.layout);
        layout.width = Some(LengthSpec::Fill);
        layout.min_width = Some(LengthSpec::Px(0.0));
        tiers::min_height(layout, style::TOOLBAR_HEIGHT);
        widget(input)
            .model(draft.signal())
            .prop::<bool, fields::text_input::disabled>(locked)
            .key("file-batch-tag-draft")
            .on_cx(|_, event: &TextChanged, cx| {
                cx.dispatch_program_all(batch(BatchMessage::SetTagDraft(event.value.to_string())))
            })
            .on_cx(|_, event: &TextSubmitted, cx| {
                cx.dispatch_program_all(batch(BatchMessage::Apply(BatchChange::AddTag(
                    event.value.clone(),
                ))))
            })
    };
    let wrap = || css! { flex-wrap: wrap; gap: theme(space-md); };
    let tags = each(
        computed(move || {
            view.with(|view| {
                view.tags
                    .iter()
                    .map(|tag| (tag.clone(), view.editable))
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
    let tag_row = widget(style::meta_row(false))
        .children((
            widget(style::row_label("标签")).key("file-batch-tags-label"),
            input,
            options,
            tags,
        ))
        .key("file-batch-tags-row");
    let action = |text: &str, key: &'static str, change: BatchChange| {
        widget(style::styled_button(text, None, ButtonLook::TOOLBAR))
            .prop::<bool, fields::button::disabled>(locked)
            .key(key)
            .on_cx(move |_, _: &Activate, cx| {
                cx.dispatch_program_all(batch(BatchMessage::Apply(change.clone())))
            })
    };
    // 先读、看过再采纳：读出来的只是候选，采纳也只填空着的字段。
    let candidates = widget(style::meta_row(false))
        .visible(move || view.with(|view| view.candidates))
        .children((
            widget(style::row_label("文件里的信息")).key("file-batch-candidates-label"),
            widget(style::row(SpacingStep::Md)).children((
                action("读取", "file-batch-read", BatchChange::ReadCandidates),
                action(
                    "采纳到空字段",
                    "file-batch-adopt",
                    BatchChange::AdoptCandidates,
                ),
            )),
        ))
        .key("file-batch-candidates");
    let organize = widget(style::meta_row(false))
        .visible(move || view.with(|view| view.organize))
        .children((
            widget(style::row_label("位置")).key("file-batch-organize-label"),
            widget(style::row(SpacingStep::Md)).children((widget(style::styled_button(
                "按模板整理...",
                None,
                ButtonLook::TOOLBAR,
            ))
            .key("file-batch-organize-open")
            .on_cx(|_, _: &Activate, cx| {
                cx.dispatch_program_all(file_message(FilesMessage::Organize(OrganizeMessage::Open)))
            }),)),
        ))
        .key("file-batch-organize");
    let note = widget(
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
        .prop::<String, fields::text::value>(read(|view| view.note.clone()))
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
    .key("file-batch-result");
    let skipped = widget(style::subline(""))
        .prop::<String, fields::text::value>(read(|view| {
            format!("文件夹和在线条目不能批量编辑，跳过 {} 项。", view.skipped)
        }))
        .visible(move || view.with(|view| view.skipped > 0))
        .key("file-batch-skipped");
    widget(
        style::column(SpacingStep::Xl)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .visible(move || view.with(|view| view.editable > 0))
    .children((
        label(
            |view| format!("批量编辑 {} 个文件", view.editable),
            "file-batch-title",
        ),
        rating,
        tag_row,
        candidates,
        organize,
        note,
        skipped,
    ))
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
