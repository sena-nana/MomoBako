//! 详情里说选中的在哪几个合集里：一排小片，后面是「放进合集」和它的弹层。
//!
//! 单个素材的片能点叉拿出来；选了几项时片上写着几分之几在里面。弹层上面是找合集的输入框，下面照侧栏的层次列着
//! 合集，全在里面的垫蓝底打勾，点一下放进去或拿出来；写的名字还没有时多一行新建。状态和归约在 `collections/members.rs`。

use nana_ui::icons_tabler::{CHECK, PLUS, SEARCH, X};
use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, computed, css, each, fields, signal, untrack, when, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, Divider, IconButton, IconGlyph, LengthSpec, ListItem, NodeStyle, Popover,
    PopoverAlignment, PopoverToggled, RadiusTier, ScrollAxes, ScrollView, SemanticColorRole, Stack,
    TextChanged, TextInput, TextSubmitted,
};
use nana_ui_core::{ControlSize, Icon, SemanticColorMix, SpacingStep, TextWeight};

use super::super::ShellViewModel;
use super::super::collections::look::Look;
use super::super::collections::members::{self, MembersMessage};
use super::super::collections::{CollectionMessage, collection_message};
use super::super::field_bind::{GlyphIcon, StyleField};
use super::super::focus_ring::ItemFocusRing;
use super::super::sidebar_view::parts::{PopoverOpen, icon_button_style};
use super::bind::DraftField;
use super::style;
use crate::theme_map::tiers::{self, Edge, Height, Square};

const PANEL_WIDTH: f32 = 290.0;
/// 合集多时弹层最高到这里，再多就滚。
const LIST_HEIGHT: f32 = 324.0;
const FIELD: f32 = 34.0;
const INDENT: f32 = 20.0;
const CHIP: f32 = 28.0;
const GLYPH: f32 = 13.0;
const CROSS: f32 = 11.0;

/// 找合集的输入框的键，按键打开弹层时焦点放进来。
pub(in crate::shell) const FIND_KEY: &str = "collection-find";

/// 一个合集的小片。
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Chip {
    id: String,
    name: String,
    look: Look,
    /// 选了几项时写「1/3」，单个时为空。
    share: String,
}

/// 弹层里的一行。
#[derive(Clone, Debug, PartialEq)]
struct Row {
    id: String,
    name: String,
    look: Look,
    depth: u16,
    count: usize,
    whole: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct HeldView {
    /// 选中的里面有能放进合集的。
    shown: bool,
    single: bool,
    chips: Vec<Chip>,
    open: bool,
    rows: Vec<Row>,
    /// 能照着新建的名字。
    fresh: Option<String>,
}

fn project(model: &ShellViewModel) -> HeldView {
    let state = &model.collections;
    let (held, picker) = (&state.held, &state.picker);
    let total = held.assets.len();
    if total == 0 {
        return HeldView::default();
    }
    let chips = state.rows_all().into_iter().filter_map(|row| {
        let id = &row.item.collection_id;
        let count = held.count(id);
        (count > 0).then(|| Chip {
            id: id.clone(),
            name: row.item.name.clone(),
            look: Look::of(&row.item.icon, &row.item.color),
            share: if total > 1 {
                format!("{count}/{total}")
            } else {
                String::new()
            },
        })
    });
    let chips = chips.collect();
    let rows = if picker.open {
        members::listed(model)
    } else {
        Vec::new()
    };
    let rows = rows.into_iter().map(|row| Row {
        id: row.item.collection_id.clone(),
        name: row.item.name.clone(),
        look: Look::of(&row.item.icon, &row.item.color),
        depth: row.depth,
        count: row.item.count,
        whole: held.whole(&row.item.collection_id),
    });
    HeldView {
        shown: true,
        single: total == 1,
        chips,
        open: picker.open,
        rows: rows.collect(),
        fresh: members::new_name(model).filter(|_| picker.open),
    }
}

/// 常驻信号。
#[derive(Clone, Copy)]
pub(super) struct HeldSignals {
    view: Signal<HeldView>,
    text: DraftField,
}

impl HeldSignals {
    pub(super) fn new(model: &ShellViewModel) -> Self {
        Self {
            view: signal(project(model)),
            text: DraftField::new(&model.collections.picker.text),
        }
    }

