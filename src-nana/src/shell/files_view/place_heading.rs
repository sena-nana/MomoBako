//! 合集和文件夹的标题上能直接改的几样：左边的图标（点了换图标和颜色），合集的名字，标题下的一句说明；
//! 以及合集里面的合集，一排小卡放在那句话下面。
//!
//! 图标和说明都没有的文件夹，标题和原来一样，什么都不多出来（`collections/heading.rs` 的
//! `shows_mark`、`shows_note`）。输入框常驻，换地方时字跟着换；没存的字由归约按地方记着，这里不管。

use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, computed, css, each, fields, signal, untrack, when, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, FocusWithinChanged, IconGlyph, JustifySpec, LengthSpec, ListItem,
    NodeStyle, PaintContext, Painter, Popover, PopoverAlignment, PopoverToggled, RadiusTier,
    SemanticColorRole, Stack, TextChanged, TextInput, TextSubmitted,
};
use nana_ui_core::{
    ControlSize, Icon, SpacingStep, SquareSize, TextWeight, ThemePatch, TypographyPatch,
};

use super::super::ShellViewModel;
use super::super::collections::heading::{HeadingMessage, here};
use super::super::collections::look::{self, Look};
use super::super::collections::{CollectionMessage, Place, collection_message, shown, tree};
use super::super::field_bind::{GlyphIcon, StyleField};
use super::super::finder_view::sized_dot;
use super::super::focus_ring::ItemFocusRing;
use super::super::inspect_search_view::SwatchColor;
use super::super::sidebar_view::parts::PopoverOpen;
use super::bind::DraftField;
use super::cards::{PreviewLook, preview_box};
use super::style;
use crate::theme_map::tiers::{self, Edge, Square};

/// 标题左边那块图标的边长、图标大小和圆角，和画板一致。
const MARK: f32 = 76.0;
const MARK_ICON: f32 = 38.0;
/// 说明那一行：字号、高，和左边留给框的宽。
const NOTE_SIZE: f32 = 15.0;
const NOTE_HEIGHT: f32 = 30.0;
const NOTE_INSET: SpacingStep = SpacingStep::Md;
const FIELD_WIDTH: f32 = 560.0;
/// 图标和颜色的弹层。
const LOOK_WIDTH: f32 = 290.0;
const LOOK_CELL: f32 = 40.0;
const LOOK_ICON: f32 = 18.0;
const LOOK_DOT: f32 = 24.0;
const LOOK_DOT_RING: f32 = 32.0;
/// 里面的合集：缩略图边长和叠着的几张各露出多少。
const THUMB: f32 = 40.0;
const THUMB_STEP: f32 = 18.0;

/// 标题上现在显示什么。
#[derive(Clone, Debug, Default, PartialEq)]
struct HeadingView {
    place: Option<Place>,
    /// 名字能在标题上改：看着合集，没有在里面按条件找。
    names: bool,
    mark: bool,
    note: bool,
    look: Look,
    look_open: bool,
}

/// 里面的一个合集。
#[derive(Clone, Debug, PartialEq)]
struct Inner {
    id: String,
    name: String,
    count: usize,
    looks: Vec<PreviewLook>,
}

#[derive(Clone, Copy)]
pub(super) struct PlaceSignals {
    view: Signal<HeadingView>,
    name: DraftField,
    note: DraftField,
    inner: Signal<Vec<Inner>>,
}

/// 标题上的东西说的是哪里：按条件找的时候不说。
fn place(model: &ShellViewModel) -> Option<Place> {
    here(model).filter(|_| model.inspect.criteria.is_empty())
}

fn project(model: &ShellViewModel) -> HeadingView {
    let Some(place) = place(model) else {
        return HeadingView::default();
    };
    let state = &model.collections;
    HeadingView {
        names: matches!(place, Place::Collection(_)),
        mark: state.shows_mark(&place),
        note: state.shows_note(&place),
        look: state.look(&place),
        look_open: state.heading.look_open(&place),
        place: Some(place),
    }
}

