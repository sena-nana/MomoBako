//! 条件浮层：点搜索框里的一枚小片或那句话里的一个词，在它下面打开，改动马上生效。
//!
//! 浮层是 NanaUI 的 `Popover`，触发器就是小片或词本身（[`anchored`]）。里面按字段换：从取值里挑、
//! 数值的分布加两个滑块、时间的两头加最近几天、或者几个字。底下一行是「改成「或」」和「去掉这一条」。
//!
//! 只有开着的那一处才建里面的内容；内容按字段绑定，拖滑块、点取值都不重建。

use nana_ui::runtime::view::{
    AnyView, FieldWrite, IntoView, Signal, css, each, fields as node_fields, untrack, when, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, BoxPaint, Button, Divider, FocusWithinChanged, JustifySpec, LayoutBox,
    LengthSpec, ListItem, NodeStyle, PaintContext, Painter, Popover, PopoverAlignment,
    PopoverToggled, RadiusTier, ScrollAxes, ScrollView, SemanticColorRole, Stack, TextChanged,
    TextInput, TextSubmitted,
};
use nana_ui::widgets::{RangeSpanField, RangeSpanInput, range_span_track_inset};
use nana_ui_core::{ControlSize, SemanticColorMix, SpacingStep, TextWeight};

use super::super::admin::style::key_part;
use super::super::field_bind::StyleField;
use super::super::files_view::style::{self, ButtonLook, Height, Inset};
use super::super::finder_view::dot;
use super::super::hot::ModelField;
use super::super::inspect_search_view::swatch_color;
use super::super::sidebar_view::parts::{self, ActiveTone, PopoverOpen};
use super::Path;
use super::editor::{self, EditorMessage, Place, Wanted};
use super::editor_state::{Body, Chart, EditorSignals, Kind, Pick, Preset, Tab, ValueRow};
use crate::theme_map::tiers::{self, Edge};

/// 挑取值的浮层宽，和有分布图的宽。
const NARROW: f32 = 300.0;
const WIDE: f32 = 362.0;
/// 取值一行的高度，和列表最高多少。
const ROW_HEIGHT: f32 = 34.0;
const LIST_HEIGHT: f32 = 272.0;
/// 分布图的高度、选中那一段的浓淡、柱子之间的空。
const CHART_HEIGHT: f32 = 68.0;
const PICKED_BAR: f32 = 0.55;
const BAR_GAP: f32 = 2.0;
/// 数的输入框宽，日期的要宽一些。
const NUMBER_WIDTH: f32 = 78.0;
const DAY_WIDTH: f32 = 104.0;
/// 色点直径。
const DOT: f32 = 12.0;

/// 一枚小片或一个词，点了在下面打开浮层改它。`path` 是它在条件里的位置，`label` 是它现在怎么写。
pub(crate) fn anchored(
    key: String,
    label: impl Fn() -> String + Send + 'static,
    (place, path): (Place, Path),
    signals: EditorSignals,
    trigger: AnyView,
    trigger_style: NodeStyle,
) -> AnyView {
    let open = {
        let (place, path) = (place.clone(), path.clone());
        move || signals.editing(&place, &path)
    };
    let was_open = open.clone();
    let name = move || format!("改 {}", label());
    let popover = Popover::new()
        .trigger(untrack(&name))
        .bare_trigger(true)
        .alignment(PopoverAlignment::Start)
        .gap(tiers::space_px(SpacingStep::Sm))
        .padding(tiers::space_px(SpacingStep::Md))
        .trigger_style(trigger_style)
        .width(NARROW);
    let width = move || match signals.body.with(|body| body.kind) {
        Kind::Number | Kind::Time => WIDE,
        Kind::Values | Kind::Text => NARROW,
    };
    widget(popover)
        .prop::<bool, PopoverOpen>(open.clone())
        .prop::<f32, PopoverWidth>(width)
        .prop::<String, PopoverName>(name)
        .trigger(trigger)
        .children((when(open, move || panel(signals)),))
        .key(key)
        .on_cx(move |_, toggled: &PopoverToggled, cx| {
            if toggled.open {
                cx.dispatch_program_all(editor::message(EditorMessage::Edit {
                    place: place.clone(),
                    path: path.clone(),
                }));
            } else if untrack(&was_open) {
                // 已经换到别的一条时，这里收起不算收起它。
                cx.dispatch_program_all(editor::message(EditorMessage::Close));
            }
        })
        .into_any()
}

