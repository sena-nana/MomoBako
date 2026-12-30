//! 「看着像的」：左边并排比正在看的这一组，右边是别的组。
//!
//! 大图解好以前画缩略图，都按原来的比例放进同样大的灰底框。右边那一列只建露出来的，换一组比时行不重建。

use std::sync::Arc;

use nana_ui::runtime::view::fields;
use nana_ui::runtime::view::{
    AnyView, Computed, IntoView, computed, css, dynamic, each, each_virtual, node_ref, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, LengthSpec, ListItem, ListItemRole, NodeStyle, RadiusTier, ScrollAxes,
    ScrollView, SemanticColorRole, Stack, Text,
};
use nana_ui_core::{
    BackgroundImage, BackgroundImageFit, BackgroundPosition, BackgroundRepeat, ControlSize,
    SpacingStep, TextWeight,
};

use super::super::field_bind::StyleField;
use super::super::files_view::PreviewLook;
use super::super::files_view::style::{self, ButtonLook, Height, Inset};
use super::super::operations::view::stacked_picture;
use super::drawn::{Drawn, drawn};
use super::same_view::want_thumbnails;
use super::view::DuplicateSignals;
use super::words::{Fact, missed, near_fact, picture_facts, stem};
use super::{DuplicateMessage, duplicate_message};
use crate::backend::services::repository::{DuplicatePicture, SimilarGroup};
use crate::theme_map::tiers::{self, Edge};

/// 一张最宽多少，框多高，两张之间隔多远。画板给的尺寸，主题没有对应的档。
const WIDTH: f32 = 430.0;
const HEIGHT: f32 = 480.0;
/// 三张以上时一张窄到这么多就换行。
const LEAST: f32 = 300.0;
const GAP: f32 = 24.0;
/// 右边那一列多宽，一行多高，离左边多远。
const GROUPS: f32 = 216.0;
const ROW: f32 = 64.0;
const ROW_GAP: f32 = tiers::space_px(SpacingStep::Xs);
const ASIDE: f32 = 40.0;
/// 「大小」「格式」那一列多宽。
const NAME: f32 = 52.0;

/// 「留这张」：第一张是实底，别的是淡底。
const KEEP: ButtonLook = ButtonLook {
    height: Height::Control(ControlSize::Large),
    padding_x: Inset::Step(SpacingStep::Xxxl),
    foreground: SemanticColorRole::AccentText,
    background: Some(SemanticColorRole::Accent),
    hover: Some(SemanticColorRole::AccentStrong),
    radius: RadiusTier::Md,
    ..ButtonLook::TOOLBAR
};
const KEEP_OTHER: ButtonLook = ButtonLook {
    foreground: SemanticColorRole::AccentOnSoft,
    background: Some(SemanticColorRole::AccentSoft),
    hover: Some(SemanticColorRole::AccentSoftHover),
    ..KEEP
};

/// 并排比和别的组。
pub(super) fn compare(signals: DuplicateSignals) -> AnyView {
    let current = computed(move || signals.status.with(|status| status.current.clone()));
    let shown = computed(move || {
        let key = current.with(Clone::clone);
        let same = |list: &super::view::Shared<super::state::NearList>| {
            list.0.group(&key).map(|group| (key.clone(), group.clone()))
        };
        signals.near.with(|near| near.as_ref().and_then(same))
    });
    let panes = dynamic(
        shown,
        move |shown: &Option<(String, SimilarGroup)>| match shown {
            Some((_, group)) => panes(signals, group),
            None => ().into_any(),
        },
    )
    .key("duplicate-panes");
    let main = widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
        layout.min_width = Some(LengthSpec::Px(0.0));
        layout.height = Some(LengthSpec::Fill);
        layout.min_height = Some(LengthSpec::Px(0.0));
    }))
    .children((panes,))
    .key("duplicate-compare");
    widget(
        Stack::row(0.0)
            .width(LengthSpec::Fill)
            .height(LengthSpec::Fill)
            .min_height(LengthSpec::Px(0.0))
            .align(AlignSpec::Stretch)
            .grow(1.0)
            .shrink(1.0)
            .with_layout(|layout| {
                tiers::gap_px(layout, ASIDE);
                tiers::padding(layout, &[Edge::Top], SpacingStep::Xl);
            }),
    )
    .children((main, others(signals)))
    .into_any()
}