/// 名字和说明两个输入框里的字。
fn texts(model: &ShellViewModel) -> (String, String) {
    let state = &model.collections;
    match place(model) {
        Some(place) => {
            let name = match &place {
                Place::Collection(id) => state.name_text(id),
                Place::Folder(_) => String::new(),
            };
            (name, state.note_text(&place))
        }
        None => Default::default(),
    }
}

/// 眼前的合集里面的几个。按条件找的时候只看结果。
fn inside(model: &ShellViewModel) -> Vec<Inner> {
    let Some(Place::Collection(id)) = place(model) else {
        return Vec::new();
    };
    let items = tree::inside(model.collections.list(), Some(&id));
    items
        .map(|item| Inner {
            id: item.collection_id.clone(),
            name: item.name.clone(),
            count: item.count,
            looks: item
                .samples
                .iter()
                .map(|path| PreviewLook {
                    texture: Some(path.clone()).filter(|path| model.files.cover_ready(path)),
                    slot: Some(path.clone()),
                    ..PreviewLook::default()
                })
                .collect(),
        })
        .collect()
}

impl PlaceSignals {
    pub(super) fn new(model: &ShellViewModel) -> Self {
        let (name, note) = texts(model);
        Self {
            view: signal(project(model)),
            name: DraftField::new(&name),
            note: DraftField::new(&note),
            inner: signal(inside(model)),
        }
    }

    pub(super) fn write(&self, model: &ShellViewModel) {
        let (name, note) = texts(model);
        self.view.try_set_if_changed(project(model));
        self.name.sync(&name);
        self.note.sync(&note);
        self.inner.try_set_if_changed(inside(model));
    }

    /// 名字用输入框写，标题那行字让开。
    pub(super) fn names(&self) -> bool {
        self.view.with(|view| view.names)
    }

    fn place(&self) -> Option<Place> {
        self.view.with_untracked(|view| view.place.clone())
    }
}

/// 输入框高 `line`。单行输入框的字号只认控件档，字多大由外面的 [`line`] 换掉主题的正文字号来给。
fn write_text(input: &mut TextInput, line: f32, weight: TextWeight) {
    style::bare_input(input);
    input.style.painter = Some(FieldFrame.into());
    let layout = std::sync::Arc::make_mut(&mut input.style.layout);
    crate::theme_map::control_weight(layout, weight);
    tiers::follow_body_size(layout);
    tiers::height(layout, style::Height::Px(line));
    tiers::padding(layout, &Edge::X, NOTE_INSET);
    // 框比字宽出一截，字还和上下几行对齐。
    tiers::margin_by(layout, &[Edge::Left], tiers::space_out_expr(NOTE_INSET));
    layout.max_width = Some(LengthSpec::Px(FIELD_WIDTH));
}

/// 正在写的输入框画一圈强调色，指着时垫一点底，别的时候和正文一样。
#[derive(Clone, Copy, Debug)]
struct FieldFrame;

impl Painter for FieldFrame {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let state = cx.state();
        let bounds = cx.bounds();
        if state.focused {
            let ring = cx.metrics().focus_ring.width;
            let paint = nana_ui::runtime::BoxPaint::fill(SemanticColorRole::Background)
                .border(SemanticColorRole::Accent, ring);
            cx.rounded_rect(bounds, RadiusTier::Md, paint);
        } else if state.hovered {
            let paint = nana_ui::runtime::BoxPaint::fill(SemanticColorRole::Subtle);
            cx.rounded_rect(bounds, RadiusTier::Md, paint);
        }
        cx.draw_default();
    }

    fn paint_key(&self) -> u64 {
        1
    }
}

/// 名字和说明共用的输入框：打一个字记一次，回车和离开时存。
fn field(
    signals: PlaceSignals,
    draft: DraftField,
    input: TextInput,
    key: &'static str,
    set: fn(Place, String) -> HeadingMessage,
) -> nana_ui::runtime::view::El<TextInput> {
    let commit = move || {
        let place = signals.place()?;
        Some(heading(HeadingMessage::Commit(place)))
    };
    widget(input)
        .model(draft.signal())
        .key(key)
        .on_cx(move |_, event: &TextChanged, cx| {
            if let Some(place) = signals.place() {
                cx.dispatch_program_all(heading(set(place, event.value.to_string())));
            }
        })
        .on_cx(move |_, _: &TextSubmitted, cx| {
            if let Some(message) = commit() {
                cx.dispatch_program_all(message);
            }
        })
        .on_cx(move |_, event: &FocusWithinChanged, cx| {
            if let Some(message) = commit().filter(|_| !event.focused) {
                cx.dispatch_program_all(message);
            }
        })
}