/// 触发器的读屏名随条件换。
struct PopoverName;

impl FieldWrite<Popover, String> for PopoverName {
    const FIELD: &'static str = "Popover.trigger";

    fn write(target: &mut Popover, name: String) {
        target.trigger = name.into();
    }

    fn differs(target: &Popover, name: &String) -> bool {
        *target.trigger != **name
    }
}

/// 浮层的宽度随控件换。
struct PopoverWidth;

impl FieldWrite<Popover, f32> for PopoverWidth {
    const FIELD: &'static str = "Popover.width";

    fn write(target: &mut Popover, width: f32) {
        target.width = width;
    }

    fn differs(target: &Popover, width: &f32) -> bool {
        target.width != *width
    }
}

/// 浮层里的内容。
fn panel(signals: EditorSignals) -> AnyView {
    let EditorSignals { body, tabs, .. } = signals;
    let is = move |kind: Kind| move || body.with(|body| body.kind == kind);
    let tabs = each(tabs, Tab::clone, move |tab| tab_chip(tab, signals))
        .horizontal(tiers::space_px(SpacingStep::Xs))
        .css(css! { flex-wrap: wrap; gap: theme(space-xs); })
        .visible(move || tabs.with(|tabs| !tabs.is_empty()))
        .key("condition-tabs");
    let note = widget(style::wrapping(style::small_muted("")))
        .prop::<String, node_fields::text::value>(move || body.with(|body| body.note.clone()))
        .visible(move || body.with(|body| !body.note.is_empty()))
        .key("condition-note");
    let retry = style::text_action(
        "condition-retry",
        || "重试".into(),
        SemanticColorRole::Accent,
        move || body.with(|body| body.failed.then_some(true)),
        || Some(editor::message(EditorMessage::Retry)),
    );
    widget(style::column(SpacingStep::Sm))
        .children((
            tabs,
            wanted_row(body),
            when(is(Kind::Values), move || values(signals)),
            when(is(Kind::Text), move || words(signals)),
            when(is(Kind::Number), move || numbers(signals)),
            when(is(Kind::Time), move || days(signals)),
            widget(style::wrapping(
                style::small_muted("").color(SemanticColorRole::Danger),
            ))
            .prop::<String, node_fields::text::value>(move || body.with(|body| body.wrong.clone()))
            .visible(move || body.with(|body| !body.wrong.is_empty()))
            .key("condition-wrong"),
            note,
            retry,
            foot(body),
        ))
        .key("condition-editor")
        .into_any()
}

/// 一枚圆头的小按钮，选中时底深一档、字加粗。
fn choice(label: &str, on: bool, filled: bool) -> Button {
    let look = ButtonLook {
        height: Height::Control(ControlSize::Small),
        padding_x: Inset::Step(SpacingStep::Lg),
        foreground: if on || filled {
            SemanticColorRole::Text
        } else {
            SemanticColorRole::Muted
        },
        background: (on || filled).then_some(SemanticColorRole::Hover),
        radius: RadiusTier::Full,
        ..ButtonLook::TOOLBAR
    };
    let mut button = style::styled_button(label, None, look);
    let weight = if on {
        TextWeight::Bold
    } else {
        TextWeight::Regular
    };
    crate::theme_map::control_weight(std::sync::Arc::make_mut(&mut button.style.layout), weight);
    button
}

