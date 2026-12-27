//! 页头那句话里说这个文件夹自己会做的事：
//! 「图片\屏幕截图 里有新文件就收进来，加上标签 截屏，原文件 留着」和「收进这里的都加上标签 参考」。
//!
//! 每个词点了在下面改。规则按编号做键，字按信号绑定：改一条规则，别的词和开着的浮层都不重建。

use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, computed, css, each, fields, signal, untrack, when, widget,
};
use nana_ui::runtime::{
    ActionMenu, ActionMenuItem, Activate, AlignSpec, LengthSpec, NodeStyle, Popover,
    PopoverAlignment, PopoverToggled, SemanticColorRole, TextChanged, TextInput, TextSubmitted,
};
use nana_ui_core::{SpacingStep, TextWeight};

use super::super::ShellViewModel;
use super::super::hot::ModelField;
use super::super::sidebar_view::parts::PopoverOpen;
use super::super::watch::{Editing, WatchMessage, watch_message};
use super::smart_sentence::{spaced_trigger_style, word_look};
use super::style;
use super::toolbar::ItemChecked;
use crate::backend::services::repository::WatchRule;
use crate::shell::field_bind::StyleField;
use crate::theme_map::tiers::{self, Edge};

/// 说「盯着哪里」的浮层宽。
const SOURCE_WIDTH: f32 = 372.0;
/// 写标签的浮层宽。
const TAGS_WIDTH: f32 = 240.0;

/// 这几句要写的东西。
#[derive(Clone, Debug, Default, PartialEq)]
struct View {
    rules: Vec<WatchRule>,
    folder_tags: String,
    editing: Option<Editing>,
}

impl View {
    fn project(model: &ShellViewModel) -> Self {
        Self {
            rules: model.watch.rules.clone(),
            folder_tags: model.watch.folder_tags.join("、"),
            editing: model.watch.editing.clone(),
        }
    }

    fn rule(&self, id: &str) -> Option<&WatchRule> {
        self.rules.iter().find(|rule| rule.rule_id == id)
    }

    /// 收进来就加标签这一句：写了标签，或者正要写。
    fn tags_told(&self) -> bool {
        !self.folder_tags.is_empty() || self.editing == Some(Editing::FolderTags)
    }
}

/// 这几句的常驻信号。
#[derive(Clone, Copy)]
pub(super) struct WatchSignals {
    view: Signal<View>,
    draft: Signal<ModelField>,
}

impl WatchSignals {
    pub(super) fn new(model: &ShellViewModel) -> Self {
        Self {
            view: signal(View::project(model)),
            draft: signal(ModelField::new(&model.watch.draft)),
        }
    }

    /// 写入投影，只写变了的。
    pub(super) fn write(&self, model: &ShellViewModel) {
        self.view.try_set_if_changed(View::project(model));
        if self.draft.defined_at().is_some() {
            self.draft
                .with_untracked(|field| field.sync(&model.watch.draft));
        }
    }

    /// 有没有要说的。
    pub(super) fn told(&self) -> bool {
        self.view
            .with(|view| !view.rules.is_empty() || view.tags_told())
    }
}

/// 接在页头那句话后面的几句。
pub(super) fn words(signals: WatchSignals) -> AnyView {
    let view = signals.view;
    let ids = computed(move || {
        view.with(|view| {
            let ids = view.rules.iter().map(|rule| rule.rule_id.clone());
            ids.collect::<Vec<_>>()
        })
    });
    let rules = each(ids, String::clone, move |id| rule(id, signals))
        .horizontal(tiers::space_px(SpacingStep::Xs))
        .css(css! { flex-wrap: wrap; align-items: center; gap: theme(space-xs); })
        .visible(move || view.with(|view| !view.rules.is_empty()))
        .key("watch-rules");
    let folder = tags_word(
        "folder-tags".into(),
        Editing::FolderTags,
        move || view.with(|view| view.folder_tags.clone()),
        signals,
    );
    let folder = widget(style::row(SpacingStep::Xs).align(AlignSpec::Center))
        .visible(move || view.with(View::tags_told))
        .children((
            widget(style::sentence("收进这里的都加上标签")),
            style::tight(folder, widget(style::full_stop()).into_any()),
        ))
        .key("folder-tags-sentence");
    (rules, folder).into_any()
}

