//! 详情卡上的「联网查信息」：入口和说明、带取消的进度、查到的候选，以及没查成时的原因和重试。
//!
//! 显示什么由 `shell/lookup/view_model.rs` 投影；进度、采纳的结果和「写进整组」的勾选按字段绑定，其余内容变了整块重建。

use nana_ui::icons_tabler::{CHEVRON_DOWN, CHEVRON_UP, SEARCH};
use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, computed, dynamic, each, fields, signal, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, JustifySpec, LengthSpec, Progress, SemanticColorRole, Stack, Text,
};
use nana_ui_core::{Icon, SpacingStep, TextWeight};

use super::super::completion::{choice_box, tick};
use super::super::lookup::{
    CandidateRow, EntryView, GroupBox, LookupMessage, LookupView, ResultView, RunView,
};
use super::super::{ShellMessage, ShellViewModel};
use super::style::{self, ButtonLook};

/// 白底按钮：入口、取消、采纳和重试。
const FILL: ButtonLook = ButtonLook {
    height: style::TOOLBAR_INNER,
    background: Some(SemanticColorRole::Background),
    ..ButtonLook::TOOLBAR
};
/// 浅强调底的主按钮：全部采纳。
const PRIMARY: ButtonLook = ButtonLook {
    foreground: SemanticColorRole::Accent,
    background: Some(SemanticColorRole::AccentSoft),
    hover: Some(SemanticColorRole::AccentSoft),
    ..FILL
};

/// 联网查信息的常驻信号。
#[derive(Clone, Copy)]
pub(super) struct LookupSignals {
    view: Signal<LookupView>,
}

impl LookupSignals {
    pub(super) fn new(model: &ShellViewModel) -> Self {
        Self {
            view: signal(LookupView::project(model)),
        }
    }

    pub(super) fn write(&self, model: &ShellViewModel) {
        self.view.try_set_if_changed(LookupView::project(model));
    }
}

fn send(message: LookupMessage) -> ShellMessage {
    ShellMessage::Lookup(message)
}

fn full(step: SpacingStep) -> Stack {
    style::column(step)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
}

fn line(label: &str) -> Text {
    style::wrapping(style::text(
        label,
        13.0,
        TextWeight::Regular,
        SemanticColorRole::Text,
        13.0 * style::LINE_BODY,
    ))
}

fn note(label: &str) -> Text {
    style::wrapping(style::small_muted(label))
}

/// 整块。没有能查的源时不占位。
pub(super) fn lookup_panel(signals: LookupSignals) -> AnyView {
    let view = signals.view;
    let running = move || view.with(|view| view.run.is_some());
    let entries = each(
        computed(move || {
            view.with(|view| {
                view.entries
                    .iter()
                    .map(|entry| (entry.clone(), view.locked))
                    .collect::<Vec<_>>()
            })
        }),
        |item: &(EntryView, bool)| item.clone(),
        move |(entry, locked)| entry_block(&entry, locked, view),
    )
    .visible(move || !running());
    let run = dynamic(running, move |shown: &bool| {
        if *shown {
            run_block(view)
        } else {
            ().into_any()
        }
    })
    .visible(running);
    widget(full(SpacingStep::Xl))
        .visible(move || view.with(|view| view.run.is_some() || !view.entries.is_empty()))
        .children((run, adopted(view), entries))
        .key("file-lookup")
        .into_any()
}

