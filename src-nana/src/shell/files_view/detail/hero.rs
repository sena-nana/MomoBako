//! 详情最上面的图：选了一项时是大图，右上角叠着「打开预览」「在文件夹里显示」「更多」；
//! 选了几项时把前三张叠成一摞。

use nana_ui::icons_tabler::{ARROWS_MAXIMIZE, DOTS, EXTERNAL_LINK, FOLDER};
use nana_ui::runtime::view::{AnyView, IntoView, Signal, computed, each, widget};
use nana_ui::runtime::{
    Activate, JustifySpec, LengthSpec, PositionSpec, RadiusTier, SemanticColorRole, Stack,
};
use nana_ui_core::{ControlSize, PaintTransform, SpacingStep};

use super::super::super::ShellMessage;
use super::super::super::field_bind::ButtonTooltip;
use super::super::super::files::FilesMessage;
use super::super::super::input::InputMessage;
use super::super::cards::{PreviewLook, preview_box, round};
use super::super::{file_message, grid, style};
use crate::theme_map::tiers::Hairline;

/// 图高 190，和画板一致。
const HERO_HEIGHT: f32 = 190.0;
const HERO_ICON: f32 = 34.0;
/// 圆按钮离图边的距离。绝对定位的偏移没有主题档，照写像素。
const ACTION_INSET: f32 = 10.0;

/// 图上三个按钮各自对着谁。`None` 时那个按钮不占位。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct HeroTarget {
    /// 条目自己的路径，「更多」打开它的右键菜单。
    pub path: String,
    /// 能打开预览的文件，或者能进去的文件夹。
    pub open: Option<&'static str>,
    /// 本机上的绝对路径。
    pub reveal: Option<String>,
}

/// 单个条目的图。
pub(super) fn hero(preview: Signal<PreviewLook>, target: Signal<HeroTarget>, key: &str) -> AnyView {
    let picture = preview_box(
        move || preview.get(),
        None,
        HERO_HEIGHT,
        HERO_ICON,
        RadiusTier::Lg,
        key,
    );
    let path = move || target.with_untracked(|target| target.path.clone());
    let open = round(ARROWS_MAXIMIZE, "打开预览", ControlSize::Medium)
        .key("file-hero-open")
        .prop::<std::sync::Arc<str>, nana_ui::runtime::view::fields::icon_button::label>(
            move || target.with(|target| target.open.unwrap_or("打开预览").into()),
        )
        .prop::<std::sync::Arc<str>, ButtonTooltip>(move || {
            target.with(|target| target.open.unwrap_or("打开预览").into())
        })
        .visible(move || target.with(|target| target.open.is_some()))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(file_message(FilesMessage::OpenRow(path())))
        });
    let reveal = round(FOLDER, "在文件夹里显示", ControlSize::Medium)
        .key("file-hero-reveal")
        .visible(move || target.with(|target| target.reveal.is_some()))
        .on_cx(move |_, _: &Activate, cx| {
            if let Some(absolute_path) = target.with_untracked(|target| target.reveal.clone()) {
                cx.dispatch_program_all(ShellMessage::Input(InputMessage::RevealEntry {
                    absolute_path,
                }));
            }
        });
    let more = round(DOTS, "更多", ControlSize::Medium)
        .key("file-hero-more")
        .on_cx(move |_, _: &Activate, cx| {
            let (x, y) = grid::menu_spot();
            cx.dispatch_program_all(file_message(FilesMessage::OpenEntryMenu {
                path: path(),
                x,
                y,
            }))
        });
    let actions = Stack::row(0.0)
        .gap_step(SpacingStep::Sm)
        .with_layout(|layout| {
            layout.position = PositionSpec::Absolute;
            layout.offset_top = Some(LengthSpec::Px(ACTION_INSET));
            layout.offset_right = Some(LengthSpec::Px(ACTION_INSET));
        });
    widget(frame())
        .children((
            picture,
            widget(actions)
                .children((open, reveal, more))
                .key("file-hero-actions"),
        ))
        .key("file-detail-preview")
        .into_any()
}