fn heading(message: HeadingMessage) -> super::super::ShellMessage {
    collection_message(CollectionMessage::Heading(message))
}

/// 名字输入框的键，「改名」靠它找到焦点。
pub(in crate::shell) const NAME_KEY: &str = "collection-name";

/// 合集的名字，和标题一样大。
pub(super) fn name_field(signals: PlaceSignals) -> AnyView {
    let mut input = TextInput::new(signals.name.current()).label("合集名字");
    write_text(&mut input, style::TITLE_LINE, TextWeight::Bold);
    let input = field(
        signals,
        signals.name,
        input,
        NAME_KEY,
        HeadingMessage::SetName,
    );
    line(style::TITLE_SIZE)
        .visible(move || signals.names())
        .children((input,))
        .into_any()
}

/// 标题下的一句说明。
pub(super) fn note_field(signals: PlaceSignals) -> AnyView {
    let view = signals.view;
    let mut input = TextInput::new(signals.note.current())
        .label("说明")
        .placeholder("写句说明");
    write_text(&mut input, NOTE_HEIGHT, TextWeight::Regular);
    let input = field(
        signals,
        signals.note,
        input,
        "place-note",
        HeadingMessage::SetNote,
    )
    .prop::<Option<std::sync::Arc<str>>, fields::text_input::label>(move || {
        let folder = view.with(|view| matches!(view.place, Some(Place::Folder(_))));
        Some(
            if folder {
                "文件夹说明"
            } else {
                "合集说明"
            }
            .into(),
        )
    });
    line(NOTE_SIZE)
        .visible(move || view.with(|view| view.note))
        .children((input,))
        .into_any()
}

/// 里面的输入框字是 `size` 这么大的一行。
fn line(size: f32) -> nana_ui::runtime::view::El<Stack> {
    let row = Stack::row(0.0)
        .align(AlignSpec::Center)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0));
    widget(row).theme_scope(move || ThemePatch {
        typography: Some(TypographyPatch {
            body: Some(size),
            ..TypographyPatch::default()
        }),
        ..ThemePatch::default()
    })
}

/// 没选图标时画什么。
fn drawn(view: &HeadingView) -> look::Drawn {
    match &view.place {
        Some(Place::Folder(_)) => view.look.drawn(look::ICONS[0].icon),
        _ => view.look.collection(),
    }
}

/// 标题左边的图标：浅灰的一块，点了在下面换图标和颜色。
pub(super) fn mark(signals: PlaceSignals) -> AnyView {
    let view = signals.view;
    let open = move || view.with(|view| view.look_open);
    let tile = move || tile_style(open());
    let glyph = move || view.with(drawn);
    let face = widget(Stack::row(0.0).style(untrack(tile)))
        .prop::<NodeStyle, StyleField>(tile)
        .children((widget(untrack(glyph).node(MARK_ICON))
            .prop::<Icon, GlyphIcon>(move || glyph().icon)
            .prop::<NodeStyle, StyleField>(move || glyph().style()),));
    let popover = Popover::new()
        .trigger("换图标和颜色")
        .bare_trigger(true)
        .alignment(PopoverAlignment::Start)
        .gap(tiers::space_px(SpacingStep::Md))
        .padding(tiers::space_px(SpacingStep::Xl))
        .trigger_style(super::toolbar::tall_trigger_style(style::Height::Px(MARK)))
        .width(LOOK_WIDTH);
    let popover = widget(popover)
        .prop::<bool, PopoverOpen>(open)
        .trigger(face)
        .children((when(open, move || look_panel(signals)),))
        .key("place-look")
        .on_cx(move |_, toggled: &PopoverToggled, cx| {
            if toggled.open == untrack(open) {
                return;
            }
            if let Some(place) = signals.place() {
                cx.dispatch_program_all(heading(HeadingMessage::OpenLook(place, toggled.open)));
            }
        });
    // 往下让一点，和右边三行字对着中间。
    let place = tiers::pad(
        Stack::row(0.0).grow(0.0).shrink(0.0),
        &[Edge::Top],
        SpacingStep::Md,
    );
    widget(place)
        .visible(move || view.with(|view| view.mark))
        .children((popover,))
        .key("place-mark")
        .into_any()
}

