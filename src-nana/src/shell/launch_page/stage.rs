//! 左栏：大截图和一排小图；没有截图时是图标、名字和一句话，软件接着列各个版本；项目直接写说明。

use std::sync::Arc;

use nana_ui::runtime::view::fields;
use nana_ui::runtime::view::{AnyView, IntoView, Signal, computed, dynamic, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, LengthSpec, List, ListItem, RadiusTier, ScrollAxes, ScrollView,
    SemanticColorRole, Stack, Text,
};
use nana_ui_core::{BackgroundImage, BackgroundImageFit, OverflowSpec, SpacingStep, TextWeight};

use super::look::{LaunchSignals, Shot, StageView, size};
use super::near::Version;
use super::{LaunchMessage, launch_message, picture_name, prose};
use crate::shell::ShellMessage;
use crate::shell::files::FilesMessage;
use crate::shell::files_view::style::{self, column, row};
use crate::shell::files_view::{PreviewLook, thumbnail_box};
use crate::shell::image_view::{ImageViewMessage, image_message};
use crate::shell::inspect_view::image_stage::CurrentRing;
use crate::shell::player_view::cover::cover_image;
use crate::theme_map::tiers::{self, Edge};

/// 有截图时四周留的边；写字的页左边让开「返回」，和字体页一样。
const PICTURE_SIDE: f32 = 28.0;
const PICTURE_TOP: f32 = 24.0;
const WORD_LEFT: f32 = 96.0;
const WORD_RIGHT: f32 = 40.0;
const WORD_TOP: f32 = 48.0;
/// 大截图的比例。差得不多的裁一点铺满，差得多的（老游戏的 4:3、手机的竖屏）整张放进来。
const RATIO: f32 = 16.0 / 9.0;
const COVERS: std::ops::RangeInclusive<f32> = 1.5..=2.0;
/// 小截图。
const SHOT: (f32, f32) = (144.0, 81.0);
/// 图标、名字和一句话。
const ICON: f32 = 136.0;
const NAME: f32 = 30.0;
const SUMMARY: f32 = 15.0;
/// 版本行的高，版本号、大小和日期各占多宽。
const VERSION: f32 = 50.0;
const TITLE: f32 = 84.0;
const SIZE: f32 = 76.0;
const DAY: f32 = 118.0;

/// 左栏。
pub(in crate::shell) fn page(signals: LaunchSignals, stacked: bool) -> AnyView {
    let view = signals.stage;
    let pictured = computed(move || view.with(|view| view.shot.is_some()));
    dynamic(pictured, move |pictured: &bool| {
        let content = match pictured {
            true => with_pictures(view),
            false => in_words(view),
        };
        if stacked {
            return content;
        }
        widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
            layout.width = Some(LengthSpec::Fill);
            layout.min_height = Some(LengthSpec::Px(0.0));
            layout.flex_grow = Some(1.0);
            layout.flex_shrink = Some(1.0);
            layout.flex_basis = Some(LengthSpec::Px(0.0));
        }))
        .children((content,))
        .key("launch-scroll")
        .into_any()
    })
    .css(crate::shell::files_view::bind::fill_container())
    .into_any()
}

/// 一栏内容，四边留多少。
fn sheet(left: f32, top: f32, right: f32, gap: SpacingStep) -> Stack {
    column(gap)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
        .with_layout(|layout| {
            tiers::pad_edge_px(layout, Edge::Left, left);
            tiers::pad_edge_px(layout, Edge::Top, top);
            tiers::pad_edge_px(layout, Edge::Right, right);
            tiers::padding(layout, &[Edge::Bottom], SpacingStep::Page);
        })
}

fn with_pictures(view: Signal<StageView>) -> AnyView {
    widget(sheet(
        PICTURE_SIDE,
        PICTURE_TOP,
        PICTURE_SIDE,
        SpacingStep::Xl,
    ))
    .children((
        big_picture(view),
        shots(view),
        versions(view),
        prose::text(view),
    ))
    .key("launch-pictures")
    .into_any()
}

