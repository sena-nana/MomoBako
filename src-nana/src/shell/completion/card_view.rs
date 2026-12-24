//! 候选的界面。只补空字段、一两项就说完的写成一句话，右边「记下来」；其余的是卡片：标题和来源，「补上空着的」，「已经有值，勾选后替换」，写进整组的选择，下面是按钮。
//!
//! 卡片按不随勾选变的内容建一次；勾选只改信号，旧值的删除线、新值的粗细、按钮上的数目跟着变，焦点不丢。

use std::sync::Arc;

use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{AnyView, FieldWrite, IntoView, Signal, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, Checkbox, LengthSpec, NodeStyle, RadiusTier, SemanticColorRole, Stack,
    Text, ToggleChanged,
};
use nana_ui_core::{OverflowSpec, SpacingStep, TextDecorationLine, TextWeight, WhiteSpaceSpec};

use super::card::{CandidateCard, CardPick, FillRow, SwapRow};
use super::view::{OUTLINE, bordered, filling, full, line, send};
use super::{CompletionMessage, CompletionView};
use crate::shell::ShellMessage;
use crate::shell::files_view::style::{self, ButtonLook};
use crate::theme_map::tiers::{self, Edge};

/// 字段名那一列的宽度。
const LABEL_WIDTH: f32 = 60.0;
/// 勾选框占的方格：放得下 15px 的方框和它外面的焦点圈，后面读屏用的名字裁掉。
const TICK_SIZE: f32 = 20.0;

/// 强调底的主按钮：「写入 N 项」。
const PRIMARY: ButtonLook = ButtonLook {
    foreground: SemanticColorRole::AccentText,
    background: Some(SemanticColorRole::Accent),
    hover: Some(SemanticColorRole::AccentStrong),
    ..OUTLINE
};

/// 文字的整套样式，勾选前后各一套。
struct TextStyle;

impl FieldWrite<Text, NodeStyle> for TextStyle {
    const FIELD: &'static str = "Text.style";

    fn write(target: &mut Text, style: NodeStyle) {
        target.style = style;
    }

    fn differs(target: &Text, style: &NodeStyle) -> bool {
        target.style != *style
    }
}

/// 一条候选。`locked` 是整块不能写，`cover_locked` 是现在不能存封面。
pub(super) fn candidate_card(
    card: CandidateCard,
    view: Signal<CompletionView>,
    locked: impl Fn() -> bool + Copy + Send + 'static,
    cover_locked: impl Fn() -> bool + Copy + Send + 'static,
) -> AnyView {
    let index = card.index;
    if card.brief() {
        return sentence(card, view, locked, cover_locked);
    }
    let key = |part: &str| format!("completion-candidate-{index}-{part}");
    let mut rows = vec![
        widget(full(SpacingStep::Xxs))
            .children((
                widget(style::wrapping(style::text(
                    &card.title,
                    13.0,
                    TextWeight::Semibold,
                    SemanticColorRole::Text,
                    13.0 * style::LINE_BODY,
                )))
                .key(key("title")),
                widget(style::wrapping(style::small_muted(format!(
                    "来自 {}",
                    card.source
                ))))
                .key(key("source")),
            ))
            .into_any(),
    ];
    if !card.fills.is_empty() {
        rows.push(caption("补上空着的", key("fills")));
        for row in &card.fills {
            rows.push(fill_row(index, row));
            rows.push(group_box(index, &row.key, view, locked));
        }
    }
    if !card.swaps.is_empty() {
        rows.push(caption("已经有值，勾选后替换", key("swaps")));
        for row in &card.swaps {
            rows.push(swap_row(index, row, view, locked));
            rows.push(group_box(index, &row.key, view, locked));
        }
    }
    if !card.skipped.is_empty() {
        let skipped = format!("不写入 {}", card.skipped.join("、"));
        rows.push(
            widget(style::wrapping(style::small_muted(skipped)))
                .key(key("skipped"))
                .into_any(),
        );
    }
    rows.push(
        widget(line().wrap(true))
            .children(actions(card, view, locked, cover_locked))
            .key(key("actions"))
            .into_any(),
    );
    let frame = full(SpacingStep::Md)
        .surface(SemanticColorRole::Subtle)
        .radius(RadiusTier::Lg);
    widget(tiers::pad_xy(frame, SpacingStep::Xl, SpacingStep::Xl))
        .children(rows)
        .key(format!("completion-candidate-{index}"))
        .into_any()
}