/// 上一次采纳写进整组的结果和「撤销这次修改」，或者没采纳成的原因。
fn adopted(view: Signal<LookupView>) -> AnyView {
    let text = move || view.with(|view| view.note.text.clone());
    widget(
        style::row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .justify(JustifySpec::SpaceBetween)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .visible(move || view.with(|view| !view.note.text.is_empty()))
    .children((
        widget(line(""))
            .prop::<String, fields::text::value>(text)
            .key("file-lookup-note"),
        widget(style::styled_button("撤销这次修改", None, FILL))
            .visible(move || view.with(|view| view.note.can_undo))
            .prop::<bool, fields::button::disabled>(move || view.with(|view| view.locked))
            .key("file-lookup-undo")
            .on_cx(|_, _: &Activate, cx| {
                cx.dispatch_program_all(send(LookupMessage::UndoAdopt));
            }),
    ))
    .key("file-lookup-adopted")
    .into_any()
}

/// 正在查：第几个和「取消」，进度条，为什么慢。
fn run_block(view: Signal<LookupView>) -> AnyView {
    let read = move |pick: fn(&RunView) -> String| {
        move || view.with(|view| view.run.as_ref().map(pick).unwrap_or_default())
    };
    let cancelling = move || view.with(|view| view.run.as_ref().is_some_and(|run| run.cancelling));
    let percent = move || view.with(|view| view.run.as_ref().and_then(|run| run.percent));
    let bar = {
        let current = percent();
        let mut bar = Progress::new(f64::from(current.unwrap_or_default()), 100.0)
            .indeterminate(current.is_none())
            .track(SemanticColorRole::BorderSoft);
        let layout = std::sync::Arc::make_mut(&mut bar.style.layout);
        layout.width = Some(LengthSpec::Fill);
        widget(bar)
            .prop::<f64, fields::progress::value>(move || f64::from(percent().unwrap_or_default()))
            .prop::<bool, fields::progress::indeterminate>(move || percent().is_none())
            .key("file-lookup-progress")
    };
    let text = read(|run| run.text.clone());
    let pace = read(|run| run.note.clone());
    widget(full(SpacingStep::Lg))
        .children((
            widget(
                style::row(SpacingStep::Md)
                    .align(AlignSpec::Center)
                    .width(LengthSpec::Fill)
                    .min_width(LengthSpec::Px(0.0)),
            )
            .children((
                widget(line(&text()))
                    .prop::<String, fields::text::value>(text)
                    .key("file-lookup-status"),
                widget(style::styled_button("取消", None, FILL).disabled(cancelling()))
                    .prop::<bool, fields::button::disabled>(cancelling)
                    .key("file-lookup-cancel")
                    .on_cx(|_, _: &Activate, cx| {
                        cx.dispatch_program_all(send(LookupMessage::Cancel))
                    }),
            ))
            .key("file-lookup-run-head"),
            bar,
            widget(note(&pace()))
                .prop::<String, fields::text::value>(pace)
                .key("file-lookup-pace"),
        ))
        .key("file-lookup-run")
        .into_any()
}

/// 一个源：没查成的原因、入口按钮和说明；有结果时先列结果，重查放在最下面。
fn entry_block(entry: &EntryView, locked: bool, view: Signal<LookupView>) -> AnyView {
    let mut rows = Vec::new();
    if !entry.message.is_empty() {
        rows.push(
            widget(line(&entry.message))
                .key("file-lookup-message")
                .into_any(),
        );
    }
    if entry.results.is_empty() || !entry.message.is_empty() {
        let icon = (!entry.refresh).then_some(SEARCH);
        rows.push(start_button(entry, icon, FILL));
    }
    if !entry.notice.is_empty() {
        rows.push(
            widget(note(&entry.notice))
                .key("file-lookup-notice")
                .into_any(),
        );
    }
    if let Some((first, others)) = entry.results.split_first() {
        rows.push(result_block(entry, 0, first, locked, view));
        if entry.expanded {
            rows.extend(
                others
                    .iter()
                    .enumerate()
                    .map(|(index, result)| result_block(entry, index + 1, result, locked, view)),
            );
        }
        rows.push(result_foot(entry, others.len()));
    }
    widget(full(SpacingStep::Lg))
        .children(rows)
        .key("file-lookup-entry")
        .into_any()
}

/// 按钮按内容宽，靠左。
fn start_button(entry: &EntryView, icon: Option<Icon>, look: ButtonLook) -> AnyView {
    let (plugin_id, refresh) = (entry.plugin_id.clone(), entry.refresh);
    let button = widget(style::styled_button(entry.button.clone(), icon, look))
        .key("file-lookup-start")
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(send(LookupMessage::Start {
                plugin_id: plugin_id.clone(),
                refresh,
            }))
        });
    widget(style::row(SpacingStep::Md).align(AlignSpec::Center))
        .children((button,))
        .key("file-lookup-start-row")
        .into_any()
}

/// 结果下面一行：展开另外几个结果，和重查。
fn result_foot(entry: &EntryView, others: usize) -> AnyView {
    let mut row = Vec::new();
    if others > 0 {
        let (text, icon) = if entry.expanded {
            ("收起另外的结果".to_string(), CHEVRON_UP)
        } else {
            (format!("另外 {others} 个结果"), CHEVRON_DOWN)
        };
        row.push(
            widget(style::styled_button(text, Some(icon), ButtonLook::TOOLBAR))
                .key("file-lookup-others")
                .on_cx(|_, _: &Activate, cx| {
                    cx.dispatch_program_all(send(LookupMessage::ToggleOthers))
                })
                .into_any(),
        );
    }
    // 上面写着没查成的原因时，重试按钮已经在那里。
    if entry.message.is_empty() {
        row.push(start_button(entry, None, ButtonLook::QUIET));
    }
    widget(
        style::row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .justify(JustifySpec::SpaceBetween)
            .width(LengthSpec::Fill),
    )
    .children(row)
    .key("file-lookup-foot")
    .into_any()
}