/// 大截图，点了全屏看。
fn big_picture(view: Signal<StageView>) -> AnyView {
    let shot = computed(move || view.with(|view| view.shot.clone().flatten()));
    dynamic(shot, |shot: &Option<(String, (u32, u32))>| {
        let mut entry = ListItem::new(String::new()).accessible_name("全屏看这张截图");
        entry.style = Stack::column(0.0)
            .width(LengthSpec::Fill)
            .grow(0.0)
            .shrink(0.0)
            .surface(SemanticColorRole::Subtle)
            .radius(RadiusTier::Xl)
            .with_layout(|layout| {
                layout.aspect_ratio = Some(RATIO);
                layout.overflow_x = OverflowSpec::Hidden;
                layout.overflow_y = OverflowSpec::Hidden;
                layout.paint.content_image = shot.as_ref().map(|(url, size)| fitted(url, *size));
            })
            .node_style();
        widget(entry)
            .key("launch-picture")
            .on_cx(|_, _: &Activate, cx| {
                cx.dispatch_program_all(image_message(ImageViewMessage::EnterFull));
            })
            .into_any()
    })
    .into_any()
}

fn fitted(url: &str, (width, height): (u32, u32)) -> BackgroundImage {
    let mut image = cover_image(url.to_string());
    let ratio = width as f32 / height.max(1) as f32;
    if let BackgroundImage::Url { fit, .. } = &mut image
        && !COVERS.contains(&ratio)
    {
        *fit = BackgroundImageFit::Contain;
    }
    image
}

/// 一排小截图，正在看的描一圈边；多的收着。
fn shots(view: Signal<StageView>) -> AnyView {
    let shown = computed(move || view.with(|view| view.shots.clone()));
    let more = move || view.with(|view| view.more);
    let list = dynamic(shown, |shots: &Vec<Shot>| {
        let style = row(SpacingStep::Lg)
            .wrap(true)
            .width(LengthSpec::Fill)
            .node_style();
        widget(List::new().label("截图").style(style))
            .children(shots.iter().enumerate().map(shot).collect::<Vec<_>>())
            .into_any()
    });
    widget(
        column(SpacingStep::Xs)
            .align(AlignSpec::Start)
            .width(LengthSpec::Fill),
    )
    .visible(move || view.with(|view| !view.shots.is_empty()))
    .children((
        list,
        style::text_action(
            "launch-more",
            move || format!("还有 {} 张", more()),
            SemanticColorRole::Accent,
            move || (more() > 0).then_some(true),
            || Some(launch_message(LaunchMessage::AllPictures)),
        ),
    ))
    .into_any()
}

fn shot((at, shot): (usize, &Shot)) -> AnyView {
    let look = shot.look.clone();
    let (width, height) = SHOT;
    let key = format!("launch-shot-{}", style::key_part(&shot.path));
    let mut entry = ListItem::new(String::new()).accessible_name(picture_name(at));
    entry.style = style::fixed(Stack::column(0.0), width, height)
        .radius(RadiusTier::Lg)
        .painter(CurrentRing {
            current: shot.current,
        })
        .node_style();
    widget(entry)
        .content(thumbnail_box(
            move || look.clone(),
            width,
            height,
            RadiusTier::Lg,
            &format!("{key}-face"),
        ))
        .key(key)
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(launch_message(LaunchMessage::Show(at)));
        })
        .into_any()
}

fn in_words(view: Signal<StageView>) -> AnyView {
    widget(sheet(WORD_LEFT, WORD_TOP, WORD_RIGHT, SpacingStep::Page))
        .children((title(view), versions(view), prose::text(view)))
        .key("launch-words")
        .into_any()
}

/// 图标、名字和一句话。
fn title(view: Signal<StageView>) -> AnyView {
    let shown = computed(move || {
        view.with(|view| (view.icon.clone(), view.name.clone(), view.summary.clone()))
    });
    dynamic(
        shown,
        |(icon, name, summary): &(Option<PreviewLook>, String, String)| {
            let Some(icon) = icon.clone() else {
                return ().into_any();
            };
            let icon = thumbnail_box(
                move || icon.clone(),
                ICON,
                ICON,
                RadiusTier::Xl,
                "launch-icon",
            );
            let line = |text: &str, size: f32, weight, role| {
                let line = size * style::LINE_BODY;
                widget(style::wrapping(style::text(text, size, weight, role, line)))
            };
            let words = widget(
                column(SpacingStep::Xs)
                    .min_width(LengthSpec::Px(0.0))
                    .grow(1.0)
                    .shrink(1.0)
                    .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0))),
            )
            .children((
                line(name, NAME, TextWeight::Bold, SemanticColorRole::Text),
                (!summary.is_empty()).then(|| {
                    line(
                        summary,
                        SUMMARY,
                        TextWeight::Regular,
                        SemanticColorRole::Muted,
                    )
                }),
            ));
            widget(
                row(SpacingStep::Page)
                    .align(AlignSpec::Center)
                    .width(LengthSpec::Fill),
            )
            .children((icon, words))
            .key("launch-title")
            .into_any()
        },
    )
    .into_any()
}

