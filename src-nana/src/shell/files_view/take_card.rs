//! 导出写成的一句话：「存成 JPEG，长边不超过 2000，画质 85，放到 桌面\交付，名字 照原样」，词点开就改。
//!
//! 选了几项时在详情里是一张浅底的卡片，对话框（`workspace_dialogs/export.rs`）里没有底，按钮在底栏。写什么由
//! `shell/take/export_view.rs` 投影。

use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{AnyView, IntoView, Signal, computed, each, signal, widget};
use nana_ui::runtime::{
    ActionMenu, ActionMenuItem, Activate, AlignSpec, LengthSpec, PopoverAlignment, Progress,
    RadiusTier, SemanticColorRole, Stack, Text,
};
use nana_ui_core::{ButtonKind, ControlSize, SpacingStep, TextWeight};

use super::super::ShellViewModel;
use super::super::take::{ExportMessage, ExportView, FormatChoice, TakeMessage, message};
use super::style::{self, ButtonLook};
use super::toolbar::ItemChecked;
use super::words::{self, Words};
use crate::backend::services::repository::TakeNaming;
use crate::theme_map::tiers::{self, Edge};

const EDGES: [Option<u32>; 6] = [
    None,
    Some(1280),
    Some(1600),
    Some(2000),
    Some(2560),
    Some(3840),
];
const QUALITIES: [u8; 5] = [60, 75, 85, 92, 100];
const NAMINGS: [(TakeNaming, &str); 3] = [
    (TakeNaming::Original, "照原样"),
    (TakeNaming::Numbered, "只编号"),
    (TakeNaming::NumberedOriginal, "编号加原名"),
];

/// 详情里那张导出卡片的常驻信号。
#[derive(Clone, Copy)]
pub(super) struct TakeCardSignals(Signal<ExportView>);

impl TakeCardSignals {
    pub(super) fn new(model: &ShellViewModel) -> Self {
        Self(signal(ExportView::card(model)))
    }

    pub(super) fn write(&self, model: &ShellViewModel) {
        self.0.try_set_if_changed(ExportView::card(model));
    }
}

fn send(export: ExportMessage) -> super::super::ShellMessage {
    message(TakeMessage::Export(export))
}

fn full(step: SpacingStep) -> Stack {
    style::column(step)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
}

fn small(role: SemanticColorRole) -> Text {
    style::wrapping(style::text(
        "",
        13.0,
        TextWeight::Regular,
        role,
        13.0 * style::LINE_BODY,
    ))
}

/// 详情里的导出：一张浅底卡片，下面是转不了的提醒和上一次的结果。
pub(super) fn export_card(signals: TakeCardSignals) -> AnyView {
    let view = signals.0;
    let idle = move || view.with(|view| view.running.is_none());
    let run = widget(
        nana_ui::runtime::Button::new("导出")
            .kind(ButtonKind::Primary)
            .size(ControlSize::Large),
    )
    .prop::<String, fields::button::label>(move || view.with(|view| view.button.clone()))
    .key("take-export-run")
    .on_cx(|_, _: &Activate, cx| cx.dispatch_program_all(send(ExportMessage::Run)));
    let buttons = widget(style::row(SpacingStep::Lg).align(AlignSpec::Center))
        .visible(idle)
        .children((run, estimate(view)))
        .key("take-export-row");
    let frame = tiers::pad_xy(
        full(SpacingStep::Lg)
            .surface(SemanticColorRole::Subtle)
            .radius(RadiusTier::Lg),
        SpacingStep::Xl,
        SpacingStep::Xl,
    );
    widget(full(SpacingStep::Lg))
        .visible(move || view.with(|view| view.shown))
        .children((
            widget(frame)
                .children((sentence(view), buttons, progress(view)))
                .key("take-export-card"),
            outcome(view),
        ))
        .key("take-export")
        .into_any()
}

/// 「约 3.2 MB」，估不出来时不占位。
pub(in crate::shell) fn estimate(view: Signal<ExportView>) -> AnyView {
    widget(small(SemanticColorRole::Muted))
        .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || {
            view.with(|view| view.estimate.clone())
        })
        .key("take-export-estimate")
        .into_any()
}

/// 整库导出时说它少了什么，别的时候不占位。
pub(in crate::shell) fn limits(view: Signal<ExportView>) -> AnyView {
    widget(small(SemanticColorRole::Muted))
        .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || {
            view.with(|view| view.limits.clone())
        })
        .key("take-export-limits")
        .into_any()
}

