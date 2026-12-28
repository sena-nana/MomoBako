//! 右栏里宿主自己知道的几段：能启动它的按钮和开过几次、平台和大小、用什么启动、一起放着的文档。没有的段不出现。

use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{AnyView, IntoView, Signal, computed, dynamic, untrack, widget};
use nana_ui::runtime::{
    ActionMenu, ActionMenuItem, Activate, AlignSpec, LengthSpec, PopoverAlignment, RadiusTier,
    SemanticColorRole, Stack, Text,
};
use nana_ui_core::{SpacingStep, TextWeight};

use super::look::{Choice, Document, LaunchSignals, SideView};
use super::plan::Mark;
use super::{LaunchMessage, launch_message};
use crate::backend::services::mutsuki_host::WorkLanguage;
use crate::shell::ShellMessage;
use crate::shell::files_view::style::{
    self, ButtonLook, Height, Inset, column, row, styled_button,
};
use crate::shell::files_view::{ItemChecked, trigger_style, word_trigger};
use crate::shell::share_bar::{bar, painted};

/// 主按钮的高和图标。
const BUTTON: f32 = 38.0;
const BUTTON_ICON: f32 = 16.0;
/// 图例里的圆点。
const DOT: f32 = 8.0;

fn block(gap: SpacingStep) -> Stack {
    column(gap)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
        .grow(0.0)
        .shrink(0.0)
}

fn words(text: impl Into<String>, role: SemanticColorRole) -> Text {
    style::text(
        text,
        13.0,
        TextWeight::Regular,
        role,
        13.0 * style::LINE_BODY,
    )
}

/// 一句灰字，没有时不占地方。
fn sentence(key: &'static str, text: impl Fn() -> String + Send + Copy + 'static) -> AnyView {
    widget(style::wrapping(words("", SemanticColorRole::Muted)))
        .prop::<String, HiddenWhenEmpty<fields::text::value>>(text)
        .key(key)
        .into_any()
}

/// 夹在星级和备注中间：主按钮，下面写开过几次、现在算在玩还是玩完了。
pub(in crate::shell) fn buttons(signals: LaunchSignals) -> AnyView {
    let view = signals.side;
    widget(block(SpacingStep::Sm))
        .visible(move || view.with(|view| !view.verb.is_empty()))
        .children((
            start(view),
            sentence("launch-usage", move || view.with(|view| view.usage.clone())),
            editor(view),
            state(view),
        ))
        .key("launch-buttons")
        .into_any()
}

/// 强调色的主按钮，图标随清单。
fn start(view: Signal<SideView>) -> AnyView {
    let mark = computed(move || view.with(|view| view.mark));
    dynamic(mark, move |mark: &Mark| {
        let label = move || view.with(|view| view.verb.clone());
        let look = ButtonLook {
            height: Height::Px(BUTTON),
            padding_x: Inset::Step(SpacingStep::Xxl),
            foreground: SemanticColorRole::AccentText,
            background: Some(SemanticColorRole::Accent),
            hover: Some(SemanticColorRole::AccentStrong),
            radius: RadiusTier::Md,
            icon_size: BUTTON_ICON,
            ..ButtonLook::TOOLBAR
        };
        widget(row(SpacingStep::Xs))
            .children((
                widget(styled_button(untrack(label), Some(mark.icon()), look))
                    .prop::<String, fields::button::label>(label)
                    .prop::<bool, fields::button::disabled>(move || view.with(|view| !view.ready))
                    .key("launch-start")
                    .on_cx(|_, _: &Activate, cx| {
                        cx.dispatch_program_all(launch_message(LaunchMessage::Start));
                    }),
            ))
            .into_any()
    })
    .into_any()
}

/// 一句话里能换的词：「前面 词 后面」，点词弹单子。只有一项时就是字。
fn choice(
    key: &'static str,
    (before, after): (&'static str, &'static str),
    of: fn(&SideView) -> Choice,
    empty: &'static str,
    view: Signal<SideView>,
    message: fn(String) -> LaunchMessage,
) -> AnyView {
    let entries = computed(move || view.with(|view| of(view).entries));
    dynamic(entries, move |entries: &Vec<super::plan::Entry>| {
        let word = move || match view.with(|view| of(view).word()) {
            word if word.is_empty() => empty.to_string(),
            word => word,
        };
        let plain = |text: &str| widget(words(text, SemanticColorRole::Muted).nowrap(true));
        let middle = if entries.len() < 2 {
            widget(words(untrack(word), SemanticColorRole::Text).nowrap(true))
                .prop::<String, fields::text::value>(word)
                .into_any()
        } else {
            let mut menu = ActionMenu::new()
                .trigger(before)
                .bare_trigger(true)
                .width(220.0)
                .trigger_style(trigger_style());
            menu.popover.alignment = PopoverAlignment::Start;
            let items = entries.iter().enumerate().map(|(at, entry)| {
                let chosen = entry.key.clone();
                widget(ActionMenuItem::new(entry.label.clone()))
                    .prop::<bool, ItemChecked>(move || view.with(|view| of(view).at == Some(at)))
                    .key(format!("{key}-{}", style::key_part(&entry.key)))
                    .on_cx(move |_, _: &Activate, cx| {
                        cx.dispatch_program_all(launch_message(message(chosen.clone())));
                    })
            });
            widget(menu)
                .trigger(word_trigger(key, word))
                .children(items.collect::<Vec<_>>())
                .into_any()
        };
        widget(row(SpacingStep::Xs).align(AlignSpec::Center).wrap(true))
            .children((
                plain(before),
                middle,
                (!after.is_empty()).then(|| plain(after)),
            ))
            .into_any()
    })
    .into_any()
}