/// 一条规则。
fn rule(id: String, signals: WatchSignals) -> AnyView {
    let view = signals.view;
    let read = {
        let id = id.clone();
        move |pick: fn(&WatchRule) -> String| {
            let id = id.clone();
            move || view.with(|view| view.rule(&id).map(pick).unwrap_or_default())
        }
    };
    let key = style::key_part(&id);
    let paused = {
        let id = id.clone();
        move || view.with(|view| view.rule(&id).is_some_and(|rule| rule.paused))
    };
    let moves = {
        let id = id.clone();
        move || view.with(|view| view.rule(&id).is_some_and(|rule| rule.move_original))
    };
    let mut fate = ActionMenu::new()
        .trigger("收进来以后原文件怎么办")
        .bare_trigger(true)
        .width(200.0)
        .trigger_style(spaced_trigger_style(&[Edge::Left]));
    fate.popover.alignment = PopoverAlignment::Start;
    let choice = |label: &'static str, on: bool| {
        let (id, moves) = (id.clone(), moves.clone());
        widget(ActionMenuItem::new(label))
            .prop::<bool, ItemChecked>(move || moves() == on)
            .on_cx(move |_, _: &Activate, cx| {
                let message = WatchMessage::SetMove(id.clone(), on);
                cx.dispatch_program_all(watch_message(message));
            })
    };
    let fate = widget(fate)
        .trigger(word(
            {
                let moves = moves.clone();
                move || if moves() { "移走" } else { "留着" }.into()
            },
            || false,
        ))
        .children((choice("留着", false), choice("移走，先核对库里那份", true)))
        .key(format!("watch-fate-{key}"));
    let tags = tags_word(
        format!("watch-tags-{key}"),
        Editing::Tags(id.clone()),
        read(|rule| rule.tags.join("、")),
        signals,
    );
    widget(
        style::row(SpacingStep::Xs)
            .wrap(true)
            .align(AlignSpec::Center),
    )
    .children((
        source_word(id, signals),
        widget(style::sentence(""))
            .prop::<String, fields::text::value>(move || {
                if paused() {
                    "先不收了；再盯着时，加上标签"
                } else {
                    "里有新文件就收进来，加上标签"
                }
                .into()
            })
            .key(format!("watch-says-{key}")),
        style::tight(tags, widget(style::sentence("，原文件")).into_any()),
        style::tight(fate.into_any(), widget(style::full_stop()).into_any()),
    ))
    .into_any()
}

/// 盯着的文件夹，只写最后两级；点开看全路径、盯得怎么样，换地方、停下。
fn source_word(id: String, signals: WatchSignals) -> AnyView {
    let view = signals.view;
    let key = style::key_part(&id);
    let read = {
        let id = id.clone();
        move |pick: fn(&WatchRule) -> String| {
            let id = id.clone();
            move || view.with(|view| view.rule(&id).map(pick).unwrap_or_default())
        }
    };
    let panel = {
        let id = id.clone();
        let read = read.clone();
        move || {
            let troubled = read(|rule| rule.problem.clone().unwrap_or_default());
            let fine = troubled.clone();
            let path = read(|rule| rule.source_path.clone());
            let name = style::text(
                untrack(&path),
                13.0,
                TextWeight::Bold,
                SemanticColorRole::Text,
                13.0 * style::LINE_BODY,
            );
            let act = |key: &str,
                       label: fn(bool) -> &'static str,
                       message: fn(String, bool) -> WatchMessage| {
                let (id, state) = (id.clone(), id.clone());
                let paused =
                    move || view.with(|view| view.rule(&state).is_some_and(|rule| rule.paused));
                let now = paused.clone();
                style::text_action(
                    format!("watch-{key}"),
                    move || label(paused()).into(),
                    SemanticColorRole::Accent,
                    || Some(true),
                    move || Some(watch_message(message(id.clone(), untrack(&now)))),
                )
            };
            widget(style::column(SpacingStep::Md).width(LengthSpec::Fill))
                .children((
                    widget(style::wrapping(name))
                        .prop::<String, fields::text::value>(path)
                        .key("watch-path"),
                    widget(style::wrapping(style::small_muted("")))
                        .prop::<String, fields::text::value>(read(note))
                        .visible(move || fine().is_empty())
                        .key("watch-note"),
                    widget(style::wrapping(
                        style::small_muted("").color(SemanticColorRole::Danger),
                    ))
                    .visible({
                        let troubled = troubled.clone();
                        move || !troubled().is_empty()
                    })
                    .prop::<String, fields::text::value>(troubled)
                    .key("watch-problem"),
                    widget(style::row(SpacingStep::Xl).wrap(true)).children((
                        act(
                            "move",
                            |_| "换个文件夹",
                            |id, _| WatchMessage::Pick(Some(id)),
                        ),
                        act("more", |_| "再加一个", |_, _| WatchMessage::Pick(None)),
                        act(
                            "pause",
                            |paused| if paused { "接着盯" } else { "先停一停" },
                            |id, paused| WatchMessage::SetPaused(id, !paused),
                        ),
                        act("remove", |_| "不盯了", |id, _| WatchMessage::Remove(id)),
                    )),
                ))
                .key("watch-source-panel")
                .into_any()
        }
    };
    anchored(
        format!("watch-source-{key}"),
        "盯着哪个文件夹",
        SOURCE_WIDTH,
        Editing::Source(id),
        read(|rule| short(&rule.source_path)),
        panel,
        signals,
    )
}