fn tab_chip(tab: Tab, signals: EditorSignals) -> AnyView {
    let Tab { path, label } = tab;
    let current = path.clone();
    let on = move || {
        let mut open = false;
        signals.at.with(|at| {
            open = at.as_ref().is_some_and(|(_, path)| *path == current);
        });
        open
    };
    let look = label.clone();
    widget(choice(&label, false, false))
        .prop::<NodeStyle, StyleField>(move || choice(&look, on(), false).style)
        .key(format!("condition-tab-{}", key_part(&format!("{path:?}"))))
        .on_cx(move |_, _: &Activate, cx| {
            let place = signals
                .at
                .with_untracked(|at| at.clone().map(|(place, _)| place));
            if let Some(place) = place {
                cx.dispatch_program_all(editor::message(EditorMessage::Edit {
                    place,
                    path: path.clone(),
                }));
            }
        })
        .into_any()
}

/// 有、没有、一个都没标。
fn wanted_row(body: Signal<Body>) -> AnyView {
    let chip = move |wanted: Wanted, key: &'static str| {
        let label = move || {
            body.with(|body| {
                let mut wants = body.wants.iter();
                wants
                    .find(|(offered, _)| *offered == wanted)
                    .map(|(_, label)| *label)
            })
        };
        let look = move || {
            let on = body.with(|body| body.wanted == Some(wanted));
            choice(label().unwrap_or_default(), on, false).style
        };
        widget(choice(untrack(label).unwrap_or_default(), false, false))
            .prop::<NodeStyle, StyleField>(look)
            .prop::<String, node_fields::button::label>(move || label().unwrap_or_default().into())
            .visible(move || label().is_some())
            .key(key)
            .on_cx(move |_, _: &Activate, cx| {
                cx.dispatch_program_all(editor::message(EditorMessage::Want(wanted)));
            })
    };
    widget(style::row(SpacingStep::Xs))
        .visible(move || body.with(|body| !body.wants.is_empty()))
        .children((
            chip(Wanted::Yes, "condition-want-yes"),
            chip(Wanted::No, "condition-want-no"),
            chip(Wanted::Missing, "condition-want-missing"),
        ))
        .key("condition-want")
        .into_any()
}

/// 从取值里挑，后面写各有多少项。列不全时底下能把取值打出来。
fn values(signals: EditorSignals) -> AnyView {
    let EditorSignals { body, values, .. } = signals;
    let rows =
        each(values, ValueRow::clone, move |row| value_row(row, body)).key("condition-values");
    let list = widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.max_height = Some(LengthSpec::Px(LIST_HEIGHT));
        layout.width = Some(LengthSpec::Fill);
    }))
    .visible(move || {
        values.with(|values| !values.is_empty())
            && body.with(|body| body.wanted != Some(Wanted::Missing))
    })
    .children((rows,))
    .key("condition-values-scroll");
    let typed = typed_words(
        signals.text,
        "condition-value-input",
        "打出别的取值，回车加上",
        false,
    )
    .into_any();
    let typed = widget(padded_row())
        .visible(move || body.with(|body| body.typed && body.wanted != Some(Wanted::Missing)))
        .children((typed,));
    widget(style::column(SpacingStep::Xs))
        .children((list, typed))
        .into_any()
}

fn padded_row() -> Stack {
    style::row(SpacingStep::Md)
        .align(AlignSpec::Center)
        .width(LengthSpec::Fill)
        .with_layout(|layout| tiers::padding(layout, &Edge::X, SpacingStep::Md))
}