/// 那句话。
pub(in crate::shell) fn sentence(view: Signal<ExportView>) -> AnyView {
    let look = Words::CARD;
    let choice =
        move |label: String, key: String, on: fn(&ExportView, &Choice) -> bool, choice: Choice| {
            let checked = choice.clone();
            widget(ActionMenuItem::new(label))
                .prop::<bool, ItemChecked>(move || view.with(|view| on(view, &checked)))
                .key(key)
                .on_cx(move |_, _: &Activate, cx| cx.dispatch_program_all(send(choice.message())))
                .into_any()
        };
    let formats = each(
        computed(move || view.with(|view| view.formats.clone())),
        FormatChoice::clone,
        move |format| {
            let key = format!("take-format-{}", format.id.as_deref().unwrap_or("original"));
            let on = |view: &ExportView, choice: &Choice| matches!(choice, Choice::Format(one) if one.label == view.format);
            choice(format.label.clone(), key, on, Choice::Format(format))
        },
    );
    let edges = EDGES.map(|edge| {
        let label = edge.map_or_else(|| "不变".to_string(), |edge| edge.to_string());
        let on = |view: &ExportView, choice: &Choice| matches!(choice, Choice::Edge(one) if *one == view.max_edge);
        choice(label.clone(), format!("take-edge-{label}"), on, Choice::Edge(edge))
    });
    let qualities = QUALITIES.map(|quality| {
        let on = |view: &ExportView, choice: &Choice| matches!(choice, Choice::Quality(one) if *one == view.quality);
        choice(quality.to_string(), format!("take-quality-{quality}"), on, Choice::Quality(quality))
    });
    let namings = NAMINGS.map(|(naming, label)| {
        let on = |view: &ExportView, choice: &Choice| matches!(choice, Choice::Naming(one) if *one == view.naming);
        choice(label.into(), format!("take-naming-{naming:?}"), on, Choice::Naming(naming))
    });
    let metadata = [(false, "不带"), (true, "带上")].map(|(with, label)| {
        let on = |view: &ExportView, choice: &Choice| matches!(choice, Choice::Metadata(one) if *one == view.metadata);
        choice(label.into(), format!("take-metadata-{with}"), on, Choice::Metadata(with))
    });
    let places = [
        ("放进文件夹…", "take-place-folder", Choice::Folder),
        ("打包成 ZIP…", "take-place-archive", Choice::Archive),
    ]
    .map(|(label, key, place)| choice(label.into(), key.into(), |_, _| false, place));
    let word = move |label: fn(&ExportView) -> String| {
        look.word(move || view.with(|view| label(view)), || false)
    };
    let always = |_: &ExportView| true;
    let clause = |key: &'static str,
                  before: fn(&ExportView) -> &'static str,
                  label: fn(&ExportView) -> String,
                  name: &'static str,
                  items: Vec<AnyView>,
                  after: &'static str,
                  shown: fn(&ExportView) -> bool| {
        let mut menu = ActionMenu::new()
            .trigger(name)
            .bare_trigger(true)
            .width(MENU)
            .trigger_style(match after {
                "" => words::trigger_style(),
                _ => words::spaced_trigger_style(&[Edge::Left]),
            });
        menu.popover.alignment = PopoverAlignment::Start;
        let shown = move || view.with(shown);
        [
            widget(look.plain(""))
                .prop::<String, fields::text::value>(move || view.with(before).to_string())
                .visible(shown)
                .into_any(),
            // 逗号跟着前面的词，不单独折到下一行开头。
            widget(Stack::row(0.0))
                .visible(shown)
                .children((style::tight(
                    widget(menu)
                        .trigger(word(label))
                        .children(items)
                        .key(key)
                        .into_any(),
                    widget(look.plain(after)).into_any(),
                ),))
                .into_any(),
        ]
    };
    let parts = [
        clause(
            "take-format",
            |_| "存成",
            |view| view.format.clone(),
            "存成什么格式",
            vec![formats.into_any()],
            "，",
            always,
        ),
        clause(
            "take-edge",
            |view| {
                if view.max_edge.is_some() {
                    "长边不超过"
                } else {
                    "大小"
                }
            },
            |view| {
                view.max_edge
                    .map_or_else(|| "不变".into(), |edge| edge.to_string())
            },
            "图片改到多大",
            edges.into(),
            "，",
            always,
        ),
        clause(
            "take-quality",
            |_| "画质",
            |view| view.quality.to_string(),
            "画质",
            qualities.into(),
            "，",
            |view| view.asks_quality,
        ),
        clause(
            "take-place",
            |view| if view.archive { "打包成" } else { "放到" },
            |view| view.place.clone(),
            "导出到哪",
            places.into(),
            "，",
            always,
        ),
        clause(
            "take-naming",
            |_| "名字",
            |view| {
                NAMINGS
                    .iter()
                    .find(|(naming, _)| *naming == view.naming)
                    .map(|(_, label)| (*label).to_string())
                    .unwrap_or_default()
            },
            "名字怎么取",
            namings.into(),
            "，",
            |view| view.names,
        ),
        clause(
            "take-metadata",
            |_| "标签和备注",
            |view| if view.metadata { "带上" } else { "不带" }.into(),
            "标签和备注带不带",
            metadata.into(),
            "",
            always,
        ),
    ];
    widget(words::row().width(LengthSpec::Fill))
        .children(parts.into_iter().flatten().collect::<Vec<_>>())
        .key("take-export-sentence")
        .into_any()
}

