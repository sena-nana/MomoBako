//! 全屏看图：图片铺满整个窗口，四周浮着标题、「退出全屏」、左右箭头、缩放和前后素材。
//!
//! 底色和浮条不跟主题走，深浅主题都是同一套深色，免得浅色浮条干扰看图；这一片里的控件从
//! [`dark_colors`] 取色。指针停两秒浮条隐去，动一下就回来。

use nana_ui::icons_tabler::MINIMIZE;
use nana_ui::runtime::view::fields;
use nana_ui::runtime::view::{
    AnyView, IntoView, NodeRef, Signal, dynamic, node_ref, signal, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, AppContext, LengthSpec, NodeStyle, RadiusTier, SemanticColorRole, Stack,
};
use nana_ui_core::{
    ColorOverrides, ControlSize, OverflowSpec, PaintColor, PositionSpec, SemanticColor,
    SpacingStep, TextWeight,
};

use super::{ImageViewMessage, Showing, image_message};
use crate::shell::ShellViewModel;
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::style::{self as files_style, ButtonLook, Height};
use crate::shell::inspect_view::image_stage::{
    ImageSignals, edges, neighbors, position, stage, zoom_controls,
};
use crate::shell::inspect_view::{PreviewSnapshot, picture, preview_name};
use crate::shell::motion::{full_controls, full_narrow};
use crate::shell::view_part_overlay::session::{OverlaySession, register};
use crate::theme_map::tiers::{self, Edge};

/// 整个窗口的底色。
pub(in crate::shell) const BACKDROP: SemanticColor = SemanticColor::rgb8(0x17, 0x18, 0x1b);
/// 浮条的底色，不透明，压在什么图上都看得清。
const PILL: SemanticColor = SemanticColor::rgb8(0x2b, 0x2d, 0x33);
/// 上面两条浮条的高度。
const PILL_HEIGHT: f32 = 44.0;

/// 这一片里控件用的颜色。
pub(in crate::shell) fn dark_colors() -> ColorOverrides {
    use SemanticColorRole as Role;
    let color = SemanticColor::rgb8;
    let hover = color(0x3a, 0x3d, 0x45);
    let chosen = color(0x45, 0x49, 0x52);
    let text = color(0xe8, 0xea, 0xee);
    let line = color(0x5a, 0x5f, 0x69);
    [
        (Role::Background, PILL),
        (Role::Surface, PILL),
        (Role::Subtle, hover),
        (Role::Hover, hover),
        (Role::Active, chosen),
        (Role::Selected, chosen),
        (Role::Border, line),
        (Role::BorderSoft, line),
        (Role::Text, text),
        (Role::Muted, color(0xa9, 0xaf, 0xba)),
        (Role::Faint, color(0x7d, 0x83, 0x8e)),
        (Role::Accent, color(0x7d, 0xb4, 0xee)),
        (Role::AccentSoft, chosen),
        (Role::AccentSoftHover, line),
        (Role::AccentOnSoft, text),
        (Role::FocusSurface, chosen),
        (Role::FocusText, text),
    ]
    .into_iter()
    .fold(ColorOverrides::new(), |set, (role, color)| {
        set.with(role, color)
    })
}

/// 浮层块的内容。
pub(crate) fn image_full(model: &ShellViewModel) -> Option<AnyView> {
    if !model.image_view.is_full() {
        return None;
    }
    match model.image_view.showing() {
        Showing::Video => return Some(crate::shell::watch_page::video_full(model)),
        Showing::Book => return Some(crate::shell::read_page::book_full(model)),
        Showing::Font => return Some(crate::shell::font_page::font_full(model)),
        Showing::Model => return Some(crate::shell::model_page::model_full(model)),
        Showing::Picture => {}
    }
    let signals = FullSignals {
        image: ImageSignals::new(model, true),
        content: signal(PreviewSnapshot::project(model, None)),
        name: signal(preview_name(model)),
        shown: signal(model.image_view.controls_shown()),
    };
    let exit = node_ref();
    register(FullSession {
        signals,
        exit,
        focused: false,
    });
    let live = FullSignals {
        image: signals.image.live(),
        ..signals
    };
    Some(full_view(live, exit))
}

