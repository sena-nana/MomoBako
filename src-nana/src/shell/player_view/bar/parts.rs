//! 播放条的零件：图片、视频的设置行，当前队列（`Popover`），以及媒体行、队列行共用的封面和文字。
//!
//! 队列封面和播放条自己的封面都只认条目上的 `thumbnailPath`：读得到本地图片就按 cover 画进方块，否则仍写类型字。

use std::sync::Arc;

use nana_ui::runtime::view::{
    AnyView, FieldWrite, IntoView, Item, Store, StoreList, StorePath, computed, dynamic, fields,
    segmented_option, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, JustifySpec, LengthSpec, List, ListItem, NodeStyle, Popover,
    PopoverAlignment, PopoverToggled, RadiusTier, RangeField, RangeInput, RovingFocusGroup,
    ScrollAxes, ScrollView, SegmentedControl, SegmentedOptionChosen, SemanticColorRole, Stack,
    Text, TextHorizontalAlignment,
};
use nana_ui_core::{
    ControlSize, FlexWrap, PopoverPlacement, SemanticColorMix, SpacingStep, TextWeight, TypeRole,
};

use super::super::super::ShellMessage;
use super::super::super::admin::style::{LINE, lined, typeset};
use super::super::super::field_bind::StyleField;
use super::super::super::player::{PlayerMessage, QueueItem};
use super::super::super::sidebar_view::parts::PopoverOpen;
use super::super::cover::{cover_image, local_cover_url};
use super::{BarSignals, SettingsKind, display_title};
use crate::theme_map::tiers::{self, DISABLED_OPACITY};

/// 队列面板宽。
const QUEUE_WIDTH: f32 = 360.0;
/// 队列条目滚动区的上限高度。
const QUEUE_LIST_MAX_HEIGHT: f32 = 260.0;

/// 单行文字：给定字号档、字重档、颜色和行高倍数（按字号档），超长省略。
pub(in crate::shell::player_view) fn line(
    label: impl Into<String>,
    size: TypeRole,
    weight: TextWeight,
    role: SemanticColorRole,
    ratio: f32,
) -> Text {
    let mut text = lined(
        typeset(Text::new(label.into()).color(role), size, weight),
        size,
        ratio,
    )
    .truncating();
    let layout = std::sync::Arc::make_mut(&mut text.style.layout);
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.width = Some(LengthSpec::Fill);
    text
}

/// 停用时整行的淡化：（盖在哪种底色上，不透明度）。
pub(in crate::shell::player_view) type Dim = Option<(SemanticColorRole, f32)>;

/// 停用的行按主题停用档在 `base` 上淡化，可用时不淡。
pub(super) fn dim_on(base: SemanticColorRole, disabled: bool) -> Dim {
    disabled.then_some((base, DISABLED_OPACITY))
}

/// 一行字的颜色：`role` 按 `dim` 淡化。混色在 sRGB 里和底色直接混，和浏览器的合成一致。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TextLook {
    pub role: SemanticColorRole,
    pub dim: Dim,
}

impl TextLook {
    fn mix(&self) -> Option<SemanticColorMix> {
        self.dim
            .map(|(base, ratio)| SemanticColorMix::new(self.role, base, ratio))
    }
}

/// 把 [`TextLook`] 写到文字上。
pub(super) struct TextLookWrite;

impl FieldWrite<Text, TextLook> for TextLookWrite {
    const FIELD: &'static str = "Text.style.foreground+interaction.base.foreground_mix";

    fn write(target: &mut Text, look: TextLook) {
        target.style.set_foreground(Some(look.role));
        target.style.interaction.base.foreground_mix = look.mix();
    }

    fn differs(target: &Text, look: &TextLook) -> bool {
        target.style.foreground_role() != Some(look.role)
            || target.style.interaction.base.foreground_mix != look.mix()
    }
}

