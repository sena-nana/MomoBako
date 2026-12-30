//! 标题栏的搜索框和它下面的面板。
//!
//! 框里依次是放大镜、生效的条件（一条一枚，点叉去掉）和输入框。面板挂在框下面：打字时列建议，
//! 底下一排是能直接点的颜色和星级；「更多条件」把按取值筛选、形状和高级条件展开在同一个面板里。
//! 状态和归约在 `inspect/search/finder.rs`，这里只画、只发消息。
//!
//! 输入框一直在标题栏里：面板是 NanaUI 的 `Popover`，框是它的触发器，所以打字时面板开合不会重建输入框，
//! 组合输入也不会断。

use std::sync::Arc;

use nana_ui::icons_tabler::{FOLDER, LAYOUT_GRID, PALETTE, SEARCH, TAG, WORLD, X};
use nana_ui::runtime::view::{
    AnyView, FieldWrite, IntoView, Signal, css, each, fields, signal, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, Divider, FocusWithinChanged, IconButton, IconGlyph, JustifySpec,
    LayoutBox, LengthSpec, ListItem, NodeStyle, PaintColor, PaintContext, Painter, Popover,
    PopoverAlignment, PopoverToggled, RadiusTier, ScrollAxes, ScrollView, SemanticColorRole, Stack,
    StrokeStyle, Text, TextChanged, TextInput, TextSubmitted,
};
use nana_ui_core::{ControlSize, SpacingStep, TextWeight};

use super::admin::style::key_part;
use super::archive_page;
use super::commands::CommandMessage;
use super::conditions::editor::Place;
use super::conditions::editor_state::{EditorSignals, EditorView};
use super::conditions::editor_view;
use super::conditions::fields::{COLOR, Unit};
use super::field_bind::StyleField;
use super::files_view::style::{self, ButtonLook, Height, Inset};
use super::font_page;
use super::hot::ModelField;
use super::inspect::search::finder::{FinderMessage, FinderState};
use super::inspect::search::pills::{self, Pill, PillKind};
use super::inspect::search::suggest::{self, Pick, Suggestion};
use super::inspect_metadata_view::{StarLook, stars};
use super::inspect_search_view::{
    FilterBarSignals, FilterBarView, SwatchColor, filter_groups, swatch_color,
};
use super::inspect_view::circle_path;
use super::sidebar_view::parts::{self, ActiveTone, PopoverOpen};
use super::{InspectMessage, ShellMessage, ShellViewModel};
use crate::theme_map::tiers::{self, Edge, Square};

/// 整个搜索框的键，焦点在不在里面照它认。
pub(crate) const KEY: &str = "finder";
/// 框和面板一样宽。
pub(crate) const WIDTH: f32 = 460.0;
/// 建议一行的高度，主题没有这一档，照写像素。
const ROW_HEIGHT: f32 = 38.0;
/// 颜色点的直径和它外面一圈的直径。
const DOT: f32 = 16.0;
const DOT_RING: f32 = 24.0;
/// 选中那一圈的粗细。
const RING_LINE: f32 = 1.5;
/// 条件里色点的直径，和去掉它的叉的边长。
const PILL_DOT: f32 = 10.0;
const PILL_CLOSE: f32 = 16.0;
/// 小片里的字和它外面一圈一共 24px，放得进 28px 的搜索框。主题没有这一档，照写像素。
const PILL_WORDS: f32 = 20.0;
/// 展开更多条件时面板最高这么多，再多在里面滚动。
const MORE_HEIGHT: f32 = 460.0;
/// 框里最多摆几枚条件，再多只写还有几条，给输入留出地方。
const PILLS: usize = 3;
/// 一枚条件最宽这么多，长的截断。
const PILL_WIDTH: f32 = 116.0;
/// 输入框最窄这么多。
const INPUT_MIN: f32 = 72.0;