#[derive(Clone, Copy)]
struct FullSignals {
    image: ImageSignals,
    content: Signal<PreviewSnapshot>,
    name: Signal<String>,
    /// 浮条露着。
    shown: Signal<bool>,
}

struct FullSession {
    signals: FullSignals,
    /// 「退出全屏」，打开时拿焦点。
    exit: NodeRef,
    focused: bool,
}

impl OverlaySession for FullSession {
    fn write(&mut self, model: &ShellViewModel) {
        // 退出全屏时预览页接着用，这里停在最后一张，等浮层块换下。
        if !model.image_view.is_full() {
            return;
        }
        let signals = self.signals;
        signals.image.write(model, true);
        let snapshot = signals
            .content
            .with_untracked(|previous| PreviewSnapshot::project(model, Some(previous)));
        signals.content.try_set_if_changed(snapshot);
        signals.name.try_set_if_changed(preview_name(model));
        signals
            .shown
            .try_set_if_changed(model.image_view.controls_shown());
    }

    fn show(&mut self, context: &mut AppContext) {
        self.focused = self.focused || grab_focus(self.exit, context);
    }
}

/// 全屏打开时焦点放到 `target`。还没挂好时返回假，下一帧再试。
pub(in crate::shell) fn grab_focus(target: NodeRef, context: &mut AppContext) -> bool {
    let place = target
        .get_untracked()
        .and_then(|node| Some((context.world().document_of(node)?, node)));
    let Some((document, node)) = place else {
        eprintln!("Nana 全屏还没有挂好，等下一帧再拿焦点");
        return false;
    };
    if let Err(error) = context.focus_node_in_place(document, node) {
        eprintln!("Nana 全屏拿不到焦点：{error}");
    }
    true
}

fn full_view(signals: FullSignals, exit: NodeRef) -> AnyView {
    let canvas = dynamic(signals.content, move |snapshot: &PreviewSnapshot| {
        // 换下一张时，读出来以前先空着。
        match picture(&snapshot.content) {
            Some(picture) => stage(signals.image, true, picture),
            None => ().into_any(),
        }
    })
    .css(crate::shell::files_view::bind::fill_container());
    let shown = signals.shown;
    let (previous, next) = edges(signals.image);
    let controls = widget(cover())
        .visible(shown)
        .children((
            title_pill(signals.name, Some(position(signals.image.strip))),
            exit_pill(exit),
            previous,
            next,
            tools(signals.image),
        ))
        .key("image-full-controls");
    widget(
        Stack::fill_column(0.0)
            .hittable()
            .width(LengthSpec::Fill)
            .with_layout(|layout| {
                layout.position = PositionSpec::Relative;
                layout.overflow_x = OverflowSpec::Hidden;
                layout.overflow_y = OverflowSpec::Hidden;
                layout.paint_colors.background = Some(PaintColor::srgb(BACKDROP.as_rgba_array()));
            }),
    )
    .theme_colors(dark_colors())
    .children((canvas, controls))
    .key("image-full")
    .into_any()
}

/// 铺满窗口、自己不挡指针的一层，浮条放在里面。
pub(in crate::shell) fn cover() -> Stack {
    Stack::column(0.0).with_layout(|layout| {
        layout.position = PositionSpec::Absolute;
        layout.offset_left = Some(LengthSpec::Px(0.0));
        layout.offset_top = Some(LengthSpec::Px(0.0));
        layout.width = Some(LengthSpec::Percent(100.0));
        layout.height = Some(LengthSpec::Percent(100.0));
    })
}

/// 一条浮条，贴着窗口的 `edges` 两边。
fn pill(edges: &'static [Edge]) -> Stack {
    Stack::row(0.0)
        .hittable()
        .surface(SemanticColorRole::Surface)
        .radius(RadiusTier::Lg)
        .align(AlignSpec::Center)
        .with_layout(|layout| {
            layout.position = PositionSpec::Absolute;
            tiers::offset(layout, edges, SpacingStep::PageTight);
        })
}