/// 「用 VS Code 打开」。没有装编辑器时说会打开文件夹。
fn editor(view: Signal<SideView>) -> AnyView {
    let found =
        computed(move || view.with(|view| view.editor.then_some(!view.entry.entries.is_empty())));
    dynamic(found, move |found: &Option<bool>| match found {
        None => ().into_any(),
        Some(false) => widget(style::wrapping(words(
            "没有找到代码编辑器，会打开它的文件夹",
            SemanticColorRole::Muted,
        )))
        .into_any(),
        Some(true) => choice(
            "launch-editor",
            ("用", "打开"),
            |view| view.entry.clone(),
            "",
            view,
            LaunchMessage::Entry,
        ),
    })
    .into_any()
}

/// 「现在算 在玩」。
fn state(view: Signal<SideView>) -> AnyView {
    let some = computed(move || view.with(|view| !view.state.entries.is_empty()));
    dynamic(some, move |some: &bool| match some {
        false => ().into_any(),
        true => choice(
            "launch-state",
            ("现在算", ""),
            |view| view.state.clone(),
            "还没定",
            view,
            LaunchMessage::State,
        ),
    })
    .into_any()
}

/// 备注和标签下面的几段。
pub(in crate::shell) fn aside(signals: LaunchSignals) -> AnyView {
    let view = signals.side;
    widget(block(SpacingStep::Xxl))
        .visible(move || view.with(|view| !view.verb.is_empty()))
        .children((
            note(view),
            languages(view),
            facts(view),
            commit(view),
            documents(view),
        ))
        .key("launch-aside")
        .into_any()
}

/// 看不了里面时的原因。
fn note(view: Signal<SideView>) -> AnyView {
    let note = move || view.with(|view| view.note.clone());
    widget(block(SpacingStep::Xs).align(AlignSpec::Start))
        .visible(move || !note().is_empty())
        .children((
            sentence("launch-note", note),
            style::text_action(
                "launch-retry",
                || "重试".into(),
                SemanticColorRole::Accent,
                || Some(true),
                || Some(launch_message(LaunchMessage::Retry)),
            ),
        ))
        .into_any()
}

/// 语言的比例条和图例。
fn languages(view: Signal<SideView>) -> AnyView {
    let shown = computed(move || view.with(|view| view.languages.clone()));
    dynamic(shown, |languages: &Vec<WorkLanguage>| {
        if languages.is_empty() {
            return ().into_any();
        }
        let legend = languages.iter().map(|one| {
            let dot = style::fixed(Stack::row(0.0), DOT, DOT).radius(RadiusTier::Full);
            let text = format!("{} {:.0}%", one.name, one.percent);
            widget(row(SpacingStep::Xs).align(AlignSpec::Center)).children((
                widget(painted(dot, one)),
                widget(words(text, SemanticColorRole::Muted).nowrap(true)),
            ))
        });
        widget(block(SpacingStep::Sm))
            .children((
                bar(languages),
                widget(row(SpacingStep::Lg).wrap(true).width(LengthSpec::Fill))
                    .children(legend.collect::<Vec<_>>()),
            ))
            .key("launch-languages")
            .into_any()
    })
    .into_any()
}