/// 封面方块：条目的路径指向可读本地图片时按 `object-fit: cover` 铺满，否则居中写类型字。
///
/// 路径变了才重新读图。方块不接收点击，点下去是所在的那一行。有图时整格按 `dim` 淡一次，写字时字和底色各自淡化。
pub(in crate::shell::player_view) fn cover(
    size: f32,
    key: String,
    place: &'static str,
    path: impl Fn() -> Option<String> + 'static,
    label: impl Fn() -> &'static str + Copy + Send + 'static,
    dim: impl Fn() -> Dim + Copy + Send + 'static,
) -> AnyView {
    let path = computed(path);
    let url = computed(move || path.with(|path| local_cover_url(path.as_deref(), place)));
    let mut text = lined(
        Text::new("")
            .color(SemanticColorRole::Muted)
            .role(TypeRole::Hint)
            .weight(TextWeight::Bold),
        TypeRole::Hint,
        LINE,
    );
    text.style.text_horizontal_alignment = TextHorizontalAlignment::Center;
    let word = widget(text)
        .prop::<String, fields::text::value>(move || {
            if url.with(Option::is_some) {
                String::new()
            } else {
                label().to_string()
            }
        })
        .prop::<TextLook, TextLookWrite>(move || TextLook {
            role: SemanticColorRole::Muted,
            dim: dim(),
        });
    widget(Stack::column(0.0))
        .prop::<NodeStyle, StyleField>(move || cover_style(size, url.get(), dim()))
        .children((word,))
        .key(key)
        .into_any()
}

/// 封面方块的样式：bg 底、lg 圆角、多出来的裁掉，字居中。
fn cover_style(size: f32, url: Option<String>, dim: Dim) -> NodeStyle {
    let side = LengthSpec::Px(size);
    let frame = Stack::column(0.0)
        .align(AlignSpec::Center)
        .justify(JustifySpec::Center)
        .width(side)
        .height(side)
        .min_width(side)
        .min_height(side)
        .grow(0.0)
        .shrink(0.0)
        .radius(RadiusTier::Lg)
        .surface(SemanticColorRole::Background)
        .with_layout(|layout| {
            layout.overflow_x = nana_ui_core::OverflowSpec::Hidden;
            layout.overflow_y = nana_ui_core::OverflowSpec::Hidden;
            layout.pointer_events = Some(nana_ui_core::PointerEventsSpec::None);
        });
    match (url, dim) {
        (Some(url), dim) => frame
            .with_layout(|layout| {
                layout.paint.content_image = Some(cover_image(url));
                layout.opacity = dim.map(|(_, ratio)| ratio);
            })
            .node_style(),
        (None, Some((base, ratio))) => frame.node_style().surface_mix(SemanticColorMix::new(
            SemanticColorRole::Background,
            base,
            ratio,
        )),
        (None, None) => frame.node_style(),
    }
}

/// 图片、视频的设置行，放在传输条的第二行：图片多一条停留时长（NanaUI 的 `RangeField`，读数写「N 秒」），
/// 两类都有适应 / 填充（`SegmentedControl`）。宽窗靠右，窄窗两端对齐并可折行。
pub(super) fn settings_row(signals: BarSignals, kind: SettingsKind) -> AnyView {
    let BarSignals { view, narrow, .. } = signals;
    let mut children: Vec<AnyView> = Vec::new();
    if kind == SettingsKind::Image {
        let seconds = move || f64::from(view.with(|view| view.image_seconds.clamp(2, 30)));
        let mut duration = RangeField::new(seconds(), 2.0, 30.0, 1.0)
            .label("停留")
            .unit("秒")
            .size(ControlSize::Small);
        let layout = Arc::make_mut(&mut duration.style.layout);
        layout.width = Some(LengthSpec::Px(240.0));
        layout.min_width = Some(LengthSpec::Px(160.0));
        layout.flex_shrink = Some(1.0);
        // 拖动中每一格都写入。只听 `RangeInput`。
        // 松手的 `RangeChanged` 是同一格的提交，再听一次会把这次拖动写两遍。
        children.push(
            widget(duration)
                .prop::<f64, fields::slider::value>(seconds)
                .key("player-duration")
                .on_cx(|_, event: &RangeInput, cx| {
                    let seconds = event.value.round().clamp(2.0, 30.0) as u32;
                    cx.dispatch_program_all(player_message(PlayerMessage::SetImageDuration(
                        seconds * 1000,
                    )));
                })
                .into_any(),
        );
    }
    children.push(fit_switch(signals));
    widget(
        Stack::bar(0.0)
            .gap_step(SpacingStep::Xl)
            .align(AlignSpec::Center),
    )
    .prop::<bool, SettingsFold>(move || narrow.get())
    .children(children)
    .key("player-settings")
    .into_any()
}

/// 设置行的排法：窄窗两端对齐并可折行，宽窗靠右。
struct SettingsFold;

impl SettingsFold {
    fn of(narrow: bool) -> (JustifySpec, FlexWrap) {
        if narrow {
            (JustifySpec::SpaceBetween, FlexWrap::Wrap)
        } else {
            (JustifySpec::End, FlexWrap::NoWrap)
        }
    }
}