/// 搜索框要显示的东西。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FinderView {
    shown: bool,
    /// 空着时写的字。
    hint: &'static str,
    text: String,
    pills: Vec<Pill>,
    /// 没摆出来的条件数。
    folded: usize,
    rows: Vec<Row>,
    highlighted: Option<usize>,
    colors: Vec<String>,
    /// 最低几星，没有这条条件时是 0。
    rating: i64,
    filter: FilterBarView,
    editor: EditorView,
}

/// 面板里的一条建议和它的次序。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Row {
    index: usize,
    suggestion: Suggestion,
}

impl FinderView {
    pub(crate) fn project(model: &ShellViewModel) -> Self {
        let inside = font_page::finding(model)
            .map(|query| (query, "在这款字里找：打字、粘贴一段话，或写 U+6F6E"))
            .or_else(|| Some((archive_page::finding(model)?, "在这个包里找")));
        if let Some((query, hint)) = inside {
            return Self {
                shown: false,
                hint,
                text: query.to_string(),
                pills: Vec::new(),
                folded: 0,
                rows: Vec::new(),
                highlighted: None,
                colors: Vec::new(),
                rating: 0,
                filter: FilterBarView::project(model),
                editor: EditorView::default(),
            };
        }
        let shown = FinderState::shown(model);
        let filter = FilterBarView::project(model);
        let finder = &model.inspect.search_ui.finder;
        let (pills, folded) = shown_pills(model);
        let rows = if shown && !filter.open {
            suggest::list(model)
        } else {
            Vec::new()
        };
        let criteria = &model.inspect.criteria;
        Self {
            shown,
            hint: if pills.is_empty() {
                "搜索名字、标签、颜色"
            } else {
                ""
            },
            text: finder.text.clone(),
            pills,
            folded,
            rows: rows
                .into_iter()
                .enumerate()
                .map(|(index, suggestion)| Row { index, suggestion })
                .collect(),
            highlighted: finder.highlighted,
            colors: criteria.chosen(COLOR),
            rating: criteria.rating().ceil() as i64,
            filter,
            editor: EditorView::project(model, |place| *place == Place::Search),
        }
    }
}

/// 摆出来的几枚条件，和没摆出来的有几条。
///
/// 新加的在后面，留着它们；文件夹说的是在哪里找，正在改的那一枚下面开着浮层，这两种一直露着。
fn shown_pills(model: &ShellViewModel) -> (Vec<Pill>, usize) {
    let mut pills = pills::list(model);
    let folded = pills.len().saturating_sub(PILLS);
    let editing = model.conditions.editing.as_ref();
    let editing = editing.filter(|editing| editing.place == Place::Search);
    let editing = editing.map(|editing| PillKind::Item(editing.path[0]));
    let mut left = folded;
    pills.retain(|pill| {
        let kept =
            left == 0 || pill.kind == PillKind::Folder || Some(&pill.kind) == editing.as_ref();
        left -= usize::from(!kept);
        kept
    });
    (pills, folded)
}

/// 搜索框的常驻信号。
#[derive(Clone, Copy)]
pub(crate) struct FinderSignals {
    shown: Signal<bool>,
    hint: Signal<&'static str>,
    text: ModelField,
    pills: Signal<Vec<Pill>>,
    folded: Signal<usize>,
    rows: Signal<Vec<Row>>,
    highlighted: Signal<Option<usize>>,
    colors: Signal<Vec<String>>,
    rating: Signal<i64>,
    filter: FilterBarSignals,
    editor: EditorSignals,
}

impl FinderSignals {
    /// 在骨架的挂载闭包里建信号。
    pub(crate) fn new(view: &FinderView) -> Self {
        Self {
            shown: signal(view.shown),
            hint: signal(view.hint),
            text: ModelField::new(&view.text),
            pills: signal(view.pills.clone()),
            folded: signal(view.folded),
            rows: signal(view.rows.clone()),
            highlighted: signal(view.highlighted),
            colors: signal(view.colors.clone()),
            rating: signal(view.rating),
            filter: FilterBarSignals::of(view.filter.clone()),
            editor: EditorSignals::new(view.editor.clone()),
        }
    }