    pub(super) fn write(&self, model: &ShellViewModel) {
        self.view.try_set_if_changed(project(model));
        self.text.sync(&model.collections.picker.text);
    }
}

fn message(message: MembersMessage) -> super::super::ShellMessage {
    collection_message(CollectionMessage::Members(message))
}

/// 单个素材的一段，和上面的事实隔一条细线。
pub(super) fn single(signals: HeldSignals) -> AnyView {
    let view = signals.view;
    widget(style::column(SpacingStep::Xl).width(LengthSpec::Fill))
        .visible(move || view.with(|view| view.shown))
        .children((widget(Divider::horizontal()), chips(signals)))
        .key("file-detail-collections")
        .into_any()
}

/// 选了几项时的一排。
pub(super) fn several(signals: HeldSignals) -> AnyView {
    let view = signals.view;
    widget(Stack::column(0.0).width(LengthSpec::Fill))
        .visible(move || view.with(|view| view.shown))
        .children((chips(signals),))
        .key("file-batch-collections")
        .into_any()
}

/// 小片一枚接一枚排开，最后是打开弹层的字。
fn chips(signals: HeldSignals) -> AnyView {
    let view = signals.view;
    let chips = each(
        computed(move || view.with(|view| view.chips.clone())),
        Chip::clone,
        chip,
    )
    .horizontal(tiers::space_px(SpacingStep::Sm))
    .css(css! { flex-wrap: wrap; align-items: center; gap: theme(space-sm); })
    .visible(move || view.with(|view| !view.chips.is_empty()));
    widget(
        style::row(SpacingStep::Sm)
            .wrap(true)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((chips, picker(signals)))
    .into_any()
}

fn chip(item: Chip) -> AnyView {
    let Chip {
        id,
        name,
        look,
        share,
    } = item;
    let single = share.is_empty();
    let frame = style::row(SpacingStep::Sm)
        .align(AlignSpec::Center)
        .surface(SemanticColorRole::Subtle)
        .radius(RadiusTier::Full)
        .height(LengthSpec::Px(CHIP))
        .shrink(0.0)
        .with_layout(|layout| {
            tiers::padding(layout, &[Edge::Left], SpacingStep::Lg);
            let end = if single {
                SpacingStep::Xs
            } else {
                SpacingStep::Lg
            };
            tiers::padding(layout, &[Edge::Right], end);
        });
    let words = |text: String, role| {
        widget(
            style::text(
                text,
                12.0,
                TextWeight::Regular,
                role,
                12.0 * style::LINE_BODY,
            )
            .nowrap(true),
        )
    };
    let label = format!("从 {name} 拿出来");
    let key = style::key_part(&id);
    let cross = single.then(|| {
        let mut button = IconButton::new(X, label.clone())
            .icon_size(CROSS)
            .with_tooltip(label);
        button.style = icon_button_style(
            Square::Px(CHIP - 8.0),
            RadiusTier::Full,
            SemanticColorRole::Muted,
            None,
        );
        widget(button.colors_from_style())
            .key(format!("collection-take-out-{key}"))
            .on_cx(move |_, _: &Activate, cx| {
                cx.dispatch_program_all(message(MembersMessage::TakeOut(id.clone())))
            })
    });
    widget(frame)
        .children((
            widget(look.collection().muted().node(GLYPH)),
            words(name, SemanticColorRole::Text),
            (!single).then(|| words(share, SemanticColorRole::Muted)),
            cross,
        ))
        .key(format!("in-collection-{key}"))
        .into_any()
}

/// 「放进合集」，点开是弹层。单个素材已经在哪个里面时写「再放进一个」。
fn picker(signals: HeldSignals) -> AnyView {
    let view = signals.view;
    let open = move || view.with(|view| view.open);
    let label = move || {
        view.with(|view| {
            if view.single && !view.chips.is_empty() {
                "再放进一个"
            } else {
                "放进合集"
            }
            .to_string()
        })
    };
    let role = move || {
        view.with(|view| {
            if view.single {
                SemanticColorRole::Accent
            } else {
                SemanticColorRole::Muted
            }
        })
    };
    let words = widget(
        style::text(
            untrack(label),
            12.0,
            TextWeight::Medium,
            untrack(role),
            12.0 * style::LINE_BODY,
        )
        .nowrap(true),
    )
    .prop::<String, fields::text::value>(label);
    let words = widget(
        style::row(SpacingStep::Xs)
            .align(AlignSpec::Center)
            .with_layout(|layout| tiers::padding(layout, &Edge::X, SpacingStep::Sm)),
    )
    .children((words,));
    let popover = Popover::new()
        .trigger("放进合集")
        .bare_trigger(true)
        .alignment(PopoverAlignment::Start)
        .gap(tiers::space_px(SpacingStep::Xs))
        .padding(tiers::space_px(SpacingStep::Md))
        .trigger_style(super::toolbar::tall_trigger_style(style::Height::Control(
            ControlSize::Small,
        )))
        .width(PANEL_WIDTH);
    widget(popover)
        .prop::<bool, PopoverOpen>(open)
        .trigger(words)
        .children((when(open, move || panel(signals)),))
        .key("put-in-collection")
        .on_cx(move |_, toggled: &PopoverToggled, cx| {
            if toggled.open != untrack(open) {
                cx.dispatch_program_all(message(MembersMessage::OpenPicker(toggled.open)));
            }
        })
        .into_any()
}

/// 弹层：找合集的输入框，一条线，下面是合集。
fn panel(signals: HeldSignals) -> AnyView {
    let HeldSignals { view, text } = signals;
    let mut input = TextInput::new(text.current())
        .label("找合集")
        .placeholder("找合集，或写个新名字");
    style::bare_input(&mut input);
    let input = widget(input)
        .model(text.signal())
        .key(FIND_KEY)
        .on_cx(|_, event: &TextChanged, cx| {
            cx.dispatch_program_all(message(MembersMessage::SetText(event.value.to_string())))
        })
        .on_cx(|_, _: &TextSubmitted, cx| {
            cx.dispatch_program_all(message(MembersMessage::Submit));
        });
    let find = widget(
        style::row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .height(LengthSpec::Px(FIELD))
            .width(LengthSpec::Fill)
            .with_layout(|layout| tiers::padding(layout, &Edge::X, SpacingStep::Lg)),
    )
    .children((
        widget(
            IconGlyph::new(SEARCH)
                .size(ControlSize::Small.icon_size())
                .role(SemanticColorRole::Muted),
        ),
        input,
    ));
    let rows = each(
        computed(move || view.with(|view| view.rows.clone())),
        |row: &Row| (row.id.clone(), row.depth),
        move |row| pick_row(view, row),
    )
    .css(css! { gap: theme(space-xxs); });
    let fresh = widget(ListItem::new("新建").style(row_style(1, false)))
        .visible(move || view.with(|view| view.fresh.is_some()))
        .prop::<String, fields::list_item::label>(move || fresh_label(view))
        .content(
            widget(line()).children((
                widget(
                    IconGlyph::new(PLUS)
                        .size(16.0)
                        .role(SemanticColorRole::Muted),
                ),
                widget(row_words(String::new()))
                    .prop::<String, fields::text::value>(move || fresh_label(view)),
            )),
        )
        .key("collection-create-named")
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(message(MembersMessage::CreateNamed));
        });
    let list = widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.width = Some(LengthSpec::Fill);
        layout.max_height = Some(LengthSpec::Px(LIST_HEIGHT));
    }))
    .children((
        widget(style::column(SpacingStep::Xxs).width(LengthSpec::Fill)).children((rows, fresh)),
    ))
    .key("collection-pick-list");
    widget(style::column(SpacingStep::Sm).width(LengthSpec::Fill))
        .children((find, widget(Divider::horizontal()), list))
        .key("collection-picker")
        .into_any()
}