/// 一个结果：来源和匹配度、「全部采纳」，下面逐个字段；会离组时最后一个分组字段下面问写不写进整组。
fn result_block(
    entry: &EntryView,
    index: usize,
    result: &ResultView,
    locked: bool,
    view: Signal<LookupView>,
) -> AnyView {
    let head = widget(
        style::row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        widget(style::wrapping(style::text(
            &result.title,
            13.0,
            TextWeight::Semibold,
            SemanticColorRole::Text,
            13.0 * style::LINE_BODY,
        )))
        .key(format!("file-lookup-result-{index}-title")),
        adopt_button(
            entry,
            index,
            None,
            "全部采纳",
            PRIMARY,
            locked || result.waiting,
            format!("file-lookup-adopt-{index}"),
        ),
    ))
    .key(format!("file-lookup-result-{index}-head"));
    let rows = result
        .rows
        .iter()
        .flat_map(|row| {
            let group = result.group.as_ref().filter(|group| group.below == row.key);
            [
                Some(field_row(entry, index, row, locked)),
                group.map(|group| group_block(entry, index, group, locked, view)),
            ]
        })
        .flatten()
        .collect::<Vec<_>>();
    widget(full(SpacingStep::Lg))
        .children((
            head,
            widget(full(SpacingStep::Md))
                .children(rows)
                .key(format!("file-lookup-result-{index}-rows")),
        ))
        .key(format!("file-lookup-result-{index}"))
        .into_any()
}

/// 「专辑、专辑艺术家写进整个专辑」，默认勾上；没读到同组的文件时只有说明。
fn group_block(
    entry: &EntryView,
    index: usize,
    group: &GroupBox,
    locked: bool,
    view: Signal<LookupView>,
) -> AnyView {
    let result = (entry.plugin_id.clone(), index);
    let plugin_id = entry.plugin_id.clone();
    let whole = group.asks.then(|| {
        tick(
            "写进整组".into(),
            format!("file-lookup-whole-{index}"),
            move || view.with(|view| !view.alone.contains(&result)),
            move || locked,
            move |on| {
                send(LookupMessage::SetWhole {
                    plugin_id: plugin_id.clone(),
                    index,
                    on,
                })
            },
        )
    });
    let (title, note) = (group.title.clone(), group.note.clone());
    choice_box(
        format!("file-lookup-group-{index}"),
        || true,
        move || title.clone(),
        move || note.clone(),
        whole,
    )
}

/// 一个字段：名字在上、值在下，会换掉现有值时再写一行现在是什么，右边「采纳」。
fn field_row(entry: &EntryView, index: usize, row: &CandidateRow, locked: bool) -> AnyView {
    let key = format!("file-lookup-field-{index}-{}", style::key_part(&row.key));
    let mut texts = vec![
        widget(note(&row.label))
            .key(format!("{key}-label"))
            .into_any(),
        widget(line(&row.value))
            .key(format!("{key}-value"))
            .into_any(),
    ];
    if !row.current.is_empty() {
        texts.push(
            widget(note(&format!("现在是「{}」", row.current)))
                .key(format!("{key}-current"))
                .into_any(),
        );
    }
    let content = style::row(SpacingStep::Md)
        .align(AlignSpec::Center)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0));
    widget(style::top_rule(content, SpacingStep::Md))
        .children((
            // 占满按钮以外的宽，长文字在里面折行，不把按钮挤出卡片。
            widget(
                style::column(SpacingStep::Xxs)
                    .grow(1.0)
                    .shrink(1.0)
                    .min_width(LengthSpec::Px(0.0))
                    .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0))),
            )
            .children(texts)
            .key(format!("{key}-texts")),
            adopt_button(
                entry,
                index,
                Some(row.key.clone()),
                "采纳",
                FILL,
                locked || row.waiting,
                format!("{key}-adopt"),
            ),
        ))
        .key(key)
        .into_any()
}

fn adopt_button(
    entry: &EntryView,
    index: usize,
    field: Option<String>,
    label: &str,
    look: ButtonLook,
    locked: bool,
    key: String,
) -> AnyView {
    let plugin_id = entry.plugin_id.clone();
    widget(style::styled_button(label, None, look).disabled(locked))
        .key(key)
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(send(LookupMessage::Adopt {
                plugin_id: plugin_id.clone(),
                index,
                key: field.clone(),
            }))
        })
        .into_any()
}