    /// 写入投影，只写变了的。
    pub(crate) fn write(&self, view: &FinderView) {
        self.shown.try_set_if_changed(view.shown);
        self.hint.try_set_if_changed(view.hint);
        self.text.sync(&view.text);
        self.pills.try_set_if_changed(view.pills.clone());
        self.folded.try_set_if_changed(view.folded);
        self.rows.try_set_if_changed(view.rows.clone());
        self.highlighted.try_set_if_changed(view.highlighted);
        self.colors.try_set_if_changed(view.colors.clone());
        self.rating.try_set_if_changed(view.rating);
        self.filter.write(view.filter.clone());
        self.editor.write(view.editor.clone());
    }
}

fn message(message: FinderMessage) -> ShellMessage {
    ShellMessage::Finder(message)
}

/// 搜索框，带着下面的面板。点框里的空处和点输入框一样，都是开始打字。
pub(super) fn finder(signals: FinderSignals) -> AnyView {
    let popover = Popover::new()
        .trigger("搜索和筛选")
        .bare_trigger(true)
        .toggle_on_activate(false)
        .alignment(PopoverAlignment::Start)
        .gap(tiers::space_px(SpacingStep::Xs))
        .padding(tiers::space_px(SpacingStep::Md))
        .width(WIDTH)
        .trigger_style(field_style());
    widget(popover)
        .prop::<bool, PopoverOpen>(signals.shown)
        .trigger(field(signals))
        .children((panel(signals),))
        .key(KEY)
        .on_cx(move |_, _: &Activate, cx| {
            // 面板开着时点框里的空处，浮层先自己收起；信号还没跟上，看得出点之前开着，照原样打开。
            let reopen = if signals.shown.get_untracked() {
                FinderMessage::Reopen {
                    text: signals.text.signal().get_untracked(),
                    more: signals.filter.open.get_untracked(),
                }
            } else {
                FinderMessage::Open
            };
            cx.dispatch_program_all(message(reopen));
            cx.dispatch_program_all(ShellMessage::Command(CommandMessage::FocusSearch));
        })
        .on_cx(|_, toggled: &PopoverToggled, cx| {
            if !toggled.open {
                cx.dispatch_program_all(message(FinderMessage::Close));
            }
        })
        .into_any()
}

/// 框：小号控件高、`--bg-hover` 底（里面的条件是主背景色，要比它深才分得出）、没有描边，悬停再深一档。窄窗口里跟着中间一列收窄。
fn field_style() -> NodeStyle {
    let look = ButtonLook {
        height: Height::Control(ControlSize::Small),
        padding_x: Inset::Step(SpacingStep::Md),
        background: Some(SemanticColorRole::Hover),
        hover: Some(SemanticColorRole::Active),
        radius: RadiusTier::Md,
        ..ButtonLook::TOOLBAR
    };
    let mut style = style::styled_button("", None, look).style;
    let layout = Arc::make_mut(&mut style.layout);
    layout.width = Some(LengthSpec::Px(WIDTH));
    layout.max_width = Some(LengthSpec::Fill);
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.flex_shrink = Some(1.0);
    style
}

/// 框里的内容：放大镜、条件、输入框。
fn field(signals: FinderSignals) -> AnyView {
    let FinderSignals { pills, folded, .. } = signals;
    let more = widget(style::small_muted(""))
        .prop::<String, fields::text::value>(move || format!("还有 {} 条", folded.get()))
        .visible(move || folded.get() > 0)
        .key("finder-folded");
    let kind = |pill: &Pill| pill.kind.clone();
    let pills = each(pills, kind, move |item: Pill| pill(item.kind, signals))
        .horizontal(tiers::space_px(SpacingStep::Xs))
        .css(css! { flex-shrink: 0; align-items: center; gap: theme(space-xs); })
        .key("finder-conditions");
    let input = widget(input(&signals.text.signal().get_untracked()))
        .model(signals.text.signal())
        .prop::<String, Placeholder>(move || signals.hint.get().into())
        .key("global-search")
        .on_cx(|_, event: &TextChanged, cx| {
            cx.dispatch_program_all(message(FinderMessage::SetText(event.value.to_string())))
        })
        .on_cx(|_, _: &TextSubmitted, cx| cx.dispatch_program_all(message(FinderMessage::Submit)))
        .on_cx(|_, event: &FocusWithinChanged, cx| {
            if event.focused {
                cx.dispatch_program_all(message(FinderMessage::Open));
            }
        });
    widget(
        style::row(SpacingStep::Sm)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        widget(
            IconGlyph::new(SEARCH)
                .size(ControlSize::Small.icon_size())
                .role(SemanticColorRole::Muted),
        ),
        more,
        pills,
        input,
    ))
    .key("finder-field")
    .into_any()
}

