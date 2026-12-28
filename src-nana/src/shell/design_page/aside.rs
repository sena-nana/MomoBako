//! 设计稿右栏里宿主自己知道的那几段：第几稿、图层、用到的字体、旁边导出的图和链接的文件。没有的段不出现。

use std::sync::Arc;

use nana_ui::icons_tabler::{CHEVRON_DOWN, CHEVRON_RIGHT};
use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{
    AnyView, IntoView, Item, Signal, Store, StoreList, StorePath, computed, dynamic, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, IconButton, LengthSpec, List, ListItem, NodeStyle, RadiusTier,
    SemanticColorRole, Stack, Text,
};
use nana_ui_core::{ControlSize, PositionSpec, SpacingStep, TextWeight};

use super::look::{DesignSignals, DesignView, DraftCell, FontLine, LayerRow, Link, Picture};
use super::{DesignMessage, design_message};
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::style::{self, column, row};
use crate::shell::files_view::thumbnail_box;
use crate::shell::group_list::filling;
use crate::shell::inspect_view::image_stage::CurrentRing;
use crate::shell::player_view::cover::cover_image;
use crate::theme_map::tiers::{self, Edge};

/// 图层一行的高和小图；组往里缩多少，最多缩几层。
const ROW: f32 = 38.0;
const THUMB: f32 = 28.0;
const INDENT: f32 = 14.0;
const DEEPEST: usize = 6;
/// 一稿的缩略图，和导出的图。
const DRAFT: (f32, f32) = (88.0, 104.0);
const EXPORT: f32 = 64.0;
/// 字体样张那一格的宽和字号。
const SAMPLE: f32 = 46.0;
const SAMPLE_SIZE: f32 = 24.0;

type LayerItem = Item<Store<Vec<LayerRow>>, String, LayerRow>;

/// 右栏的几段。
pub(in crate::shell) fn aside(signals: DesignSignals) -> AnyView {
    let view = signals.view;
    widget(block(SpacingStep::Xxl))
        .visible(move || view.with(|view| *view != DesignView::default()))
        .children((
            sentences(view),
            drafts(view),
            layers(signals),
            fonts(view),
            exports(view),
            links(view),
        ))
        .key("design-aside")
        .into_any()
}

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

fn heading(text: impl Into<String>) -> AnyView {
    widget(words(text, SemanticColorRole::Muted)).into_any()
}

/// 看不全的原因，和「这是第 3 稿，看前两稿」。
fn sentences(view: Signal<DesignView>) -> AnyView {
    let note = move || view.with(|view| view.note.clone());
    let draft = move || view.with(|view| view.draft.0.clone());
    widget(block(SpacingStep::Xs))
        .visible(move || !note().is_empty() || !draft().is_empty())
        .children((
            widget(style::wrapping(words("", SemanticColorRole::Muted)))
                .prop::<String, HiddenWhenEmpty<fields::text::value>>(note)
                .key("design-note"),
            style::text_action(
                "design-retry",
                || "重试".into(),
                SemanticColorRole::Accent,
                move || view.with(|view| view.retry).then_some(true),
                || Some(design_message(DesignMessage::Retry)),
            ),
            widget(Stack::row(0.0).align(AlignSpec::Center))
                .visible(move || !draft().is_empty())
                .children((
                    widget(words("", SemanticColorRole::Muted).nowrap(true))
                        .prop::<String, fields::text::value>(draft)
                        .key("design-draft"),
                    style::text_action(
                        "design-drafts-open",
                        move || view.with(|view| view.draft.1.clone()),
                        SemanticColorRole::Accent,
                        || Some(true),
                        || Some(design_message(DesignMessage::Drafts)),
                    ),
                )),
        ))
        .into_any()
}

/// 各稿的缩略图，正在看的描一圈边。
fn drafts(view: Signal<DesignView>) -> AnyView {
    let shown = computed(move || view.with(|view| (view.draft_title.clone(), view.drafts.clone())));
    dynamic(
        shown,
        |(title, drafts): &(String, Vec<DraftCell>)| match drafts.is_empty() {
            true => ().into_any(),
            false => widget(block(SpacingStep::Lg))
                .children((
                    heading(title.clone()),
                    widget(tiles(title.clone()))
                        .children(drafts.iter().map(draft).collect::<Vec<_>>()),
                ))
                .key("design-drafts")
                .into_any(),
        },
    )
    .into_any()
}