/// 「文件标签 里还写着作者「林屿」」；两项时写成「DLsite 上平均评分 4.8，场景标签 环境音、睡前」。
///后面跟着「记下来」，来源给了封面时还有「用作封面」。会动到同组的，下面照样问写不写进整组。
fn sentence(
    card: CandidateCard,
    view: Signal<CompletionView>,
    locked: impl Fn() -> bool + Copy + Send + 'static,
    cover_locked: impl Fn() -> bool + Copy + Send + 'static,
) -> AnyView {
    let index = card.index;
    let said = match card.fills.as_slice() {
        [row] => format!("{} 里还写着{}「{}」", card.source, row.label, row.value),
        rows => {
            let fields = rows
                .iter()
                .map(|row| format!("{} {}", row.label, row.value))
                .collect::<Vec<_>>();
            format!("{} 上{}", card.source, fields.join("，"))
        }
    };
    let ready = move || !locked() && pick(view, index, |pick| !pick.waiting && pick.count > 0);
    // 话说完动作就跟在后面；一行放不下时话折行，动作留在右边。
    let words = Stack::column(0.0)
        .min_width(LengthSpec::Px(0.0))
        .grow(0.0)
        .shrink(1.0);
    let mut told = style::wrapping(small(&said, SemanticColorRole::Muted, TextWeight::Regular));
    Arc::make_mut(&mut told.style.layout).width = None;
    let cover = card.cover_url.map(|url| {
        style::text_action(
            format!("completion-cover-{index}"),
            || "用作封面".into(),
            SemanticColorRole::Accent,
            move || Some(!cover_locked()),
            move || Some(send(CompletionMessage::SaveCover(url.clone()))),
        )
    });
    let mut rows = vec![
        widget(line().align(AlignSpec::Start))
            .children((
                widget(words).children((
                    widget(told).key(format!("completion-candidate-{index}-sentence")),
                )),
                style::text_action(
                    format!("completion-apply-{index}"),
                    || "记下来".into(),
                    SemanticColorRole::Accent,
                    move || Some(ready()),
                    move || Some(send(CompletionMessage::Apply(index))),
                ),
                cover,
            ))
            .into_any(),
    ];
    rows.extend(
        card.fills
            .iter()
            .map(|row| group_box(index, &row.key, view, locked)),
    );
    widget(full(SpacingStep::Md))
        .children(rows)
        .key(format!("completion-candidate-{index}"))
        .into_any()
}

/// 这张卡片现在的勾选里的一样东西。
fn pick<T: Default>(
    view: Signal<CompletionView>,
    index: usize,
    read: impl Fn(&CardPick) -> T,
) -> T {
    view.with(|view| view.picks.get(&index).map(read).unwrap_or_default())
}

/// 「写入 N 项」和「用作封面」。都已经是候选的值时写「已写入」；一项都没勾时不能点。
fn actions(
    card: CandidateCard,
    view: Signal<CompletionView>,
    locked: impl Fn() -> bool + Copy + Send + 'static,
    cover_locked: impl Fn() -> bool + Copy + Send + 'static,
) -> Vec<AnyView> {
    let index = card.index;
    let applied = card.applied();
    let mut actions = Vec::new();
    if card.writable {
        let label = move || {
            if applied {
                "已写入".to_string()
            } else {
                format!("写入 {} 项", pick(view, index, |pick| pick.count))
            }
        };
        let blocked = move || locked() || pick(view, index, |pick| pick.waiting || pick.count == 0);
        let button = style::styled_button("已写入", None, if applied { OUTLINE } else { PRIMARY });
        actions.push(
            widget(button)
                .prop::<String, fields::button::label>(label)
                .prop::<bool, fields::button::disabled>(blocked)
                .key(format!("completion-apply-{index}"))
                .on_cx(move |_, _: &Activate, cx| {
                    cx.dispatch_program_all(send(CompletionMessage::Apply(index)))
                })
                .into_any(),
        );
    }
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
    actions
}