/// 框里的一枚条件，颜色前面有色点。点字改它，点叉去掉。
///
/// 字、颜色和在不在改都按这一枚绑定，改条件时小片和它下面的浮层不重建。
fn pill(kind: PillKind, signals: FinderSignals) -> AnyView {
    let (pills, editor) = (signals.pills, signals.editor);
    let found = {
        let kind = kind.clone();
        move || pills.with(|pills| pills.iter().find(|pill| pill.kind == kind).cloned())
    };
    let label = {
        let found = found.clone();
        move || found().map(|pill| pill.label).unwrap_or_default()
    };
    let color = move || found().and_then(|pill| pill.color);
    let shown = color.clone();
    let paint = move || dot(swatch_color(&color().unwrap_or_default()), PILL_DOT, None);
    let name = untrack(&label);
    let words = widget(
        style::row(SpacingStep::Xs)
            .align(AlignSpec::Center)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        widget(untrack(&paint))
            .prop::<NodeStyle, StyleField>(move || paint().node_style())
            .visible(move || shown().is_some()),
        widget(shrinking(
            style::small_muted("").color(SemanticColorRole::Text),
        ))
        .prop::<String, fields::text::value>(label.clone()),
    ))
    .into_any();
    let key = format!("finder-condition-{}", key_part(&format!("{kind:?}")));
    let (words, editing) = match kind {
        PillKind::Folder => (words, None),
        PillKind::Item(index) => {
            // 点的地方就是这几个字：不加自己的底和内边距，小片不因此变高变宽。
            let mut trigger = Stack::row(0.0)
                .align(AlignSpec::Center)
                .surface(SemanticColorRole::Background)
                .min_width(LengthSpec::Px(0.0))
                .shrink(1.0)
                .radius(RadiusTier::Full)
                .with_layout(|layout| {
                    tiers::no_padding(layout);
                    tiers::height(layout, Height::Px(PILL_WORDS));
                })
                .node_style();
            trigger.painter = Some(
                super::focus_ring::ItemFocusRing {
                    radius: RadiusTier::Full,
                }
                .into(),
            );
            let words = editor_view::anchored(
                format!("{key}-edit"),
                label.clone(),
                (Place::Search, vec![index]),
                editor,
                words,
                trigger,
            );
            (words, Some(index))
        }
    };
    let look = move || {
        let on = editing.is_some_and(|index| editor.editing(&Place::Search, &[index]));
        let mut look = pill_look().node_style();
        look.set_border(on.then_some(SemanticColorRole::Accent));
        look
    };
    let mut close = IconButton::new(X, format!("去掉 {name}")).size(ControlSize::Small);
    close.style = parts::icon_button_style(
        Square::Px(PILL_CLOSE),
        RadiusTier::Full,
        SemanticColorRole::Muted,
        None,
    );
    widget(Stack::row(0.0).style(untrack(look)))
        .prop::<NodeStyle, StyleField>(look)
        .children((
            words,
            widget(close.colors_from_style())
                .prop::<Arc<str>, fields::icon_button::label>(move || {
                    format!("去掉 {}", label()).into()
                })
                .key(format!("{key}-remove"))
                .on_cx(move |_, _: &Activate, cx| {
                    cx.dispatch_program_all(message(FinderMessage::Remove(kind.clone())))
                }),
        ))
        .key(key)
        .into_any()
}