/// 并排的几张。两张时一人一半，窗口窄了一起变窄；更多时排不下就换行。
fn panes(signals: DuplicateSignals, group: &SimilarGroup) -> AnyView {
    let pair = group.members.len() <= 2;
    let members = drawn(group).iter().enumerate();
    let panes = members.map(|(at, picture)| pane(signals, group, at, picture, pair));
    let panes = panes.collect::<Vec<_>>();
    widget(
        Stack::row(0.0)
            .wrap(!pair)
            .align(AlignSpec::Start)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .with_layout(|layout| tiers::gap_px(layout, GAP)),
    )
    .children(panes)
    .into_any()
}

fn text(size: f32, weight: TextWeight, role: SemanticColorRole, line: f32) -> Text {
    style::text("", size, weight, role, line)
}

/// 一张：灰底框里的图、名字和「留这张」、读到的几行。
fn pane(
    signals: DuplicateSignals,
    group: &SimilarGroup,
    at: usize,
    picture: &DuplicatePicture,
    pair: bool,
) -> AnyView {
    let key = style::key_part(&picture.asset_id);
    let managed = signals.near.with_untracked(|near| {
        near.as_ref()
            .is_some_and(|near| near.0.pictures.managed_by.is_some())
    });
    let (shown, asset_id) = (Drawn::of(group), picture.asset_id.clone());
    let look = if at == 0 { KEEP } else { KEEP_OTHER };
    let mut button = style::styled_button("留这张", None, look);
    crate::theme_map::control_weight(
        Arc::make_mut(&mut button.style.layout),
        TextWeight::Semibold,
    );
    let name = stem(&picture.filename).to_string();
    let spoken = format!("留这张，{name}");
    let keep = widget(button)
        .visible(move || !managed)
        .prop::<bool, fields::button::disabled>(move || signals.busy())
        .prop::<String, fields::button::accessible_name>(move || spoken.clone())
        .key(format!("duplicate-keep-{key}"))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(duplicate_message(DuplicateMessage::KeepPicture {
                drawn: shown.clone(),
                asset_id: asset_id.clone(),
            }));
        });
    let mut title =
        style::text(name, 16.0, TextWeight::Bold, SemanticColorRole::Text, 24.0).truncating();
    {
        let layout = Arc::make_mut(&mut title.style.layout);
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.min_width = Some(LengthSpec::Px(0.0));
    }
    let head = widget(
        style::row(SpacingStep::Lg)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_height(LengthSpec::Px(KEEP.height.px()))
            .with_layout(|layout| {
                tiers::margin(layout, &[Edge::Top], SpacingStep::Xxxl);
                tiers::margin(layout, &[Edge::Bottom], SpacingStep::Xs);
            }),
    )
    .children((widget(title), keep));
    let facts = picture_facts(group, picture);
    let facts = facts.into_iter().map(fact).collect::<Vec<_>>();
    // 不能并的库里不会移走，不提。
    let part_of = picture.part_of.as_ref().filter(|_| !managed);
    let missed = part_of.map(|part_of| {
        let words = style::text(
            missed(part_of),
            13.0,
            TextWeight::Regular,
            SemanticColorRole::Warning,
            19.0,
        );
        widget(style::wrapping(words)).key(format!("duplicate-missed-{key}"))
    });
    widget(
        Stack::column(0.0)
            .min_width(LengthSpec::Px(0.0))
            .with_layout(|layout| {
                layout.max_width = Some(LengthSpec::Px(WIDTH));
                layout.flex_shrink = Some(1.0);
                layout.flex_grow = Some(1.0);
                let least = if pair { 0.0 } else { LEAST };
                layout.flex_basis = Some(LengthSpec::Px(least));
            }),
    )
    .children((stage(signals, picture), head, facts, missed))
    .key(format!("duplicate-pane-{key}"))
    .into_any()
}