impl FieldWrite<Stack, bool> for SettingsFold {
    const FIELD: &'static str = "Stack.style.layout.justify_content+flex_wrap";

    fn write(target: &mut Stack, narrow: bool) {
        let (justify, wrap) = Self::of(narrow);
        *target = target.clone().with_layout(|layout| {
            layout.justify_content = justify;
            layout.flex_wrap = wrap;
        });
    }

    fn differs(target: &Stack, narrow: &bool) -> bool {
        let style = target.node_style();
        (style.layout.justify_content, style.layout.flex_wrap) != Self::of(*narrow)
    }
}

/// 适应 / 填充两档：NanaUI 的 `SegmentedControl`，选中哪档由 ViewModel 的设置决定。
fn fit_switch(signals: BarSignals) -> AnyView {
    let option = |label: &'static str, cover: bool, key: &'static str| {
        segmented_option(label)
            .selected(move || signals.view.with(|view| view.cover == cover))
            .key(key)
            .on_cx(move |_, _: &SegmentedOptionChosen, cx| {
                cx.dispatch_program_all(player_message(PlayerMessage::SetObjectFit { cover }));
            })
    };
    widget(
        SegmentedControl::new()
            .label("画面适配")
            .size(ControlSize::Small),
    )
    .children((
        option("适应", false, "player-fit-contain"),
        option("填充", true, "player-fit-cover"),
    ))
    .key("player-fit")
    .into_any()
}

/// 当前队列里的一项。编号是身份，其余字段原地改。
#[derive(Clone, Debug, PartialEq, nana_ui::runtime::view::Store)]
pub(crate) struct QueueRow {
    pub item_id: String,
    pub title: String,
    /// 路径；不可播放时写原因。
    pub detail: String,
    pub ready: bool,
    pub thumbnail_path: Option<String>,
}

impl From<&QueueItem> for QueueRow {
    fn from(item: &QueueItem) -> Self {
        let ready = item.status == "ready";
        Self {
            item_id: item.id.clone(),
            title: display_title(&item.filename, &item.extension),
            detail: if ready {
                item.path.clone()
            } else {
                item.status_reason
                    .clone()
                    .unwrap_or_else(|| item.status.clone())
            },
            ready,
            thumbnail_path: item.thumbnail_path.clone(),
        }
    }
}

/// 队列条目的键：编号。
pub(super) fn queue_key(row: &QueueRow) -> String {
    row.item_id.clone()
}

/// Store 里的一个队列条目。
type QueueEntry = Item<Store<Vec<QueueRow>>, String, QueueRow>;

/// 当前队列：NanaUI 的 `Popover`，触发器是传输按钮里的列表图标，面板在它上方靠右展开。
///
/// 开合写回 ViewModel（`QueueToggled`），面板里的行只在 ViewModel 记着开着时建；换仓库或播放集时按
/// `queue_key` 重建，列表回到顶部。每一项是封面加两行字，当前项是选中的行；不可播放的项停用、变淡。
/// 封面看条目自己的 `thumbnailPath`，类型字仍是当前播放器的类别。
pub(super) fn queue_popover(signals: BarSignals) -> AnyView {
    let view = signals.view;
    let popover = Popover::new()
        .trigger_icon(super::icons::LIST_MUSIC, "当前队列")
        .bare_trigger(true)
        .placement(PopoverPlacement::Top)
        .alignment(PopoverAlignment::End)
        .width(QUEUE_WIDTH);
    let opened =
        computed(move || view.with(|view| view.queue_open.then(|| view.queue_key.clone())));
    let body = dynamic(opened, move |key: &Option<String>| match key {
        Some(key) => queue_body(signals, key.clone()),
        None => ().into_any(),
    });
    widget(popover)
        .prop::<bool, PopoverOpen>(move || view.with(|view| view.queue_open))
        .children((body,))
        .key("player-queue")
        .on_cx(|_, toggled: &PopoverToggled, cx| {
            cx.dispatch_program_all(player_message(PlayerMessage::QueueToggled(toggled.open)))
        })
        .into_any()
}