/// 一段字段上面的小标题。
fn caption(label: &str, key: String) -> AnyView {
    widget(style::margin_top(
        style::wrapping(style::small_muted(label)),
        SpacingStep::Xs,
    ))
    .key(key)
    .into_any()
}

/// 直接补上的一行：字段名和值。
fn fill_row(index: usize, row: &FillRow) -> AnyView {
    widget(line().align(AlignSpec::Start).gap(0.0))
        .children((
            label_column(&row.label),
            widget(filling()).children((widget(style::wrapping(small(
                &row.value,
                SemanticColorRole::Text,
                TextWeight::Regular,
            ))),)),
        ))
        .key(format!("completion-candidate-{index}-fill-{}", row.key))
        .into_any()
}

/// 勾选后替换的一行：旧值、新值和勾选框。勾上以后旧值划掉、新值加粗。
fn swap_row(
    index: usize,
    row: &SwapRow,
    view: Signal<CompletionView>,
    locked: impl Fn() -> bool + Copy + Send + 'static,
) -> AnyView {
    let field: Arc<str> = Arc::from(row.key.as_str());
    let ticked = {
        let field = field.clone();
        move || pick(view, index, |pick| pick.replace.contains(&*field))
    };
    let two =
        |plain: Text, marked: Text| {
            let (off, on) = (plain.style.clone(), marked.style);
            let ticked = ticked.clone();
            widget(plain).prop::<NodeStyle, TextStyle>(move || {
                if ticked() { on.clone() } else { off.clone() }
            })
        };
    let old = |struck: bool| {
        let mut node = style::wrapping(small(
            &row.old,
            SemanticColorRole::Muted,
            TextWeight::Regular,
        ));
        if struck {
            Arc::make_mut(&mut node.style.layout)
                .text_ext
                .text_decoration = Some(TextDecorationLine {
                line_through: true,
                ..TextDecorationLine::default()
            });
        }
        node
    };
    let new = |weight| {
        style::wrapping(small(
            &format!("→ {}", row.new),
            SemanticColorRole::Text,
            weight,
        ))
    };
    let values = widget(filling().gap_theme(SpacingStep::Xxs)).children((
        two(old(false), old(true)),
        two(new(TextWeight::Regular), new(TextWeight::Semibold)),
    ));
    let tick = tick(
        format!("替换{}", row.label),
        format!("completion-candidate-{index}-replace-{}", row.key),
        ticked.clone(),
        locked,
        move |on| {
            send(CompletionMessage::SetReplace {
                index,
                key: field.to_string(),
                on,
            })
        },
    );
    widget(line().align(AlignSpec::Start).gap(0.0))
        .children((label_column(&row.label), values, tick))
        .key(format!("completion-candidate-{index}-swap-{}", row.key))
        .into_any()
}

/// 「标题写进整个系列」：排在这次要写的最后一个分组字段下面，别的行下面不占位。
fn group_box(
    index: usize,
    field: &str,
    view: Signal<CompletionView>,
    locked: impl Fn() -> bool + Copy + Send + 'static,
) -> AnyView {
    let field: Arc<str> = Arc::from(field);
    let shown = {
        let field = field.clone();
        move || {
            pick(view, index, |pick| {
                let below = pick.group.as_ref().map(|group| group.below.as_str());
                below == Some(&*field)
            })
        }
    };
    let title = move || {
        pick(view, index, |pick| {
            pick.group.clone().unwrap_or_default().title
        })
    };
    let note = move || {
        pick(view, index, |pick| {
            pick.group.clone().unwrap_or_default().note
        })
    };
    let whole = move || {
        pick(view, index, |pick| {
            pick.group.as_ref().is_some_and(|group| group.whole)
        })
    };
    let whole_tick = tick(
        "写进整组".into(),
        format!("completion-candidate-{index}-whole-{field}"),
        whole,
        locked,
        move |on| send(CompletionMessage::SetWhole { index, on }),
    );
    choice_box(
        format!("completion-candidate-{index}-group-{field}"),
        shown,
        title,
        note,
        Some(whole_tick),
    )
}