/// 灰底框。大图解好了画大图，没有时画缩略图。
fn stage(signals: DuplicateSignals, picture: &DuplicatePicture) -> AnyView {
    let key = style::key_part(&picture.asset_id);
    let content_key = picture.content_key.clone();
    let large = computed(move || {
        signals
            .large
            .with(|large| large.0.get(&content_key).cloned().flatten())
    });
    let held = picture.clone();
    let small = computed(move || {
        let look = signals.look(&held);
        let shape = held.width.zip(held.height);
        let shape = shape.map(|(width, height)| (width as f32, height as f32));
        (look, fitted(shape))
    });
    let image = widget(Stack::fill_column(0.0))
        .prop::<NodeStyle, StyleField>(move || large_style(large.get()))
        .key(format!("duplicate-large-{key}"));
    let thumbnail = dynamic(small, {
        let key = key.clone();
        move |(look, (width, height)): &(PreviewLook, (f32, f32))| {
            let look = look.clone();
            super::super::files_view::thumbnail_box(
                move || look.clone(),
                *width,
                *height,
                RadiusTier::Xs,
                &format!("duplicate-small-{key}"),
            )
        }
    });
    let thumbnail = widget(Stack::column(0.0).align(AlignSpec::Center))
        .visible(move || large.with(Option::is_none))
        .children((thumbnail,));
    widget(
        Stack::column(0.0)
            .align(AlignSpec::Center)
            .justify(nana_ui::runtime::JustifySpec::Center)
            .width(LengthSpec::Fill)
            .shrink(0.0)
            .surface(SemanticColorRole::Subtle)
            .radius(RadiusTier::Xl)
            .with_layout(|layout| {
                // 窗口窄了照比例一起矮下来，名字和「留这张」还看得见。
                layout.aspect_ratio = Some(WIDTH / HEIGHT);
                tiers::padding(layout, &Edge::ALL, SpacingStep::PageTight);
            }),
    )
    .children((image, thumbnail))
    .key(format!("duplicate-stage-{key}"))
    .into_any()
}

/// 没有大图时缩略图多大：缩略图只有 256px，放到它本来的大小，比例照原图。
fn fitted(shape: Option<(f32, f32)>) -> (f32, f32) {
    const EDGE: f32 = 256.0;
    let (width, height) = shape
        .filter(|(width, height)| *width > 0.0 && *height > 0.0)
        .unwrap_or((1.0, 1.0));
    let scale = EDGE / width.max(height);
    ((width * scale).max(1.0), (height * scale).max(1.0))
}

fn large_style(url: Option<Arc<str>>) -> NodeStyle {
    let stack = Stack::fill_column(0.0)
        .width(LengthSpec::Fill)
        .min_height(LengthSpec::Px(0.0))
        .with_layout(|layout| {
            layout.hidden = url.is_none();
            let image = url.map(|url| {
                // 默认会平铺，空出来的地方要留着灰底。
                let mut image =
                    BackgroundImage::url_with_fit(url.to_string(), BackgroundImageFit::Contain);
                if let BackgroundImage::Url {
                    repeat, position, ..
                } = &mut image
                {
                    *repeat = BackgroundRepeat::NoRepeat;
                    *position = BackgroundPosition::center();
                }
                image
            });
            layout.paint.content_image = image;
        });
    stack.node_style()
}

/// 「大小 3000 × 4000，6.8 MB」。
fn fact(fact: Fact) -> AnyView {
    let weight = match fact.strong {
        true => TextWeight::Semibold,
        false => TextWeight::Regular,
    };
    let words = |label, weight, role| style::text(label, 13.0, weight, role, 19.0);
    let mut name = words(
        fact.name.to_string(),
        TextWeight::Regular,
        SemanticColorRole::Muted,
    )
    .nowrap(true);
    {
        let layout = Arc::make_mut(&mut name.style.layout);
        layout.width = Some(LengthSpec::Px(NAME));
        layout.flex_shrink = Some(0.0);
    }
    let value = style::wrapping(words(fact.value, weight, SemanticColorRole::Text));
    widget(
        Stack::row(0.0)
            .align(AlignSpec::Start)
            .width(LengthSpec::Fill)
            .with_layout(|layout| tiers::pad_px(layout, 0.0, 5.0, 5.0)),
    )
    .children((widget(name), widget(value)))
    .into_any()
}

/// 别的组那一行要画的。
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    looks: Vec<PreviewLook>,
    name: String,
    fact: String,
    spoken: String,
}

/// 右边别的组，一行一组。
fn others(signals: DuplicateSignals) -> AnyView {
    let keys = computed(move || {
        signals.near.with(|near| {
            let groups = near.iter().flat_map(|near| &near.0.pictures.groups);
            groups.map(|group| group.key.clone()).collect::<Vec<_>>()
        })
    });
    let rows = each_virtual(keys, String::clone, ROW + ROW_GAP, move |key: String| {
        other(signals, key)
    })
    .scroll_view(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.width = Some(LengthSpec::Px(GROUPS));
        layout.min_width = Some(LengthSpec::Px(GROUPS));
        layout.flex_shrink = Some(0.0);
        layout.height = Some(LengthSpec::Fill);
        layout.min_height = Some(LengthSpec::Px(0.0));
    }))
    .key("duplicate-others");
    rows.into_any()
}