/// 左上角：标题，`after` 接在后面（看图时是第几项）。
pub(in crate::shell) fn title_pill(name: Signal<String>, after: Option<AnyView>) -> AnyView {
    let title = files_style::text(
        name.get_untracked(),
        14.0,
        TextWeight::Bold,
        SemanticColorRole::Text,
        14.0 * files_style::LINE_BODY,
    )
    .truncating();
    widget(
        pill(&[Edge::Left, Edge::Top])
            .gap_theme(SpacingStep::Lg)
            .height(LengthSpec::Px(PILL_HEIGHT))
            .with_layout(|layout| {
                layout.max_width = Some(LengthSpec::Percent(50.0));
                tiers::padding(layout, &Edge::X, SpacingStep::Xxl);
            }),
    )
    .children((
        widget(title).prop::<String, fields::text::value>(name),
        after,
    ))
    .key("image-full-title")
    .into_any()
}

/// 右上角：退出全屏。
pub(in crate::shell) fn exit_pill(exit: NodeRef) -> AnyView {
    let button = files_style::styled_button(
        "退出全屏",
        Some(MINIMIZE),
        ButtonLook {
            height: Height::Control(ControlSize::Medium),
            ..ButtonLook::TOOLBAR
        },
    );
    let button =
        widget(button)
            .node_ref(exit)
            .key("image-full-exit")
            .on_cx(|_, _: &Activate, cx| {
                cx.dispatch_program_all(image_message(ImageViewMessage::LeaveFull));
            });
    widget(
        pill(&[Edge::Right, Edge::Top])
            .height(LengthSpec::Px(PILL_HEIGHT))
            .with_layout(|layout| tiers::padding(layout, &Edge::X, SpacingStep::Sm)),
    )
    .children((button,))
    .into_any()
}

/// 底部中间：动图的播放和缩放一行，下面前后素材。
fn tools(image: ImageSignals) -> AnyView {
    let narrow = move || {
        image
            .look
            .with(|look| full_narrow(image.motion.with(Option::is_some), look))
    };
    let line = widget(
        Stack::row(0.0)
            .align(AlignSpec::Center)
            .grow(0.0)
            .shrink(0.0),
    )
    .children((
        full_controls(image.motion, image.look),
        zoom_controls(image.look, narrow),
    ));
    let bar = widget(
        Stack::column(0.0)
            .hittable()
            .gap_theme(SpacingStep::Md)
            .align(AlignSpec::Center)
            .surface(SemanticColorRole::Surface)
            .radius(RadiusTier::Lg)
            .width(LengthSpec::Shrink)
            .grow(0.0)
            .shrink(1.0)
            .min_width(LengthSpec::Px(0.0))
            .with_layout(|layout| {
                tiers::padding(layout, &Edge::X, SpacingStep::Xxl);
                tiers::padding(layout, &[Edge::Top], SpacingStep::Md);
                tiers::padding(layout, &[Edge::Bottom], SpacingStep::Xl);
                layout.overflow_x = OverflowSpec::Hidden;
            }),
    )
    .children((
        line,
        widget(Stack::row(0.0).with_layout(|layout| {
            // 当前那一格的描边在格子外面，四周给它留出来。
            tiers::padding(layout, &Edge::ALL, SpacingStep::Xs);
        }))
        .visible(move || {
            image
                .strip
                .with(|strip| strip.previous.is_some() || strip.next.is_some())
        })
        .children((neighbors(image.strip),)),
    ))
    .key("image-full-tools");
    let row = move || -> NodeStyle {
        Stack::row(0.0)
            .justify(nana_ui::runtime::JustifySpec::Center)
            .with_layout(|layout| {
                layout.position = PositionSpec::Absolute;
                layout.offset_left = Some(LengthSpec::Px(0.0));
                layout.width = Some(LengthSpec::Percent(100.0));
                tiers::offset(layout, &[Edge::Bottom], SpacingStep::PageTight);
            })
            .node_style()
    };
    widget(Stack::row(0.0).style(row()))
        .prop::<NodeStyle, StyleField>(row)
        .children((bar,))
        .into_any()
}