/// 一排放不下就折到下一行的小图。
fn tiles(label: impl Into<String>) -> List {
    List::new().label(label.into()).style(
        row(SpacingStep::Lg)
            .wrap(true)
            .align(AlignSpec::Start)
            .width(LengthSpec::Fill)
            .node_style(),
    )
}

fn draft(cell: &DraftCell) -> AnyView {
    let weight = if cell.current {
        TextWeight::Bold
    } else {
        TextWeight::Regular
    };
    let mut name = style::text(
        cell.picture.name.clone(),
        13.0,
        weight,
        SemanticColorRole::Text,
        13.0 * style::LINE_BODY,
    )
    .truncating();
    name.decorative = true;
    Arc::make_mut(&mut name.style.layout).max_width = Some(LengthSpec::Px(DRAFT.0));
    let mut day = style::small_muted(cell.day.clone()).truncating();
    day.decorative = true;
    widget(
        style::column(SpacingStep::Xxs)
            .width(LengthSpec::Px(DRAFT.0))
            .grow(0.0)
            .shrink(0.0),
    )
    .children((
        picture(&cell.picture, DRAFT, cell.current),
        widget(name),
        widget(day),
    ))
    .into_any()
}

/// 点了就去看的一张小图。
fn picture(picture: &Picture, (width, height): (f32, f32), current: bool) -> AnyView {
    let key = style::key_part(&picture.path);
    let look = picture.look.clone();
    let face = thumbnail_box(
        move || look.clone(),
        width,
        height,
        RadiusTier::Lg,
        &format!("design-picture-{key}"),
    );
    let mut entry = ListItem::new(String::new()).accessible_name(picture.name.clone());
    entry.style = style::fixed(Stack::column(0.0), width, height)
        .radius(RadiusTier::Lg)
        .painter(CurrentRing { current })
        .node_style();
    let path = picture.path.clone();
    widget(entry)
        .content(face)
        .key(format!("design-open-{key}"))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(design_message(DesignMessage::Open(path.clone())));
        })
        .into_any()
}

/// 「图层，点一层只看它」和每一层。
fn layers(signals: DesignSignals) -> AnyView {
    let view = signals.view;
    let title = move || {
        view.with(|view| match &view.solo {
            Some(name) => format!("只看着「{name}」，"),
            None => "图层，点一层只看它".to_string(),
        })
    };
    let rows = signals
        .layers
        .keyed(|row: &LayerRow| row.id.clone())
        .each(layer)
        .container(
            widget(
                List::new().label("图层").style(
                    Stack::column(0.0)
                        .width(LengthSpec::Fill)
                        .min_width(LengthSpec::Px(0.0))
                        .node_style(),
                ),
            )
            .key("design-layer-rows"),
        );
    widget(block(SpacingStep::Xs))
        .visible(move || view.with(|view| view.layered))
        .children((
            widget(
                Stack::row(0.0)
                    .align(AlignSpec::Center)
                    .width(LengthSpec::Fill)
                    .min_width(LengthSpec::Px(0.0)),
            )
            .children((
                widget(words("", SemanticColorRole::Muted).truncating())
                    .prop::<String, fields::text::value>(title)
                    .key("design-layers-title"),
                style::text_action(
                    "design-whole",
                    || "看整张".into(),
                    SemanticColorRole::Accent,
                    move || view.with(|view| view.solo.is_some()).then_some(true),
                    || Some(design_message(DesignMessage::Whole)),
                ),
            )),
            rows,
            style::text_action(
                "design-layers-more",
                move || view.with(|view| format!("还有 {} 层，都列出来", view.more)),
                SemanticColorRole::Accent,
                move || view.with(|view| view.more > 0).then_some(true),
                || Some(design_message(DesignMessage::AllLayers)),
            ),
        ))
        .key("design-layers")
        .into_any()
}