/// 平台、大小、签名、校验值、用什么启动、存档在哪。
fn facts(view: Signal<SideView>) -> AnyView {
    let lines = computed(move || {
        view.with(|view| {
            let lines = view.facts.iter().chain(&view.sizes);
            lines.cloned().collect::<Vec<_>>()
        })
    });
    let lines = dynamic(lines, |lines: &Vec<String>| {
        let line = |line: &String| {
            widget(style::wrapping(words(
                line.clone(),
                SemanticColorRole::Muted,
            )))
        };
        widget(block(SpacingStep::Xxs))
            .children(lines.iter().map(line).collect::<Vec<_>>())
            .key("launch-facts")
            .into_any()
    });
    let save = move || view.with(|view| view.save.clone());
    let file = computed(move || view.with(|view| !view.editor && !view.entry.entries.is_empty()));
    let entry = dynamic(file, move |file: &bool| match file {
        false => ().into_any(),
        true => choice(
            "launch-entry",
            ("用", "启动"),
            |view| view.entry.clone(),
            "",
            view,
            LaunchMessage::Entry,
        ),
    });
    widget(block(SpacingStep::Xs).align(AlignSpec::Start))
        .children((
            lines,
            sentence("launch-signer", move || {
                view.with(|view| view.signer.clone())
            }),
            checksum(view),
            entry,
            widget(row(SpacingStep::Xs).align(AlignSpec::Center).wrap(true))
                .visible(move || !save().is_empty())
                .children((
                    widget(words("存档在", SemanticColorRole::Muted).nowrap(true)),
                    style::text_action(
                        "launch-save",
                        save,
                        SemanticColorRole::Accent,
                        || Some(true),
                        || Some(launch_message(LaunchMessage::OpenSave)),
                    ),
                )),
        ))
        .into_any()
}

/// 「SHA-256 9c41 7be0 … 55d2 复制」；大文件点了才算。
fn checksum(view: Signal<SideView>) -> AnyView {
    let short = move || {
        view.with(|view| match view.checksum.0.is_empty() {
            true => view.check_note.clone(),
            false => format!("SHA-256 {}", view.checksum.0),
        })
    };
    let action = move || {
        view.with(|view| {
            (!view.checksum.1.is_empty())
                .then_some("复制")
                .or(view.check.then_some("算一下 SHA-256"))
        })
    };
    widget(row(SpacingStep::Sm).align(AlignSpec::Center).wrap(true))
        .visible(move || !short().is_empty() || action().is_some())
        .children((
            widget(words("", SemanticColorRole::Muted))
                .prop::<String, HiddenWhenEmpty<fields::text::value>>(short)
                .key("launch-checksum"),
            style::text_action(
                "launch-checksum-action",
                move || action().unwrap_or_default().to_string(),
                SemanticColorRole::Accent,
                move || action().map(|_| true),
                move || {
                    let sum = view.with(|view| view.checksum.1.clone());
                    Some(launch_message(match sum.is_empty() {
                        true => LaunchMessage::Checksum,
                        false => LaunchMessage::Copy(sum),
                    }))
                },
            ),
        ))
        .into_any()
}

fn heading(text: impl Into<String>) -> AnyView {
    widget(words(text, SemanticColorRole::Muted)).into_any()
}

/// 最近一次提交。
fn commit(view: Signal<SideView>) -> AnyView {
    let shown = computed(move || view.with(|view| view.commit.clone()));
    dynamic(shown, |commit: &Option<(String, String)>| match commit {
        None => ().into_any(),
        Some((message, place)) => widget(block(SpacingStep::Xxs))
            .children((
                heading("最近一次提交"),
                widget(style::wrapping(words(
                    message.clone(),
                    SemanticColorRole::Text,
                ))),
                widget(style::wrapping(words(
                    place.clone(),
                    SemanticColorRole::Muted,
                ))),
            ))
            .key("launch-commit")
            .into_any(),
    })
    .into_any()
}

/// 一起放着的文档和文件夹，点了就去看。
fn documents(view: Signal<SideView>) -> AnyView {
    let shown =
        computed(move || view.with(|view| (view.documents_title.clone(), view.documents.clone())));
    dynamic(shown, |(title, documents): &(String, Vec<Document>)| {
        if documents.is_empty() {
            return ().into_any();
        }
        widget(block(SpacingStep::Sm))
            .children((
                heading(title.clone()),
                widget(block(SpacingStep::Xxs).align(AlignSpec::Start))
                    .children(documents.iter().map(document).collect::<Vec<_>>()),
            ))
            .key("launch-documents")
            .into_any()
    })
    .into_any()
}

fn document(document: &Document) -> AnyView {
    let title = document.title.clone();
    let path = document.path.clone();
    let open =
        move || -> Option<ShellMessage> { Some(launch_message(LaunchMessage::Open(path.clone()))) };
    widget(row(SpacingStep::Xxs).align(AlignSpec::Center))
        .children((
            style::text_action(
                format!("launch-document-{}", style::key_part(&document.path)),
                move || title.clone(),
                SemanticColorRole::Accent,
                || Some(true),
                open,
            ),
            (!document.count.is_empty()).then(|| {
                widget(words(document.count.clone(), SemanticColorRole::Muted).nowrap(true))
            }),
        ))
        .into_any()
}