fn value_row(row: ValueRow, body: Signal<Body>) -> AnyView {
    let ValueRow {
        value,
        label,
        count,
        color,
    } = row;
    let mut look = parts::row_style(
        Height::Px(ROW_HEIGHT),
        Some(SpacingStep::Md),
        Some(SpacingStep::Md),
        Some(SpacingStep::Md),
        ActiveTone::Accent,
        false,
    );
    look.interaction.selected.foreground = Some(SemanticColorRole::Text);
    look.interaction.selected_hovered = look.interaction.selected;
    look.interaction.selected_pressed = look.interaction.selected;
    let current = value.to_lowercase();
    let on = move || {
        body.with(|body| {
            let mut chosen = body.chosen.iter();
            chosen.any(|chosen| chosen.to_lowercase() == current)
        })
    };
    let text = {
        let (label, on) = (label.clone(), on.clone());
        move || {
            let weight = if on() {
                TextWeight::Bold
            } else {
                TextWeight::Regular
            };
            parts::fill_text(label.clone(), 13.0, weight)
        }
    };
    widget(ListItem::new(label).style(look))
        .prop::<bool, node_fields::list_item::selected>(on)
        .content(
            widget(
                Stack::fill_row(0.0)
                    .gap_step(SpacingStep::Md)
                    .align(AlignSpec::Center)
                    .min_width(LengthSpec::Px(0.0)),
            )
            .children((
                color.then(|| widget(dot(swatch_color(&value), DOT, None))),
                widget(untrack(&text)).prop::<NodeStyle, StyleField>(move || text().style),
                count.map(|count| widget(style::small_muted(count.to_string()))),
            )),
        )
        .key(format!("condition-value-{}", key_part(&value)))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(editor::message(EditorMessage::Toggle(value.clone())));
        })
        .into_any()
}

/// 名字、路径这样只能打几个字找的。
fn words(signals: EditorSignals) -> AnyView {
    widget(padded_row())
        .children((
            typed_words(signals.text, "condition-text-input", "写几个字", true),
            found(signals.body),
        ))
        .into_any()
}

/// 打字的一格。`on_leave` 为真时离开也算打完，否则只认回车。
fn typed_words(
    field: ModelField,
    key: &'static str,
    hint: &'static str,
    on_leave: bool,
) -> AnyView {
    let mut input = TextInput::new(field.signal().get_untracked())
        .label(hint)
        .placeholder(hint);
    style::bare_input(&mut input);
    let style = input.style.clone();
    let input = widget(input.style(style))
        .model(field.signal())
        .key(key)
        .on_cx(|_, event: &TextChanged, cx| {
            cx.dispatch_program_all(editor::message(EditorMessage::SetText(
                event.value.to_string(),
            )));
        })
        .on_cx(|_, _: &TextSubmitted, cx| {
            cx.dispatch_program_all(editor::message(EditorMessage::CommitText));
        })
        .on_cx(move |_, event: &FocusWithinChanged, cx| {
            if on_leave && !event.focused {
                cx.dispatch_program_all(editor::message(EditorMessage::CommitText));
            }
        });
    widget(line_under(LengthSpec::Fill))
        .children((input,))
        .into_any()
}

/// 输入框下面的一条细线。
fn line_under(width: LengthSpec) -> Stack {
    let mut look = style::underlined().node_style();
    let layout = std::sync::Arc::make_mut(&mut look.layout);
    layout.width = Some(width);
    layout.min_width = Some(LengthSpec::Px(0.0));
    Stack::row(0.0).style(look)
}

/// 右边写的「214 项」。
fn found(body: Signal<Body>) -> AnyView {
    widget(style::small_muted("").nowrap(true))
        .prop::<String, node_fields::text::value>(move || body.with(|body| body.found.clone()))
        .key("condition-found")
        .into_any()
}