/// 字段下面的一块白底：写进整组的标题、说明和右边的勾选框。没有勾选框时只说明现在的情况。
pub(in crate::shell) fn choice_box(
    key: String,
    shown: impl Fn() -> bool + Send + 'static,
    title: impl Fn() -> String + Send + 'static,
    note: impl Fn() -> String + Send + 'static,
    tick: Option<AnyView>,
) -> AnyView {
    let frame = line()
        .align(AlignSpec::Start)
        .surface(SemanticColorRole::Background)
        .radius(RadiusTier::Md);
    let texts = widget(filling().gap_theme(SpacingStep::Xxs)).children((
        widget(style::wrapping(small(
            "",
            SemanticColorRole::Text,
            TextWeight::Semibold,
        )))
        .prop::<String, HiddenWhenEmpty<fields::text::value>>(title),
        widget(style::wrapping(style::small_muted("")))
            .prop::<String, HiddenWhenEmpty<fields::text::value>>(note),
    ));
    let mut children = vec![texts.into_any()];
    children.extend(tick);
    widget(tiers::pad_xy(frame, SpacingStep::Lg, SpacingStep::Lg))
        .visible(shown)
        .children(children)
        .key(key)
        .into_any()
}

/// 右边的勾选框，只露出方框；`name` 给读屏用。
pub(in crate::shell) fn tick(
    name: String,
    key: String,
    checked: impl Fn() -> bool + Send + 'static,
    locked: impl Fn() -> bool + Send + 'static,
    message: impl Fn(bool) -> ShellMessage + Send + 'static,
) -> AnyView {
    let clip = style::fixed(Stack::row(0.0), TICK_SIZE, TICK_SIZE)
        .align(AlignSpec::Center)
        .with_layout(|layout| {
            layout.overflow_x = OverflowSpec::Hidden;
            layout.overflow_y = OverflowSpec::Hidden;
        });
    // 名字排在方框右边、裁剪区以外；不折行也不收窄，方框才和第一行字对齐。
    let mut checkbox = Checkbox::new(name, false);
    let layout = Arc::make_mut(&mut checkbox.style.layout);
    layout.white_space = WhiteSpaceSpec::Nowrap;
    layout.flex_shrink = Some(0.0);
    layout.height = Some(LengthSpec::Px(TICK_SIZE));
    layout.min_height = Some(LengthSpec::Px(TICK_SIZE));
    layout.theme.height = None;
    layout.theme.min_height = None;
    // 左边给焦点圈留出地方。
    tiers::margin(layout, &[Edge::Left], SpacingStep::Xxs);
    widget(clip)
        .children((widget(checkbox)
            .prop::<bool, fields::checkbox::checked>(checked)
            .prop::<bool, fields::checkbox::disabled>(locked)
            .key(key)
            .on_cx(move |_, event: &ToggleChanged, cx| {
                cx.dispatch_program_all(message(event.checked));
            }),))
        .into_any()
}

/// 字段名那一列。
fn label_column(label: &str) -> AnyView {
    widget(
        Stack::column(0.0)
            .width(LengthSpec::Px(LABEL_WIDTH))
            .min_width(LengthSpec::Px(LABEL_WIDTH))
            .grow(0.0)
            .shrink(0.0),
    )
    .children((widget(small(
        label,
        SemanticColorRole::Muted,
        TextWeight::Regular,
    )),))
    .into_any()
}

fn small(label: &str, role: SemanticColorRole, weight: TextWeight) -> Text {
    style::text(label, 13.0, weight, role, 13.0 * style::LINE_BODY)
}