fn tile_style(open: bool) -> NodeStyle {
    let tile = Stack::row(0.0)
        .align(AlignSpec::Center)
        .justify(JustifySpec::Center)
        .surface(if open {
            SemanticColorRole::AccentSoft
        } else {
            SemanticColorRole::Subtle
        })
        .radius(RadiusTier::Xxl);
    let mut style = style::fixed(tile, MARK, MARK).node_style();
    style.set_foreground(Some(SemanticColorRole::Muted));
    style.painter = open.then(|| MarkRing.into());
    style
}

/// 弹层开着时图标外面的一圈。
#[derive(Clone, Copy, Debug)]
struct MarkRing;

impl Painter for MarkRing {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let ring = cx.metrics().focus_ring.width;
        let paint = nana_ui::runtime::BoxPaint::fill(SemanticColorRole::AccentSoft)
            .border(SemanticColorRole::Accent, ring);
        let bounds = cx.bounds();
        cx.rounded_rect(bounds, RadiusTier::Xxl, paint);
    }

    fn paint_key(&self) -> u64 {
        1
    }
}

/// 图标和颜色：上面六个一排的图标，下面一排色点。选了马上换，弹层留着。
fn look_panel(signals: PlaceSignals) -> AnyView {
    let folder = matches!(signals.place(), Some(Place::Folder(_)));
    let icons = look::ICONS
        .into_iter()
        .enumerate()
        .map(|(index, item)| icon_cell(signals, index, item, folder))
        .collect::<Vec<_>>();
    let mut rows = Vec::new();
    let mut icons = icons.into_iter();
    loop {
        let row = icons.by_ref().take(6).collect::<Vec<_>>();
        if row.is_empty() {
            break;
        }
        rows.push(
            widget(
                Stack::row(0.0)
                    .justify(JustifySpec::SpaceBetween)
                    .width(LengthSpec::Fill),
            )
            .children(row)
            .into_any(),
        );
    }
    let dots = std::iter::once(look::PLAIN)
        .chain(look::TINTS)
        .map(|tint| tint_dot(signals, tint))
        .collect::<Vec<_>>();
    widget(style::column(SpacingStep::Lg).width(LengthSpec::Fill))
        .children((
            widget(style::column(SpacingStep::Xs).width(LengthSpec::Fill)).children(rows),
            widget(
                Stack::row(0.0)
                    .justify(JustifySpec::SpaceBetween)
                    .width(LengthSpec::Fill),
            )
            .children(dots),
        ))
        .key("place-look-panel")
        .into_any()
}

/// 一格能选的样子，读屏念名字，选中的垫浅蓝底。
fn cell(
    name: String,
    size: Square,
    picked: Option<SemanticColorRole>,
    chosen: impl Fn() -> bool + Send + 'static,
) -> LookCell {
    let frame = Stack::row(0.0)
        .align(AlignSpec::Center)
        .justify(JustifySpec::Center)
        .radius(RadiusTier::Md);
    let mut frame = frame.shrink(0.0).node_style();
    tiers::square(&mut frame, size);
    frame.set_foreground(Some(SemanticColorRole::Text));
    frame.interaction.hovered.background = Some(SemanticColorRole::Hover);
    frame.interaction.selected.background = picked;
    frame.painter = Some(
        ItemFocusRing {
            radius: RadiusTier::Md,
        }
        .into(),
    );
    widget(ListItem::new(name).style(frame)).prop::<bool, fields::list_item::selected>(chosen)
}

type LookCell = nana_ui::runtime::view::El<ListItem>;