/// 「5 MB 到 不限」，右边是有多少项。
fn ends(signals: EditorSignals, width: f32, labels: [&'static str; 2]) -> AnyView {
    let end = |field: ModelField, key: &'static str, label, set: fn(String) -> EditorMessage| {
        let mut input = TextInput::new(field.signal().get_untracked())
            .label(label)
            .placeholder("不限");
        style::bare_input(&mut input);
        crate::theme_map::control_weight(
            std::sync::Arc::make_mut(&mut input.style.layout),
            TextWeight::Bold,
        );
        // `.style` 才压得过主题给输入框的底色。
        let style = input.style.clone();
        let input = widget(input.style(style))
            .model(field.signal())
            .key(key)
            .on_cx(move |_, event: &TextChanged, cx| {
                cx.dispatch_program_all(editor::message(set(event.value.to_string())));
            })
            .on_cx(|_, _: &TextSubmitted, cx| {
                cx.dispatch_program_all(editor::message(EditorMessage::CommitRange));
            })
            .on_cx(|_, event: &FocusWithinChanged, cx| {
                if !event.focused {
                    cx.dispatch_program_all(editor::message(EditorMessage::CommitRange));
                }
            });
        widget(line_under(LengthSpec::Px(width))).children((input,))
    };
    let [from, to] = labels;
    widget(padded_row().justify(JustifySpec::SpaceBetween))
        .children((
            widget(style::row(SpacingStep::Md).align(AlignSpec::Center)).children((
                end(signals.from, "condition-from", from, EditorMessage::SetFrom),
                widget(style::small_muted("到")),
                end(signals.to, "condition-to", to, EditorMessage::SetTo),
            )),
            found(signals.body),
        ))
        .into_any()
}

/// 数值：两头、分布和滑块、能直接点的几档。
fn numbers(signals: EditorSignals) -> AnyView {
    let body = signals.body;
    let chart = move || body.with(|body| body.chart.clone().unwrap_or_default());
    let bars = move || {
        Stack::row(0.0)
            .width(LengthSpec::Fill)
            .height(LengthSpec::Px(CHART_HEIGHT))
            .painter(Bars(chart()))
            .node_style()
    };
    let start = untrack(chart);
    let mut slider =
        RangeSpanField::new(start.low, start.high, 0.0, start.steps().max(1) as f64, 1.0)
            .low_label("最小")
            .high_label("最大")
            .size(ControlSize::Medium);
    std::sync::Arc::make_mut(&mut slider.style.layout).width = Some(LengthSpec::Fill);
    let slider = widget(slider)
        .prop::<Chart, SliderEnds>(chart)
        .key("condition-slider")
        .on_cx(move |_, moved: &RangeSpanInput, cx| {
            let chart = untrack(chart);
            let (from, to) = chart.picked(moved.low, moved.high);
            if (from, to) != (chart.from, chart.to) {
                cx.dispatch_program_all(editor::message(EditorMessage::Range { from, to }));
            }
        });
    let picture = widget(
        style::column(SpacingStep::Xxs)
            .width(LengthSpec::Fill)
            .with_layout(|layout| tiers::padding(layout, &Edge::X, SpacingStep::Xs)),
    )
    .visible(move || body.with(|body| body.chart.is_some()))
    .children((
        widget(Stack::row(0.0).style(untrack(bars))).prop::<NodeStyle, StyleField>(bars),
        slider,
    ))
    .key("condition-chart");
    widget(style::column(SpacingStep::Lg))
        .children((
            ends(signals, NUMBER_WIDTH, ["最小", "最大"]),
            picture,
            presets(signals.presets),
        ))
        .into_any()
}

/// 滑块的两头和格数。
struct SliderEnds;

impl FieldWrite<RangeSpanField, Chart> for SliderEnds {
    const FIELD: &'static str = "RangeSpanField.ends";

    fn write(target: &mut RangeSpanField, chart: Chart) {
        target.maximum = chart.steps().max(1) as f64;
        target.low = chart.low;
        target.high = chart.high.max(chart.low);
    }

    fn differs(target: &RangeSpanField, chart: &Chart) -> bool {
        (target.low, target.high, target.maximum)
            != (
                chart.low,
                chart.high.max(chart.low),
                chart.steps().max(1) as f64,
            )
    }
}

/// 分布图：选中的一段是强调色，别的灰。左右和滑块的轨道对齐。
#[derive(Clone, Debug)]
struct Bars(Chart);