/// 队列面板里的内容：「当前队列」和项数，下面是纵向滚动的条目。
fn queue_body(signals: BarSignals, scroll_key: String) -> AnyView {
    let queue = signals.queue;
    let head = widget(
        Stack::bar(0.0)
            .gap_step(SpacingStep::Lg)
            .justify(JustifySpec::SpaceBetween)
            .align(AlignSpec::Center),
    )
    .children((
        widget(lined(
            Text::new("当前队列")
                .color(SemanticColorRole::Text)
                .role(TypeRole::Body)
                .weight(TextWeight::Bold),
            TypeRole::Body,
            LINE,
        ))
        .key("player-queue-title"),
        widget(lined(
            Text::new("")
                .color(SemanticColorRole::Muted)
                .role(TypeRole::Meta),
            TypeRole::Meta,
            LINE,
        ))
        .prop::<String, fields::text::value>(move || {
            format!("{} 项", signals.view.with(|view| view.queue_len))
        })
        .key("player-queue-count"),
    ));
    let rows = widget(
        List::new()
            .label("队列条目")
            .style(Stack::column(0.0).gap_step(SpacingStep::Xs).node_style()),
    )
    .roving_focus(RovingFocusGroup::vertical());
    let rows = queue
        .keyed(queue_key)
        .each(move |item| queue_row(item, signals))
        .container(rows);
    let list = widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.width = Some(LengthSpec::Fill);
        layout.max_height = Some(LengthSpec::Px(QUEUE_LIST_MAX_HEIGHT));
        layout.flex_grow = Some(0.0);
        layout.flex_shrink = Some(1.0);
    }))
    .children((rows,))
    .key(scroll_key);
    widget(
        Stack::column(0.0)
            .gap_step(SpacingStep::Md)
            .width(LengthSpec::Fill),
    )
    .children((head, list))
    .key("player-queue-popover")
    .into_any()
}

/// 队列里的一项：NanaUI 的 `ListItem`，行首 40px 封面，内容是文件名和路径（不可播放时写原因）。
/// 当前项是选中的行、标题用 accent；不可播放的项停用，字和封面按主题停用档在面板底色上淡化。
fn queue_row(item: QueueEntry, signals: BarSignals) -> AnyView {
    let view = signals.view;
    let row = item.get_untracked();
    let id = row.item_id;
    let current_id = id.clone();
    let active =
        computed(move || view.with(|view| view.current_id.as_deref() == Some(current_id.as_str())));
    let ready = move || item.try_with(|row| row.ready).unwrap_or(false);
    let title = move || item.try_with(|row| row.title.clone()).unwrap_or_default();
    let detail = move || item.try_with(|row| row.detail.clone()).unwrap_or_default();
    let dim = move || dim_on(SemanticColorRole::Surface, !ready());
    let meta = widget(
        Stack::column(0.0)
            .gap_step(SpacingStep::Xxs)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0)
            .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0))),
    )
    .children((
        widget(line(
            "",
            TypeRole::Section,
            TextWeight::Bold,
            SemanticColorRole::Text,
            LINE,
        ))
        .prop::<String, fields::text::value>(title)
        .prop::<TextLook, TextLookWrite>(move || TextLook {
            role: if active.get() {
                SemanticColorRole::Accent
            } else {
                SemanticColorRole::Text
            },
            dim: dim(),
        }),
        widget(line(
            "",
            TypeRole::Meta,
            TextWeight::Medium,
            SemanticColorRole::Muted,
            LINE,
        ))
        .prop::<String, fields::text::value>(detail)
        .prop::<TextLook, TextLookWrite>(move || TextLook {
            role: SemanticColorRole::Muted,
            dim: dim(),
        }),
    ));
    let mut entry = ListItem::new("")
        .auto_height(true)
        .gap(tiers::space_px(SpacingStep::Lg));
    let layout = Arc::make_mut(&mut entry.style.layout);
    tiers::gap(layout, SpacingStep::Lg);
    layout.width = Some(LengthSpec::Fill);
    layout.min_width = Some(LengthSpec::Px(0.0));
    let part = super::super::key_part(&id);
    let mark = cover(
        40.0,
        format!("player-queue-cover-{part}"),
        "播放条队列缩略图",
        move || item.try_with(|row| row.thumbnail_path.clone()).flatten(),
        move || view.with(|view| view.media_label()),
        dim,
    );
    widget(entry)
        .prop::<String, fields::list_item::label>(title)
        .prop::<bool, fields::list_item::selected>(move || active.get())
        .prop::<bool, fields::list_item::disabled>(move || !ready())
        .leading(mark)
        .content(meta)
        .key(format!("player-queue-{part}"))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(player_message(PlayerMessage::PlayItem {
                item_id: id.clone(),
            }));
        })
        .into_any()
}

fn player_message(message: PlayerMessage) -> ShellMessage {
    ShellMessage::Player(message)
}