fn icon_cell(signals: PlaceSignals, index: usize, item: look::LookIcon, folder: bool) -> AnyView {
    let view = signals.view;
    // 第一格是没选：文件夹是文件夹的样子，合集是合集的样子。
    let plain = index == 0;
    let name = if plain && !folder {
        "合集"
    } else {
        item.label
    };
    let chosen = move || {
        view.with(|view| match look::icon_of(view.look.icon.as_deref()) {
            Some(now) => now.key == item.key,
            None => plain,
        })
    };
    let glyph = move || {
        let mine = Look {
            icon: (!plain).then(|| item.key.to_string()),
            color: view.with(|view| view.look.color.clone().filter(|_| chosen())),
        };
        if folder {
            mine.drawn(item.icon)
        } else {
            mine.collection()
        }
    };
    let icon: IconGlyph = untrack(glyph).node(LOOK_ICON);
    let icon = widget(icon).prop::<NodeStyle, StyleField>(move || glyph().style());
    let middle = Stack::row(0.0)
        .align(AlignSpec::Center)
        .justify(JustifySpec::Center)
        .width(LengthSpec::Fill)
        .height(LengthSpec::Fill);
    cell(
        format!("图标 {name}"),
        Square::Px(LOOK_CELL),
        Some(SemanticColorRole::AccentSoft),
        chosen,
    )
    .content(widget(middle).children((icon,)))
    .key(format!("place-icon-{}", item.key))
    .on_cx(move |_, _: &Activate, cx| {
        let icon = if plain { "" } else { item.key };
        if let Some(place) = signals.place() {
            cx.dispatch_program_all(heading(HeadingMessage::SetLook {
                place,
                icon: Some(icon.into()),
                color: None,
            }));
        }
    })
    .into_any()
}

fn tint_dot(signals: PlaceSignals, tint: look::Tint) -> AnyView {
    let view = signals.view;
    let chosen = move || view.with(|view| view.look.tint().unwrap_or(look::PLAIN).key == tint.key);
    let face = move || {
        let color = SwatchColor::Rgb(tint.rgb);
        sized_dot(color, LOOK_DOT, LOOK_DOT_RING, chosen()).node_style()
    };
    let ring = Square::Tier(SquareSize::Control(ControlSize::Medium));
    let mut cell = cell(
        tint.label.into(),
        ring,
        // 选中的外面已经画了一圈，不再垫底。
        None,
        chosen,
    );
    cell = cell
        .content(widget(Stack::row(0.0).style(untrack(face))).prop::<NodeStyle, StyleField>(face));
    cell.key(format!("place-tint-{}", tint.key))
        .on_cx(move |_, _: &Activate, cx| {
            if let Some(place) = signals.place() {
                cx.dispatch_program_all(heading(HeadingMessage::SetLook {
                    place,
                    icon: None,
                    color: Some(tint.key.into()),
                }));
            }
        })
        .into_any()
}

/// 里面的合集，一排小卡，点了进去。没有时不占位。
pub(super) fn inner_collections(signals: PlaceSignals) -> AnyView {
    let inner = signals.inner;
    let ids = computed(move || {
        inner.with(|inner| {
            let ids = inner.iter().map(|item| item.id.clone());
            ids.collect::<Vec<_>>()
        })
    });
    let cards = each(ids, String::clone, move |id| inner_card(inner, id))
        .horizontal(tiers::space_px(SpacingStep::Xl))
        .css(css! { flex-wrap: wrap; gap: theme(space-xl); });
    widget(
        Stack::row(0.0)
            .width(LengthSpec::Fill)
            .with_layout(|layout| {
                tiers::padding(layout, &Edge::X, super::grid::LIST_PADDING_STEP);
                tiers::padding(layout, &[Edge::Top], SpacingStep::Xxl);
            }),
    )
    .visible(move || inner.with(|inner| !inner.is_empty()))
    .children((cards,))
    .key("inner-collections")
    .into_any()
}

/// 小卡上的名字最宽这么多，再长就截断。
const NAME_WIDTH: f32 = 240.0;