impl Painter for Bars {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let Self(chart) = self;
        let most = chart.counts.iter().copied().max().unwrap_or(0);
        if most == 0 {
            return;
        }
        let [width, height] = cx.size();
        let inset = range_span_track_inset(ControlSize::Medium);
        let step = (width - inset * 2.0) / chart.steps() as f32;
        for (index, count) in chart.counts.iter().enumerate() {
            if *count == 0 {
                continue;
            }
            // 再少也留一点，看得出这里有。
            let tall = (*count as f32 / most as f32 * height).max(2.0);
            let middle = index as f64 + 0.5;
            // 比滑块的线浅一档，线和把手才看得清。
            let color = if chart.low < middle && middle < chart.high {
                SemanticColorMix::alpha(SemanticColorRole::Accent, PICKED_BAR)
            } else {
                SemanticColorMix::alpha(SemanticColorRole::BorderStrong, 1.0)
            };
            cx.rounded_rect(
                LayoutBox {
                    x: inset + step * index as f32,
                    y: height - tall,
                    width: (step - BAR_GAP).max(1.0),
                    height: tall,
                },
                RadiusTier::Xs,
                BoxPaint::fill(color),
            );
        }
    }

    fn paint_key(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        self.0.counts.hash(&mut hasher);
        (self.0.low.to_bits(), self.0.high.to_bits()).hash(&mut hasher);
        hasher.finish()
    }
}

/// 时间：两头和最近几天。
fn days(signals: EditorSignals) -> AnyView {
    widget(style::column(SpacingStep::Lg))
        .children((
            ends(signals, DAY_WIDTH, ["从哪天", "到哪天"]),
            presets(signals.presets),
        ))
        .into_any()
}

fn presets(presets: Signal<Vec<Preset>>) -> AnyView {
    let key = |preset: &Preset| preset.label.clone();
    let chips = each(presets, key, |preset: Preset| {
        let Preset { label, pick } = preset;
        widget(choice(&label, false, true))
            .key(format!("condition-preset-{}", key_part(&label)))
            .on_cx(move |_, _: &Activate, cx| {
                cx.dispatch_program_all(editor::message(match pick {
                    Pick::Range(from, to) => EditorMessage::Range { from, to },
                    Pick::Recent(days) => EditorMessage::Recent(days),
                }));
            })
            .into_any()
    })
    .horizontal(tiers::space_px(SpacingStep::Sm))
    .css(css! { flex-wrap: wrap; gap: theme(space-sm); })
    .key("condition-presets");
    widget(padded_row())
        .visible(move || presets.with(|presets| !presets.is_empty()))
        .children((chips,))
        .into_any()
}

/// 底下的动作：和旁边的一条改成有一个就行，或者拿出来；去掉这一条。
fn foot(body: Signal<Body>) -> AnyView {
    let join = move || body.with(|body| body.join);
    widget(style::column(SpacingStep::Sm))
        .visible(move || body.with(|body| body.join.is_some() || body.removable))
        .children((
            widget(Divider::horizontal()),
            widget(padded_row()).children((
                style::text_action(
                    "condition-join",
                    move || {
                        match join() {
                            Some(false) => "改成「并且」",
                            _ => "改成「或」",
                        }
                        .into()
                    },
                    SemanticColorRole::Accent,
                    move || join().map(|_| true),
                    move || {
                        let either = untrack(join)?;
                        Some(editor::message(if either {
                            EditorMessage::Either
                        } else {
                            EditorMessage::Also
                        }))
                    },
                ),
                style::text_action(
                    "condition-remove",
                    || "去掉这一条".into(),
                    SemanticColorRole::Accent,
                    move || body.with(|body| body.removable.then_some(true)),
                    || Some(editor::message(EditorMessage::Remove)),
                ),
            )),
        ))
        .key("condition-foot")
        .into_any()
}