/// 小片的底和内边距。描边一直留着位置，正在改时才上色。
fn pill_look() -> Stack {
    style::row(SpacingStep::Xs)
        .align(AlignSpec::Center)
        .surface(SemanticColorRole::Background)
        .radius(RadiusTier::Full)
        .grow(0.0)
        .shrink(0.0)
        .with_layout(|layout| {
            layout.max_width = Some(LengthSpec::Px(PILL_WIDTH));
            tiers::border(layout, 2);
            tiers::padding(layout, &[Edge::Left], SpacingStep::Md);
            tiers::padding(layout, &[Edge::Right], SpacingStep::Xxs);
        })
}

/// 放不下时截断的字。
fn shrinking(text: Text) -> Text {
    let mut text = text.truncating();
    let layout = Arc::make_mut(&mut text.style.layout);
    layout.flex_shrink = Some(1.0);
    layout.min_width = Some(LengthSpec::Px(0.0));
    text
}

/// 输入框：没有自己的底和边，占满剩下的地方。
fn input(value: &str) -> TextInput {
    let mut input = TextInput::new(value).label("全局搜索");
    style::bare_input(&mut input);
    let mut style = input.style.clone();
    style.set_foreground(Some(SemanticColorRole::Text));
    Arc::make_mut(&mut style.layout).min_width = Some(LengthSpec::Px(INPUT_MIN));
    // `.style` 才压得过主题给输入框的底色。
    input.style(style)
}

/// 输入框没有内容时写的字，已经有条件时不写。
struct Placeholder;

impl FieldWrite<TextInput, String> for Placeholder {
    const FIELD: &'static str = "TextInput.placeholder";

    fn write(target: &mut TextInput, value: String) {
        target.placeholder = value.into();
    }

    fn differs(target: &TextInput, value: &String) -> bool {
        *target.placeholder != **value
    }
}

/// 面板：建议（或展开的更多条件），底下是颜色和星级。
fn panel(signals: FinderSignals) -> AnyView {
    let FinderSignals { rows, filter, .. } = signals;
    let suggestions = each(rows, Row::clone, move |row| {
        suggestion_row(row, signals.highlighted)
    })
    .visible(move || rows.with(|rows| !rows.is_empty()))
    .key("finder-suggestions");
    let more = widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.max_height = Some(LengthSpec::Px(MORE_HEIGHT));
        layout.width = Some(LengthSpec::Fill);
    }))
    .visible(filter.open)
    .children((filter_groups(filter),))
    .key("finder-more-scroll");
    widget(style::column(SpacingStep::Md))
        .children((
            suggestions,
            more,
            widget(Divider::horizontal())
                .visible(move || filter.open.get() || rows.with(|rows| !rows.is_empty())),
            quick_row(signals),
            words(signals),
        ))
        .key("finder-panel")
        .into_any()
}

/// 一条建议：图标、是什么、名字（对上的字加粗）和有多少项。
fn suggestion_row(row: Row, highlighted: Signal<Option<usize>>) -> AnyView {
    let Row { index, suggestion } = row;
    let Suggestion {
        pick,
        before,
        hit,
        after,
        count,
    } = suggestion;
    let (icon, what) = match &pick {
        Pick::Color(_) => (PALETTE, "颜色"),
        Pick::Tag(_) => (TAG, "标签"),
        Pick::Folder(_) => (FOLDER, "文件夹"),
        Pick::Kind(_) => (LAYOUT_GRID, "类型"),
        Pick::Text => (SEARCH, ""),
        Pick::Everywhere => (WORLD, ""),
    };
    let name = format!("{what} {before}{hit}{after}").trim().to_string();
    let words = |label: String, weight| {
        style::text(
            label,
            13.0,
            weight,
            SemanticColorRole::Text,
            13.0 * style::LINE_BODY,
        )
    };
    let count = count.map(|count| widget(style::small_muted(format!("{count} 项"))));
    let content = widget(
        style::row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        (!what.is_empty()).then(|| widget(style::small_muted(what))),
        widget(
            Stack::fill_row(0.0)
                .align(AlignSpec::Center)
                .min_width(LengthSpec::Px(0.0)),
        )
        .children((
            (!before.is_empty()).then(|| widget(words(before, TextWeight::Regular))),
            (!hit.is_empty()).then(|| widget(shrinking(words(hit, TextWeight::Bold)))),
            (!after.is_empty()).then(|| widget(shrinking(words(after, TextWeight::Regular)))),
        )),
        count,
    ));
    let mut style = parts::row_style(
        Height::Px(ROW_HEIGHT),
        Some(SpacingStep::Md),
        Some(SpacingStep::Md),
        Some(SpacingStep::Md),
        ActiveTone::Accent,
        false,
    );
    style.interaction.selected.foreground = Some(SemanticColorRole::Text);
    style.interaction.selected_hovered = style.interaction.selected;
    style.interaction.selected_pressed = style.interaction.selected;
    widget(ListItem::new(name).style(style))
        .prop::<bool, fields::list_item::selected>(move || highlighted.get() == Some(index))
        .leading(widget(
            IconGlyph::new(icon)
                .size(ControlSize::Small.icon_size())
                .role(SemanticColorRole::Muted),
        ))
        .content(content)
        .key(format!("finder-suggestion-{index}"))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(message(FinderMessage::Pick(index)))
        })
        .into_any()
}