/// 打开着的压缩包顶上靠右的几个图标：用别的程序打开、在文件夹里显示、更多。
pub(super) fn pack_actions(target: Signal<HeroTarget>) -> AnyView {
    let reveal = move || target.with_untracked(|target| target.reveal.clone());
    let there = move || target.with(|target| target.reveal.is_some());
    let open = round(EXTERNAL_LINK, "用别的程序打开", ControlSize::Large)
        .key("archive-open")
        .visible(there)
        .on_cx(move |_, _: &Activate, cx| {
            if let Some(absolute_path) = reveal() {
                cx.dispatch_program_all(ShellMessage::Input(InputMessage::OpenEntry {
                    has_repo: true,
                    absolute_path,
                    path: target.with_untracked(|target| target.path.clone()),
                }));
            }
        });
    let place = round(FOLDER, "在文件夹里显示", ControlSize::Large)
        .key("archive-reveal")
        .visible(there)
        .on_cx(move |_, _: &Activate, cx| {
            if let Some(absolute_path) = reveal() {
                cx.dispatch_program_all(ShellMessage::Input(InputMessage::RevealEntry {
                    absolute_path,
                }));
            }
        });
    widget(
        style::row(SpacingStep::Xs)
            .justify(JustifySpec::End)
            .width(LengthSpec::Fill),
    )
    .children((open, place))
    .key("archive-actions")
    .into_any()
}

fn frame() -> Stack {
    Stack::column(0.0)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
        .with_layout(|layout| layout.position = PositionSpec::Relative)
}

/// 一摞里最多画几张，每张多大。
pub(super) const STACKED: usize = 3;
const CARD_WIDTH: f32 = 130.0;
const CARD_HEIGHT: f32 = 160.0;
/// 这一摞最多占多宽，和右栏里的宽度一样；详情排到列表下面时也不散开。
const STACK_WIDTH: f32 = 284.0;

/// 选了几项：前三张叠成一摞，第一张在最上面，两边的稍稍转开。
pub(super) fn stack(looks: Signal<Vec<PreviewLook>>) -> AnyView {
    let cards = each(
        computed(move || {
            looks.with(|looks| {
                let total = looks.len();
                // 后画的盖住先画的，第一张最后画。
                (0..total)
                    .rev()
                    .map(move |index| (index, total))
                    .collect::<Vec<_>>()
            })
        }),
        |place: &(usize, usize)| *place,
        move |(index, total)| {
            // 第一张在中间，第二张在左，第三张在右；只有两张时左右各一张。
            let (left, turn) = match (index, total) {
                (0, 2) => (0.62, 5.0),
                (0, _) => (0.5, 0.0),
                (1, _) => (if total == 2 { 0.38 } else { 0.0 }, -5.0),
                _ => (1.0, 5.0),
            };
            let picture = preview_box(
                move || looks.with(|looks| looks.get(index).cloned().unwrap_or_default()),
                Some(CARD_WIDTH),
                CARD_HEIGHT,
                HERO_ICON,
                RadiusTier::Lg,
                &format!("stack-{index}"),
            );
            let card = Hairline::hairline(
                style::fixed(
                    Stack::column(0.0).radius(RadiusTier::Lg),
                    // 图外面再留一圈底色的细边，叠着的几张才分得开。
                    CARD_WIDTH + 2.0,
                    CARD_HEIGHT + 2.0,
                ),
                SemanticColorRole::Background,
            )
            .with_layout(move |layout| {
                layout.position = PositionSpec::Absolute;
                layout.offset_top = Some(LengthSpec::Px(if turn == 0.0 { 6.0 } else { 14.0 }));
                layout.offset_left = Some(LengthSpec::Percent(left * 100.0));
                layout.transforms.transform = Some(turned(turn, -CARD_WIDTH * left));
            });
            widget(card)
                .children((picture,))
                .key(format!("file-detail-stack-{index}"))
                .into_any()
        },
    );
    let pile = frame()
        .height(LengthSpec::Px(HERO_HEIGHT))
        .with_layout(|layout| layout.max_width = Some(LengthSpec::Px(STACK_WIDTH)));
    widget(pile)
        .children((cards,))
        .key("file-detail-stack")
        .into_any()
}

/// 绕自己的中心转 `degrees` 度，再横移 `shift` 像素。
fn turned(degrees: f32, shift: f32) -> PaintTransform {
    let (sin, cos) = degrees.to_radians().sin_cos();
    PaintTransform {
        a: cos,
        b: sin,
        c: -sin,
        d: cos,
        e: shift,
        ..PaintTransform::IDENTITY
    }
}