/// 各个版本，点了换成看那一个；最后一句说哪个最新。
fn versions(view: Signal<StageView>) -> AnyView {
    let shown = computed(move || view.with(|view| (view.versions.clone(), view.newest.clone())));
    dynamic(shown, |(versions, newest): &(Vec<Version>, String)| {
        if versions.is_empty() {
            return ().into_any();
        }
        let list = List::new().label("版本").style(
            column(SpacingStep::Xxs)
                .width(LengthSpec::Fill)
                .node_style(),
        );
        widget(column(SpacingStep::Lg).width(LengthSpec::Fill))
            .children((
                widget(list).children(versions.iter().map(version).collect::<Vec<_>>()),
                (!newest.is_empty()).then(|| {
                    let mut line = style::wrapping(muted(newest));
                    // 别处没有这句话，读屏要读得到。
                    line.decorative = false;
                    widget(row(SpacingStep::Md).with_layout(|layout| {
                        tiers::padding(layout, &Edge::X, SpacingStep::Lg);
                    }))
                    .children((widget(line),))
                }),
            ))
            .key("launch-versions")
            .into_any()
    })
    .into_any()
}

fn muted(text: &str) -> Text {
    words(text, TextWeight::Regular, SemanticColorRole::Muted)
}

fn words(text: &str, weight: TextWeight, role: SemanticColorRole) -> Text {
    let mut node = style::text(text, 14.0, weight, role, 14.0 * style::LINE_BODY);
    node.decorative = true;
    node
}

fn version(version: &Version) -> AnyView {
    let place = |width: f32, end: bool, text: Text| {
        let mut cell = style::fixed(row(SpacingStep::Xs), width, 14.0 * style::LINE_BODY);
        if end {
            cell = cell.justify(nana_ui::runtime::JustifySpec::End);
        }
        widget(cell).children((widget(text.truncating()),))
    };
    let mut comment = muted(&version.comment).truncating();
    Arc::make_mut(&mut comment.style.layout).flex_shrink = Some(1.0);
    let middle = widget(
        row(SpacingStep::Lg)
            .align(AlignSpec::Center)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0)
            .with_layout(|layout| {
                layout.flex_basis = Some(LengthSpec::Px(0.0));
                layout.overflow_x = OverflowSpec::Hidden;
            }),
    )
    .children((
        widget(words(&version.note, TextWeight::Regular, SemanticColorRole::Text).truncating()),
        (!version.comment.is_empty()).then(|| widget(comment)),
    ));
    let name = format!("{}，{}", version.title, version.note);
    let mut entry = ListItem::new(String::new()).accessible_name(name);
    let mut look = row(SpacingStep::Xl)
        .align(AlignSpec::Center)
        .width(LengthSpec::Fill)
        .height(LengthSpec::Px(VERSION))
        .grow(0.0)
        .shrink(0.0)
        .radius(RadiusTier::Lg)
        .with_layout(|layout| tiers::padding(layout, &Edge::X, SpacingStep::Lg));
    if version.current {
        look = look.surface(SemanticColorRole::Subtle);
    }
    entry.style = look.node_style();
    let path = version.path.clone();
    let title = words(&version.title, TextWeight::Bold, SemanticColorRole::Text);
    widget(entry)
        .content(
            widget(
                row(SpacingStep::Xl)
                    .align(AlignSpec::Center)
                    .width(LengthSpec::Fill),
            )
            .children((
                place(TITLE, false, title),
                middle,
                place(SIZE, true, muted(&size(version.bytes))),
                place(DAY, true, muted(&version.day)),
            )),
        )
        .prop::<bool, fields::list_item::selected>({
            let current = version.current;
            move || current
        })
        .key(format!("launch-version-{}", style::key_part(&version.path)))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(ShellMessage::Files(FilesMessage::OpenRow(path.clone())));
        })
        .into_any()
}