fn other(signals: DuplicateSignals, group: String) -> AnyView {
    let key = style::key_part(&group);
    let entry: Computed<Option<Entry>> = {
        let group = group.clone();
        computed(move || {
            signals.near.with(|near| {
                let near = near.as_ref()?;
                let at = near.0.at(&group)?;
                let group = near.0.group(&group)?;
                let shown = group.members.iter().take(2);
                Some(Entry {
                    looks: shown.map(|member| signals.look(member)).collect(),
                    name: stem(&group.members.first()?.filename).to_string(),
                    fact: near_fact(group),
                    spoken: format!("第 {} 组", at + 1),
                })
            })
        })
    };
    let mounted = node_ref();
    {
        let group = group.clone();
        want_thumbnails(signals, mounted, move || {
            signals.near.with(|near| {
                let group = near.as_ref().and_then(|near| near.0.group(&group));
                group.map(drawn).unwrap_or_default().to_vec()
            })
        });
    }
    let read = move |pick: fn(&Entry) -> &String| {
        move || {
            entry.with(|entry| {
                let entry = entry.as_ref();
                entry.map(|entry| pick(entry).clone()).unwrap_or_default()
            })
        }
    };
    let current = {
        let group = group.clone();
        computed(move || signals.status.with(|status| status.current == group))
    };
    let pictures = each(
        computed(move || {
            let looks = entry.with(|entry| entry.as_ref().map_or(0, |entry| entry.looks.len()));
            (0..looks).collect::<Vec<_>>()
        }),
        |at: &usize| *at,
        {
            let key = key.clone();
            move |at: usize| {
                let look = move || {
                    entry.with(|entry| {
                        let looks = entry.as_ref().map(|entry| &entry.looks);
                        looks
                            .and_then(|looks| looks.get(at).cloned())
                            .unwrap_or_default()
                    })
                };
                stacked_picture(look, at, &format!("duplicate-other-{key}-{at}"))
            }
        },
    )
    .css(css! { flex-direction: row; gap: 0; width: auto; flex-grow: 0; flex-shrink: 0; });
    let name = widget(name_text(false))
        .prop::<String, fields::text::value>(read(|entry| &entry.name))
        .prop::<NodeStyle, StyleField>(move || name_text(current.get()).style);
    let fact = text(12.0, TextWeight::Regular, SemanticColorRole::Muted, 18.0);
    let fact =
        widget(fact.truncating()).prop::<String, fields::text::value>(read(|entry| &entry.fact));
    let words = widget(
        Stack::column(0.0)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0),
    )
    .children((name, fact));
    let content = widget(
        style::row(SpacingStep::Xl)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .node_ref(mounted)
    .children((pictures, words));
    widget(entry_frame())
        .prop::<String, fields::list_item::accessible_name>(read(|entry| &entry.spoken))
        .prop::<bool, fields::list_item::selected>(move || current.get())
        .content(content)
        .key(format!("duplicate-other-{key}"))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(duplicate_message(DuplicateMessage::Compare(group.clone())));
        })
        .into_any()
}

fn entry_frame() -> ListItem {
    let mut item = ListItem::new(String::new());
    item.role = ListItemRole::ToggleButton;
    let style = &mut item.style;
    style.set_radius(Some(RadiusTier::Lg));
    style.set_control_height(None);
    style.set_control_padding_x(None);
    let soft = Some(SemanticColorRole::AccentSoft);
    style.interaction.selected.background = soft;
    style.interaction.selected_hovered.background = soft;
    style.interaction.selected_hovered.border = None;
    let layout = Arc::make_mut(&mut style.layout);
    layout.width = Some(LengthSpec::Fill);
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.height = Some(LengthSpec::Px(ROW));
    layout.min_height = Some(LengthSpec::Px(ROW));
    tiers::margin(layout, &[Edge::Bottom], SpacingStep::Xs);
    tiers::padding(layout, &Edge::X, SpacingStep::Md);
    item
}

fn name_text(current: bool) -> Text {
    let weight = match current {
        true => TextWeight::Semibold,
        false => TextWeight::Regular,
    };
    let mut text = text(13.0, weight, SemanticColorRole::Text, 20.0).truncating();
    let layout = Arc::make_mut(&mut text.style.layout);
    layout.min_width = Some(LengthSpec::Px(0.0));
    text
}