/// 盯得怎么样。
fn note(rule: &WatchRule) -> String {
    if rule.paused {
        return "停着。再盯着的时候，这中间落下的会补上".into();
    }
    if rule.other_process {
        return "另一个 MomoBako 正在盯着，它关了这边接着盯".into();
    }
    format!(
        "正在盯着，今天收了 {} 项。程序没开时落下的，下次打开会补上",
        rule.collected_today
    )
}

/// 路径的最后两级。
fn short(path: &str) -> String {
    let separator = if path.contains('\\') { '\\' } else { '/' };
    let mut parts = path
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    parts.drain(..parts.len().saturating_sub(2));
    parts.join(&separator.to_string())
}

/// 加什么标签，点了在下面写。没有时写「不加」。
fn tags_word(
    key: String,
    editing: Editing,
    tags: impl Fn() -> String + Send + Clone + 'static,
    signals: WatchSignals,
) -> AnyView {
    let label = move || {
        let tags = tags();
        if tags.is_empty() {
            "不加".into()
        } else {
            tags
        }
    };
    let field = signals.draft.with_untracked(ModelField::signal);
    let panel = move || {
        let mut input = TextInput::new(field.get_untracked())
            .label("加什么标签")
            .placeholder("几个标签用逗号隔开");
        style::bare_input(&mut input);
        let look = input.style.clone();
        widget(style::underlined().width(LengthSpec::Fill))
            .children((widget(input.style(look))
                .model(field)
                .key("watch-tags-input")
                .on_cx(|_, event: &TextChanged, cx| {
                    let text = event.value.to_string();
                    cx.dispatch_program_all(watch_message(WatchMessage::SetText(text)));
                })
                .on_cx(|_, _: &TextSubmitted, cx| {
                    cx.dispatch_program_all(watch_message(WatchMessage::CommitTags));
                }),))
            .into_any()
    };
    anchored(
        key,
        "加什么标签",
        TAGS_WIDTH,
        editing,
        label,
        panel,
        signals,
    )
}

/// 句子里的一个词，点了在下面打开浮层改。写标签的浮层收起就算写好了。
fn anchored(
    key: String,
    name: &'static str,
    width: f32,
    editing: Editing,
    label: impl Fn() -> String + Send + Clone + 'static,
    panel: impl Fn() -> AnyView + Send + 'static,
    signals: WatchSignals,
) -> AnyView {
    let view = signals.view;
    let open = {
        let editing = editing.clone();
        move || view.with(|view| view.editing.as_ref() == Some(&editing))
    };
    let was_open = open.clone();
    // 盯着哪里写在句子开头，前面是上一句的句号。
    let apart: &[Edge] = match editing {
        Editing::Source(_) => &[],
        _ => &[Edge::Left],
    };
    let popover = Popover::new()
        .trigger(name)
        .bare_trigger(true)
        .alignment(PopoverAlignment::Start)
        .gap(tiers::space_px(SpacingStep::Sm))
        .padding(tiers::space_px(SpacingStep::Xl))
        .trigger_style(spaced_trigger_style(apart))
        .width(width);
    widget(popover)
        .prop::<bool, PopoverOpen>(open.clone())
        .trigger(word(label, open.clone()))
        .children((when(open, panel),))
        .key(key)
        .on_cx(move |_, toggled: &PopoverToggled, cx| {
            let message = if toggled.open {
                WatchMessage::Edit(editing.clone())
            } else if !untrack(&was_open) {
                // 已经换到别的词时，这里收起不算收起它。
                return;
            } else if matches!(editing, Editing::Source(_)) {
                WatchMessage::Close
            } else {
                WatchMessage::CommitTags
            };
            cx.dispatch_program_all(watch_message(message));
        })
        .into_any()
}

/// 能点的词：下面一条细线；正在改时浅蓝底、线换成强调色。
fn word(
    label: impl Fn() -> String + Send + Clone + 'static,
    on: impl Fn() -> bool + Send + Clone + 'static,
) -> AnyView {
    let look = move || word_look(on());
    widget(nana_ui::runtime::Stack::row(0.0).style(untrack(&look)))
        .prop::<NodeStyle, StyleField>(look)
        .children((widget(style::body(untrack(&label)).nowrap(true))
            .prop::<String, fields::text::value>(label),))
        .into_any()
}