fn layer(item: LayerItem) -> AnyView {
    let first = item.get_untracked();
    let key = style::key_part(&first.id);
    let read = move |pick: fn(&LayerRow) -> String| move || item.try_with(pick).unwrap_or_default();
    let chosen = move || item.try_with(|row| row.chosen).unwrap_or_default();
    let look = move || {
        let weight = if chosen() {
            TextWeight::Semibold
        } else {
            TextWeight::Regular
        };
        let text = style::text(
            "",
            13.0,
            weight,
            SemanticColorRole::Text,
            13.0 * style::LINE_BODY,
        );
        filling(text.truncating()).style
    };
    let name = widget(Text::new(first.name.clone()))
        .prop::<NodeStyle, StyleField>(look)
        .prop::<String, fields::text::value>(read(|row| row.name.clone()));
    let mut note = style::small_muted(first.note.clone()).nowrap(true);
    Arc::make_mut(&mut note.style.layout).flex_shrink = Some(0.0);
    let mut entry = ListItem::new(first.name.clone())
        .read_only(!first.drawable)
        .gap(tiers::space_px(SpacingStep::Lg));
    {
        let style = &mut entry.style;
        style.set_radius(Some(RadiusTier::Md));
        style.set_control_height(None);
        style.set_control_padding_x(None);
        style.interaction.selected.background = None;
        let layout = Arc::make_mut(&mut style.layout);
        layout.width = Some(LengthSpec::Fill);
        layout.min_width = Some(LengthSpec::Px(0.0));
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
        layout.height = Some(LengthSpec::Px(ROW));
        layout.min_height = Some(LengthSpec::Px(ROW));
    }
    let id = first.id.clone();
    let entry = widget(entry)
        .prop::<bool, fields::list_item::selected>(chosen)
        .content(name)
        .trailing(widget(note).prop::<String, fields::text::value>(read(|row| row.note.clone())))
        .key(format!("design-layer-{key}"))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(design_message(DesignMessage::Layer(id.clone())));
        });
    let head = match first.open {
        Some(_) => fold(item, &first, &key),
        None => thumb(item, chosen),
    };
    widget(
        row(SpacingStep::Lg)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .with_layout(|layout| {
                let depth = first.level.min(DEEPEST) as f32;
                tiers::pad_edge_px(layout, Edge::Left, depth * INDENT);
            }),
    )
    .children((head, entry))
    .key(format!("design-layer-row-{key}"))
    .into_any()
}

/// 展开或收起一组，占着小图的位置。
fn fold(item: LayerItem, first: &LayerRow, key: &str) -> AnyView {
    let open = move || {
        item.try_with(|row| row.open == Some(true))
            .unwrap_or_default()
    };
    let label = move || {
        Arc::<str>::from(if open() {
            "收起这一组"
        } else {
            "展开这一组"
        })
    };
    let icon = move || if open() { CHEVRON_DOWN } else { CHEVRON_RIGHT };
    let id = first.id.clone();
    let mut button = IconButton::new(CHEVRON_RIGHT, "展开这一组").size(ControlSize::Small);
    {
        let layout = Arc::make_mut(&mut button.style.layout);
        layout.width = Some(LengthSpec::Px(THUMB));
        layout.min_width = Some(LengthSpec::Px(THUMB));
        layout.flex_shrink = Some(0.0);
    }
    widget(button)
        .prop::<nana_ui_core::Icon, fields::icon_button::icon>(icon)
        .prop::<Arc<str>, fields::icon_button::label>(label)
        .key(format!("design-fold-{key}"))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(design_message(DesignMessage::Fold(id.clone())));
        })
        .into_any()
}

/// 一层的小图，透明的地方已经垫了底色。还没画好时是一块浅底。
fn thumb(item: LayerItem, chosen: impl Fn() -> bool + Copy + Send + 'static) -> AnyView {
    let url = computed(move || item.try_with(|row| row.thumb.clone()).flatten());
    let look = move || {
        style::fixed(Stack::column(0.0), THUMB, THUMB)
            .surface(SemanticColorRole::Subtle)
            .radius(RadiusTier::Md)
            .painter(CurrentRing { current: chosen() })
            .with_layout(|layout| {
                tiers::border(layout, 1);
                layout.position = PositionSpec::Relative;
                layout.paint.content_image = url.get().map(cover_image);
            })
            .node_style()
    };
    widget(Stack::column(0.0).style(nana_ui::runtime::view::untrack(look)))
        .prop::<NodeStyle, StyleField>(look)
        .into_any()
}