/// 词下面的菜单宽。主题没有这一档，照写像素。
const MENU: f32 = 180.0;

/// 菜单里的一项改什么。
#[derive(Clone, Debug, PartialEq)]
enum Choice {
    Format(FormatChoice),
    Edge(Option<u32>),
    Quality(u8),
    Naming(TakeNaming),
    Metadata(bool),
    Folder,
    Archive,
}

impl Choice {
    fn message(&self) -> ExportMessage {
        match self.clone() {
            Self::Format(format) => ExportMessage::Format {
                format: format.id,
                plugin_id: format.plugin_id,
            },
            Self::Edge(edge) => ExportMessage::MaxEdge(edge),
            Self::Quality(quality) => ExportMessage::Quality(quality),
            Self::Naming(naming) => ExportMessage::Naming(naming),
            Self::Metadata(with) => ExportMessage::Metadata(with),
            Self::Folder => ExportMessage::ChooseFolder,
            Self::Archive => ExportMessage::ChooseArchive,
        }
    }
}

/// 正在导：第几个和哪个文件、取消、进度条。
pub(in crate::shell) fn progress(view: Signal<ExportView>) -> AnyView {
    let text = move || {
        view.with(|view| {
            let running = view.running.as_ref();
            running.map(|run| run.text.clone()).unwrap_or_default()
        })
    };
    let percent = move || view.with(|view| view.running.as_ref().and_then(|run| run.percent));
    let cancelling =
        move || view.with(|view| view.running.as_ref().is_some_and(|run| run.cancelling));
    let mut bar = Progress::new(0.0, 100.0).track(SemanticColorRole::BorderSoft);
    std::sync::Arc::make_mut(&mut bar.style.layout).width = Some(LengthSpec::Fill);
    widget(full(SpacingStep::Md))
        .visible(move || view.with(|view| view.running.is_some()))
        .children((
            widget(
                style::row(SpacingStep::Md)
                    .align(AlignSpec::Center)
                    .width(LengthSpec::Fill)
                    .min_width(LengthSpec::Px(0.0)),
            )
            .children((
                widget(small(SemanticColorRole::Text))
                    .prop::<String, fields::text::value>(text)
                    .key("take-export-status"),
                widget(style::styled_button("取消", None, ButtonLook::QUIET))
                    .prop::<bool, fields::button::disabled>(cancelling)
                    .key("take-export-cancel")
                    .on_cx(|_, _: &Activate, cx| {
                        cx.dispatch_program_all(send(ExportMessage::Cancel));
                    }),
            )),
            widget(bar)
                .prop::<f64, fields::progress::value>(move || {
                    f64::from(percent().unwrap_or_default())
                })
                .prop::<bool, fields::progress::indeterminate>(move || percent().is_none())
                .key("take-export-progress"),
        ))
        .key("take-export-running")
        .into_any()
}

/// 转不了的提醒、上一次导完的结果和没导成的。
pub(in crate::shell) fn outcome(view: Signal<ExportView>) -> AnyView {
    let trouble = each(
        computed(move || view.with(|view| view.trouble.clone())),
        String::clone,
        |line| {
            let mut text = small(SemanticColorRole::Danger);
            text.value = line.into();
            widget(text).into_any()
        },
    )
    .key("take-export-trouble");
    widget(full(SpacingStep::Sm))
        .visible(move || {
            view.with(|view| {
                !view.note.is_empty() || !view.done.is_empty() || !view.trouble.is_empty()
            })
        })
        .children((
            widget(small(SemanticColorRole::Muted))
                .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || {
                    view.with(|view| view.note.clone())
                })
                .key("take-export-note"),
            widget(small(SemanticColorRole::Text))
                .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || {
                    view.with(|view| view.done.clone())
                })
                .key("take-export-done"),
            trouble,
            // 包一层，不然字会撑满整行、居中。
            widget(Stack::row(0.0)).children((style::text_action(
                "take-export-show",
                || "看看导出来的".into(),
                SemanticColorRole::Accent,
                move || view.with(|view| view.output).then_some(true),
                || Some(send(ExportMessage::ShowOutput)),
            ),)),
        ))
        .key("take-export-outcome")
        .into_any()
}