fn fresh_label(view: Signal<HeldView>) -> String {
    view.with(|view| {
        let name = view.fresh.as_deref().unwrap_or_default();
        format!("新建「{name}」")
    })
}

fn line() -> Stack {
    style::row(SpacingStep::Lg)
        .align(AlignSpec::Center)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
}

fn row_words(text: String) -> nana_ui::runtime::Text {
    let mut words = style::text(
        text,
        13.0,
        TextWeight::Regular,
        SemanticColorRole::Text,
        13.0 * style::LINE_BODY,
    )
    .truncating();
    let layout = std::sync::Arc::make_mut(&mut words.style.layout);
    layout.flex_grow = Some(1.0);
    layout.flex_shrink = Some(1.0);
    layout.min_width = Some(LengthSpec::Px(0.0));
    words
}

/// 一行的底：全在里面的是浅蓝，里面的合集往右缩。
fn row_style(depth: u16, whole: bool) -> NodeStyle {
    let mut style = line()
        .radius(RadiusTier::Md)
        .with_layout(|layout| {
            tiers::height(layout, Height::Control(ControlSize::Large));
            tiers::padding(layout, &[Edge::Right], SpacingStep::Lg);
            let left = tiers::space_expr(SpacingStep::Lg).offset(f32::from(depth - 1) * INDENT);
            tiers::padding_by(layout, &[Edge::Left], left);
        })
        .node_style();
    let tint = SemanticColorMix::alpha(SemanticColorRole::Accent, 0.11);
    if whole {
        style.interaction.base.background_mix = Some(tint);
        style.interaction.hovered.background_mix = Some(tint);
    } else {
        style.interaction.hovered.background = Some(SemanticColorRole::Hover);
    }
    style.painter = Some(
        ItemFocusRing {
            radius: RadiusTier::Md,
        }
        .into(),
    );
    style
}