/// 用到的字体：样张、名字、在不在库里。
fn fonts(view: Signal<DesignView>) -> AnyView {
    section(view, "用到的字体", |view| view.fonts.clone(), font)
}

/// 标题下面一行一个。`pick` 是空的时整段不出现。
fn section<T: Clone + PartialEq + Send + 'static>(
    view: Signal<DesignView>,
    title: &'static str,
    pick: fn(&DesignView) -> Vec<T>,
    line: fn(&T) -> AnyView,
) -> AnyView {
    let shown = computed(move || view.with(pick));
    dynamic(shown, move |items: &Vec<T>| match items.is_empty() {
        true => ().into_any(),
        false => widget(block(SpacingStep::Sm))
            .children((
                heading(title),
                widget(block(SpacingStep::Xxs))
                    .children(items.iter().map(line).collect::<Vec<_>>()),
            ))
            .into_any(),
    })
    .into_any()
}

fn font(line: &FontLine) -> AnyView {
    let sample = match &line.sample {
        Some((words, cut)) => {
            let mut text = Text::new(words.clone());
            text.style.set_foreground(Some(SemanticColorRole::Text));
            text.decorative = true;
            let layout = Arc::make_mut(&mut text.style.layout);
            layout.font_size = Some(SAMPLE_SIZE);
            tiers::line_px(layout, SAMPLE_SIZE, ROW);
            cut.apply(layout);
            text.nowrap(true)
        }
        None if line.path.is_some() => words("", SemanticColorRole::Muted),
        None => words("没有", SemanticColorRole::Muted),
    };
    let sample = widget(style::fixed(Stack::row(0.0), SAMPLE, ROW).align(AlignSpec::Center))
        .children((widget(sample),));
    let name = widget(filling(
        words(line.name.clone(), SemanticColorRole::Text).truncating(),
    ));
    let place = match &line.path {
        Some(path) => open_link("在库里", path),
        None => {
            let mut lost = words("库里没找到", SemanticColorRole::Danger).nowrap(true);
            Arc::make_mut(&mut lost.style.layout).flex_shrink = Some(0.0);
            widget(lost).into_any()
        }
    };
    widget(
        row(SpacingStep::Lg)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((sample, name, place))
    .into_any()
}

/// 写成字的一个文件，点了就去看。
fn open_link(label: &str, path: &str) -> AnyView {
    let (label, path) = (label.to_string(), path.to_string());
    style::text_action(
        format!("design-link-{}", style::key_part(&path)),
        move || label.clone(),
        SemanticColorRole::Accent,
        || Some(true),
        move || Some(design_message(DesignMessage::Open(path.clone()))),
    )
}

fn exports(view: Signal<DesignView>) -> AnyView {
    let shown = computed(move || view.with(|view| view.exports.clone()));
    dynamic(shown, |exports: &Vec<Picture>| match exports.is_empty() {
        true => ().into_any(),
        false => widget(block(SpacingStep::Lg))
            .children((
                heading("旁边导出的图"),
                widget(tiles("旁边导出的图")).children(
                    exports
                        .iter()
                        .map(|one| picture(one, (EXPORT, EXPORT), false))
                        .collect::<Vec<_>>(),
                ),
            ))
            .key("design-exports")
            .into_any(),
    })
    .into_any()
}

/// 链接的文件：找到的能点，缺的写成红的一句。
fn links(view: Signal<DesignView>) -> AnyView {
    let shown = computed(move || view.with(|view| (view.links.clone(), view.lost.clone())));
    dynamic(shown, |(links, lost): &(Vec<Link>, String)| {
        if links.is_empty() && lost.is_empty() {
            return ().into_any();
        }
        let mut lines = links
            .iter()
            .map(|link| match &link.path {
                Some(path) => open_link(&link.name, path),
                None => widget(words(link.name.clone(), SemanticColorRole::Text)).into_any(),
            })
            .collect::<Vec<_>>();
        if !lost.is_empty() {
            lines.push(
                widget(style::wrapping(words(
                    lost.clone(),
                    SemanticColorRole::Danger,
                )))
                .into_any(),
            );
        }
        widget(block(SpacingStep::Sm))
            .children((
                heading("链接的文件"),
                widget(block(SpacingStep::Xxs).align(AlignSpec::Start)).children(lines),
            ))
            .key("design-links")
            .into_any()
    })
    .into_any()
}