/// 直接点的颜色和星级。点了不收起面板，可以接着点。
fn quick_row(signals: FinderSignals) -> AnyView {
    let FinderSignals { colors, rating, .. } = signals;
    let dots = suggest::COLORS.map(|name| color_dot(name, colors));
    let stars = stars(
        move || rating.get(),
        || false,
        "finder-rating",
        StarLook::DETAIL,
        move |value| {
            // 再点一次同一颗就不限星级了。
            let next = (rating.get_untracked() != value).then_some(value as f64);
            ShellMessage::Inspect(InspectMessage::SetMinimumRating(next))
        },
    );
    let label = widget(style::small_muted(""))
        .prop::<String, fields::text::value>(move || match rating.get() {
            0 => "不限星级".into(),
            value => Unit::Stars.range(Some(value as f64), None),
        })
        .key("finder-rating-label");
    widget(
        style::row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .justify(JustifySpec::SpaceBetween)
            .width(LengthSpec::Fill)
            .with_layout(|layout| tiers::padding(layout, &Edge::X, SpacingStep::Md)),
    )
    .children((
        widget(style::row(SpacingStep::Xs).align(AlignSpec::Center))
            .children(Vec::from(dots))
            .key("finder-colors"),
        widget(style::row(SpacingStep::Xs).align(AlignSpec::Center)).children((
            label,
            widget(Stack::row(0.0).align(AlignSpec::Center)).children(stars),
        )),
    ))
    .key("finder-quick")
    .into_any()
}

/// 一个颜色点，选中时外面有一圈强调色。
fn color_dot(name: &'static str, selected: Signal<Vec<String>>) -> AnyView {
    let chosen = move || selected.with(|colors| colors.iter().any(|color| color == name));
    let color = swatch_color(name);
    let frame = Stack::row(0.0)
        .align(AlignSpec::Center)
        .justify(JustifySpec::Center)
        .radius(RadiusTier::Full);
    let mut frame = style::fixed(frame, DOT_RING, DOT_RING).node_style();
    frame.interaction.hovered.background = Some(SemanticColorRole::Hover);
    frame.painter = Some(
        super::focus_ring::ItemFocusRing {
            radius: RadiusTier::Full,
        }
        .into(),
    );
    widget(ListItem::new(name).style(frame))
        .prop::<bool, fields::list_item::selected>(chosen)
        .content(
            widget(dot(color, DOT, Some(false))).prop::<NodeStyle, StyleField>(move || {
                dot(color, DOT, Some(chosen())).node_style()
            }),
        )
        .key(format!("finder-color-{name}"))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(ShellMessage::Inspect(InspectMessage::ToggleValue {
                field: COLOR.into(),
                value: name.into(),
            }))
        })
        .into_any()
}