fn pick_row(view: Signal<HeldView>, row: Row) -> AnyView {
    let id = row.id.clone();
    let now = {
        let row = row.clone();
        move || {
            view.with(|view| {
                let mut rows = view.rows.iter();
                rows.find(|item| item.id == row.id).unwrap_or(&row).clone()
            })
        }
    };
    let (whole, name, count, marked, look, face) = (
        now.clone(),
        now.clone(),
        now.clone(),
        now.clone(),
        now.clone(),
        now.clone(),
    );
    let depth = row.depth;
    let content = widget(line()).children((
        widget(row.look.collection().muted().node(16.0))
            .prop::<Icon, GlyphIcon>(move || look().look.collection().icon)
            .prop::<NodeStyle, StyleField>(move || face().look.collection().muted().style()),
        widget(row_words(row.name.clone()))
            .prop::<String, fields::text::value>(move || name().name),
        widget(
            IconGlyph::new(CHECK)
                .size(16.0)
                .role(SemanticColorRole::Accent),
        )
        .visible(move || marked().whole),
        widget(style::small_muted("").nowrap(true))
            .prop::<String, fields::text::value>(move || count().count.to_string())
            .visible(move || {
                !view.with(|view| view.rows.iter().any(|item| item.id == row.id && item.whole))
            }),
    ));
    let pressed = now.clone();
    widget(
        ListItem::new(row.name)
            .selected(row.whole)
            .style(row_style(depth, row.whole)),
    )
    .prop::<String, fields::list_item::label>(move || now().name)
    .prop::<bool, fields::list_item::selected>(move || pressed().whole)
    .prop::<NodeStyle, StyleField>(move || row_style(depth, whole().whole))
    .content(content)
    .key(format!("collection-pick-{}", style::key_part(&id)))
    .on_cx(move |_, _: &Activate, cx| {
        cx.dispatch_program_all(message(MembersMessage::Toggle(id.clone())))
    })
    .into_any()
}