fn inner_card(inner: Signal<Vec<Inner>>, id: String) -> AnyView {
    let read = {
        let id = id.clone();
        move || {
            inner.with(|inner| {
                let found = inner.iter().find(|item| item.id == id);
                found.cloned().unwrap_or(Inner {
                    id: id.clone(),
                    name: String::new(),
                    count: 0,
                    looks: Vec::new(),
                })
            })
        }
    };
    let now = untrack(&read);
    let mut frame = style::row(SpacingStep::Xl)
        .align(AlignSpec::Center)
        .width(LengthSpec::MaxContent)
        .shrink(0.0)
        .surface(SemanticColorRole::Subtle)
        .radius(RadiusTier::Xl)
        .with_layout(|layout| {
            tiers::padding(
                layout,
                &[Edge::Left, Edge::Top, Edge::Bottom],
                SpacingStep::Md,
            );
            tiers::padding(layout, &[Edge::Right], SpacingStep::Xxl);
        })
        .node_style();
    frame.interaction.hovered.background = Some(SemanticColorRole::Hover);
    frame.painter = Some(
        ItemFocusRing {
            radius: RadiusTier::Xl,
        }
        .into(),
    );
    let looks = {
        let read = read.clone();
        computed(move || (0..read().looks.len()).collect::<Vec<_>>())
    };
    let thumbs = {
        let read = read.clone();
        let key = id.clone();
        each(
            looks,
            |index| *index,
            move |index: usize| {
                let read = read.clone();
                let picture = preview_box(
                    move || read().looks.get(index).cloned().unwrap_or_default(),
                    Some(THUMB),
                    THUMB,
                    LOOK_ICON,
                    RadiusTier::Sm,
                    &format!("inner-{}-{index}", style::key_part(&key)),
                );
                let out = tiers::space_out_expr(SpacingStep::Xxs);
                // 每张外面留一圈底色，叠着的才分得开。
                let edge = Stack::row(0.0)
                    .surface(SemanticColorRole::Subtle)
                    .radius(RadiusTier::Md)
                    .shrink(0.0)
                    .with_layout(move |layout| {
                        tiers::padding(layout, &Edge::X, SpacingStep::Xxs);
                        tiers::padding(layout, &Edge::Y, SpacingStep::Xxs);
                        tiers::margin_by(layout, &Edge::Y, out.clone());
                        let back = match index {
                            0 => out,
                            _ => out.scaled(2.0).offset(THUMB_STEP - THUMB),
                        };
                        tiers::margin_by(layout, &[Edge::Left], back);
                    });
                widget(edge).children((picture,)).into_any()
            },
        )
        .horizontal(0.0)
        .visible({
            let id = id.clone();
            move || {
                inner.with(|inner| {
                    let mut inner = inner.iter();
                    inner.any(|item| item.id == id && !item.looks.is_empty())
                })
            }
        })
    };
    let (name, count, label) = (read.clone(), read.clone(), read);
    let words = widget(
        Stack::column(0.0)
            .width(LengthSpec::MaxContent)
            .max_width(NAME_WIDTH),
    )
    .children((
        widget(
            style::text(
                now.name.clone(),
                13.0,
                TextWeight::Bold,
                SemanticColorRole::Text,
                20.0,
            )
            .truncating(),
        )
        .prop::<String, fields::text::value>(move || name().name),
        widget(style::small_muted("").nowrap(true))
            .prop::<String, fields::text::value>(move || format!("{} 项", count().count)),
    ));
    widget(ListItem::new(now.name).style(frame))
        .prop::<String, fields::list_item::label>(move || {
            let now = label();
            format!("{}，{} 项", now.name, now.count)
        })
        .content(
            widget(
                style::row(SpacingStep::Xl)
                    .width(LengthSpec::MaxContent)
                    .align(AlignSpec::Center),
            )
            .children((thumbs, words)),
        )
        .key(format!("inner-collection-{}", style::key_part(&id)))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(collection_message(CollectionMessage::Open(id.clone())))
        })
        .into_any()
}

/// 里面的合集的缩略图要解码。
pub(in crate::shell) fn covers(model: &ShellViewModel) -> impl Iterator<Item = String> {
    let id = shown(model);
    let inner = id.map(|id| tree::inside(model.collections.list(), Some(id)));
    let inner = inner.into_iter().flatten();
    inner.flat_map(|item| item.samples.iter().cloned())
}