/// 一个色点。`ring` 有值时四周留出一圈的地方，为真时画上强调色的圈。
pub(super) fn dot(color: SwatchColor, size: f32, ring: Option<bool>) -> Stack {
    let side = if ring.is_some() { DOT_RING } else { size };
    sized_dot(color, size, side, ring == Some(true))
}

/// 占 `side` 见方的色点，`ring` 为真时沿着边画一圈强调色。
pub(super) fn sized_dot(color: SwatchColor, size: f32, side: f32, ring: bool) -> Stack {
    let painter = DotPainter {
        color,
        size,
        ring,
        edge: true,
    };
    painted(painter, side)
}

/// 只有一个色的小圆点，不描边：底色总在它旁边看得见的地方用。
pub(super) fn plain_dot(color: SwatchColor, size: f32) -> Stack {
    let painter = DotPainter {
        color,
        size,
        ring: false,
        edge: false,
    };
    painted(painter, size)
}

fn painted(painter: DotPainter, side: f32) -> Stack {
    let mut style = style::fixed(Stack::row(0.0), side, side).node_style();
    style.painter = Some(painter.into());
    Stack::row(0.0).style(style)
}

/// 正圆的色点。`RadiusTier::Full` 在平滑圆角的主题里是方圆形，这么小看着像方块，所以自己画圆。
#[derive(Clone, Copy, Debug)]
struct DotPainter {
    color: SwatchColor,
    size: f32,
    ring: bool,
    /// 描一圈细边。
    edge: bool,
}

impl Painter for DotPainter {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let [width, height] = cx.size();
        let circle = |size: f32| {
            circle_path(LayoutBox {
                x: (width - size) / 2.0,
                y: (height - size) / 2.0,
                width: size,
                height: size,
            })
        };
        let fill = match self.color {
            SwatchColor::Rgb([red, green, blue]) => PaintColor::Rgba([
                f32::from(red) / 255.0,
                f32::from(green) / 255.0,
                f32::from(blue) / 255.0,
                1.0,
            ]),
            SwatchColor::Accent => PaintColor::Role(SemanticColorRole::Accent),
        };
        cx.fill_path(&circle(self.size), fill);
        // 深色主题里的黑、浅色主题里的浅色都要看得出边。
        if self.edge {
            let line = tiers::hairline_px();
            cx.stroke_path(
                &circle(self.size - line),
                StrokeStyle::new(line),
                SemanticColorRole::BorderStrong,
            );
        }
        if self.ring {
            cx.stroke_path(
                &circle(width - RING_LINE),
                StrokeStyle::new(RING_LINE),
                SemanticColorRole::Accent,
            );
        }
    }

    fn paint_key(&self) -> u64 {
        let color = match self.color {
            SwatchColor::Rgb([red, green, blue]) => u32::from_be_bytes([1, red, green, blue]),
            SwatchColor::Accent => 0,
        };
        u64::from(color) << 2 | u64::from(self.edge) << 1 | u64::from(self.ring)
    }
}

/// 面板最后一行的两个词：展开更多条件，去掉全部条件。
fn words(signals: FinderSignals) -> AnyView {
    let (open, clearable) = (signals.filter.open, signals.filter.clearable);
    widget(
        style::row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .justify(JustifySpec::SpaceBetween)
            .width(LengthSpec::Fill)
            .with_layout(|layout| tiers::padding(layout, &Edge::X, SpacingStep::Md)),
    )
    .children((
        style::text_action(
            "finder-more",
            move || {
                if open.get() {
                    "收起更多条件"
                } else {
                    "更多条件"
                }
                .into()
            },
            SemanticColorRole::Muted,
            || Some(true),
            || Some(ShellMessage::Inspect(InspectMessage::ToggleFilterBar)),
        ),
        style::text_action(
            "finder-clear",
            || "清除全部条件".into(),
            SemanticColorRole::Muted,
            move || clearable.get().then_some(true),
            || Some(ShellMessage::Inspect(InspectMessage::ClearFilters)),
        ),
    ))
    .key("finder-words")
    .into_any()
}

#[cfg(test)]
mod tests;
