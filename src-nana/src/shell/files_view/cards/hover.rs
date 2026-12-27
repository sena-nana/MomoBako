//! 叠在卡片图上的东西：平时只有视频的时长、「动图」和音频的播放按钮；指针移到卡片上时动图开始放，
//! 把图压暗，露出评分、「加标签」和「更多」，不用先选中再去右边找。
//!
//! 悬停的一层等指针移上来才建，几千张卡片平时不多出节点。键盘不走这一层：选中以后右边的详情里有同样的操作，
//! 菜单键打开右键菜单。

use nana_ui::icons_tabler::{DOTS, FILE_MUSIC, PLAYER_PLAY, TAG, VIDEO};
use nana_ui::runtime::view::{
    AnyView, El, IntoView, Signal, StorePath, fields, untrack, when, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, BoxPaint, Gradient, IconButton, JustifySpec, LengthSpec, PaintColor,
    PaintContext, Painter, PositionSpec, RadiusTier, SemanticColorRole, Stack,
};
use nana_ui_core::{ControlSize, Icon, PointerEventsSpec, SpacingStep, SquareSize, TextWeight};

use super::super::super::files::{BatchMessage, FileRow, FilesMessage};
use super::super::super::inspect::support::map_rating;
use super::super::super::inspect_metadata_view::{StarLook, stars};
use super::super::super::motion::{self, Formats, MotionMessage};
use super::super::{file_message, grid, style};
use super::{CardCell, CardFace, CardItem, CardView, GroupFace, view_key};
use crate::shell::ShellMessage;
use crate::shell::sidebar_view::parts::icon_button_style;
use crate::theme_map::tiers::{self, Square};

/// 叠着的东西离图边多远。绝对定位的偏移没有主题档，照写像素。
const INSET: f32 = 7.0;
/// 图窄到放不下一排星、两个圆钮时，圆钮挪到右上角。
const ONE_ROW: f32 = 160.0;
/// 连一排星都放不下的窄图不画星。
const STARS_ROOM: f32 = 96.0;
/// 图最上面压暗多少，最下面压暗多少。
const SHADE_TOP: f32 = 0.18;
const SHADE_BOTTOM: f32 = 0.55;

/// 卡片上能做什么。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::shell::files_view) struct CardTools {
    /// 能不能打分和加标签：资源库里单个的本地文件。
    pub editable: bool,
    pub rating: i64,
    /// 视频和音频的时长，动图写「动图」，没有时为空。
    pub length: String,
    /// 指针移上去试着放动图。
    pub moving: bool,
    /// 在回收站里，只剩「更多」。
    pub trash: bool,
    /// 刚收进来的。
    pub fresh: bool,
}

impl CardFace {
    /// 带上卡片上能做的事。`grouped` 时评分和标签归整组，在详情里改。
    pub(in crate::shell::files_view) fn with_tools(
        mut self,
        row: &FileRow,
        grouped: bool,
        trash: bool,
        formats: &Formats,
        fresh: bool,
    ) -> Self {
        self.tools = CardTools {
            editable: row.kind == "file"
                && !row.is_virtual
                && row.asset_id.is_some()
                && !grouped
                && !trash,
            rating: map_rating(&row.metadata).unwrap_or(0),
            length: if grouped {
                String::new()
            } else {
                GroupFace::length(row)
            },
            moving: !grouped && !trash && formats.plays(row),
            trash,
            fresh,
        };
        self
    }

    fn plays(&self) -> bool {
        !self.tools.trash && self.type_icon.as_ptr() == FILE_MUSIC.as_ptr()
    }
}

/// 指针在不在这张卡片上。
pub(super) type Hover = Signal<bool>;

/// 图和叠在上面的几样。`hover` 是指针在不在这张卡片上。
pub(super) fn dressed(
    picture: AnyView,
    cell: &CardCell,
    item: CardItem,
    current: &CardView,
    hover: Hover,
) -> AnyView {
    let geometry = cell.geometry;
    let layers = layers(cell, item, current, hover);
    widget(style::fixed(
        Stack::column(0.0).with_layout(|layout| layout.position = PositionSpec::Relative),
        geometry.preview_width,
        geometry.preview_height,
    ))
    .children((picture, layers))
    .into_any()
}

/// 叠在图上的几样，放进以图为界的定位容器里。
pub(super) fn layers(
    cell: &CardCell,
    item: CardItem,
    current: &CardView,
    hover: Hover,
) -> Vec<AnyView> {
    let width = cell.geometry.preview_width;
    let plays = current.face.plays();
    let mut layers = Vec::new();
    if current.face.tools.moving {
        layers.extend(motion_layers(cell, item, RadiusTier::Md, hover));
    } else if current.face.type_icon.as_ptr() == VIDEO.as_ptr() {
        layers.push(length_chip(cell, item, hover));
    }
    let tools = {
        let cell = cell.clone();
        let directory = &*cell.kind == "directory";
        when(
            move || hover.get(),
            move || tools(&cell, item, width, directory, plays),
        )
        .into_any()
    };
    layers.push(tools);
    layers.push(fresh_chip(item, hover));
    if plays {
        layers.push(play_button(cell));
    }
    layers
}

/// 指针停在动图上时盖住封面的那一层，和平时右下角的「动图」。
pub(super) fn motion_layers(
    cell: &CardCell,
    item: CardItem,
    radius: RadiusTier,
    hover: Hover,
) -> [AnyView; 2] {
    let aspect = move || {
        item.try_with(|card| card.face.preview.aspect)
            .unwrap_or_default()
    };
    let size = (cell.geometry.preview_width, cell.geometry.preview_height);
    let picture = motion::card_layer(cell.path.clone(), size, radius, aspect, hover);
    [picture, length_chip(cell, item, hover)]
}

/// 指针移到或离开卡片时告诉动图。卡片上没有会动的那一层（列表、横条）时移上去不说，免得白解。
pub(super) fn hover_motion(path: &str, item: CardItem, on: bool) -> Option<ShellMessage> {
    let moving = untrack(|| item.try_with(|card| card.face.tools.moving)).unwrap_or(false);
    moving.then(|| {
        motion::motion_message(MotionMessage::Hover {
            path: path.to_string(),
            on,
        })
    })
}

/// 左上角的「刚收进来」，悬停时让给别的。
fn fresh_chip(item: CardItem, hover: Hover) -> AnyView {
    let fresh = move || {
        !hover.get()
            && item
                .try_with(|card| card.face.tools.fresh)
                .unwrap_or_default()
    };
    when(fresh, || {
        let chip = tiers::pad_xy(Stack::row(0.0), SpacingStep::Sm, SpacingStep::Xxs)
            .radius(RadiusTier::Full)
            .with_layout(|layout| {
                layout.paint_colors.background = Some(crate::theme_map::MEDIA_CHIP);
                layout.pointer_events = Some(PointerEventsSpec::None);
            });
        let text = style::text(
            "刚收进来",
            12.0,
            TextWeight::Medium,
            SemanticColorRole::OnMedia,
            12.0 * style::LINE_BODY,
        );
        widget(corner(chip, true, false)).children((widget(text.nowrap(true)),))
    })
    .into_any()
}

/// 视频的时长或者「动图」，悬停时让给圆钮。
fn length_chip(cell: &CardCell, item: CardItem, hover: Hover) -> AnyView {
    let length = move || {
        item.try_with(|card| card.face.tools.length.clone())
            .unwrap_or_default()
    };
    let chip = tiers::pad_xy(Stack::row(0.0), SpacingStep::Sm, SpacingStep::Xxs)
        .radius(RadiusTier::Md)
        .with_layout(|layout| {
            layout.paint_colors.background = Some(crate::theme_map::MEDIA_CHIP);
            layout.pointer_events = Some(PointerEventsSpec::None);
        });
    let text = style::text(
        untrack(length),
        11.0,
        TextWeight::Medium,
        SemanticColorRole::OnMedia,
        11.0 * style::LINE_BODY,
    )
    .nowrap(true);
    widget(corner(chip, false, true))
        .visible(move || !hover.get() && !length().is_empty())
        .children((widget(text)
            .prop::<String, fields::text::value>(length)
            .key(view_key("file-length-text", &cell.key)),))
        .key(view_key("file-length", &cell.key))
        .into_any()
}

/// 音频右下角的播放按钮，一直在。
fn play_button(cell: &CardCell) -> AnyView {
    let path = cell.path.to_string();
    let button = round(PLAYER_PLAY, "播放", ControlSize::Medium)
        .key(view_key("file-play", &cell.key))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(file_message(FilesMessage::PlayEntry(path.clone())))
        });
    widget(corner(Stack::row(0.0), false, true))
        .children((button,))
        .into_any()
}

/// 悬停时才有的一层：压暗、评分、圆钮。
fn tools(cell: &CardCell, item: CardItem, width: f32, directory: bool, plays: bool) -> AnyView {
    let editable = untrack(|| item.try_with(|card| card.face.tools.editable)).unwrap_or(false);
    let key = &cell.key;
    let mut children = Vec::new();
    if editable && width >= STARS_ROOM {
        let path = cell.path.to_string();
        let row = Stack::row(0.0)
            .align(AlignSpec::Center)
            .justify(JustifySpec::Start);
        children.push(
            widget(corner(row, true, true))
                .children(stars(
                    move || {
                        item.try_with(|card| card.face.tools.rating)
                            .unwrap_or_default()
                    },
                    || false,
                    &view_key("file-rate", key),
                    StarLook::ON_MEDIA,
                    move |rating| {
                        file_message(FilesMessage::Batch(BatchMessage::RateRow {
                            path: path.clone(),
                            rating,
                        }))
                    },
                ))
                .key(view_key("file-stars", key))
                .into_any(),
        );
    }
    let tag = editable.then(|| {
        let path = cell.path.to_string();
        round(TAG, "加标签", ControlSize::Small)
            .key(view_key("file-tag", key))
            .on_cx(move |_, _: &Activate, cx| {
                cx.dispatch_program_all(file_message(FilesMessage::TagEntry(path.clone())))
            })
    });
    let path = cell.path.to_string();
    let more = round(DOTS, "更多", ControlSize::Small)
        .key(view_key("file-more", key))
        .on_cx(move |_, _: &Activate, cx| {
            let (x, y) = grid::menu_spot();
            cx.dispatch_program_all(file_message(FilesMessage::OpenEntryMenu {
                path: path.clone(),
                x,
                y,
            }))
        });
    // 音频的播放按钮占着右下角。
    let low = width >= ONE_ROW && !plays;
    children.push(
        widget(corner(style::row(SpacingStep::Xs), false, low))
            .children((tag, more))
            .key(view_key("file-tools", key))
            .into_any(),
    );
    let mut layer = Stack::column(0.0).with_layout(|layout| {
        layout.position = PositionSpec::Absolute;
        for edge in [
            &mut layout.offset_left,
            &mut layout.offset_top,
            &mut layout.offset_right,
            &mut layout.offset_bottom,
        ] {
            *edge = Some(LengthSpec::Px(0.0));
        }
        layout.z_index = Some(2);
    });
    // 文件夹的图是一块底色，不用压暗。
    if !directory {
        layer = layer.painter(Shade);
    }
    widget(layer).children(children).into_any()
}

/// 钉在图的一角：左或右，上或下。
fn corner(stack: Stack, left: bool, low: bool) -> Stack {
    stack.with_layout(move |layout| {
        layout.position = PositionSpec::Absolute;
        let inset = Some(LengthSpec::Px(INSET));
        *(if left {
            &mut layout.offset_left
        } else {
            &mut layout.offset_right
        }) = inset;
        *(if low {
            &mut layout.offset_bottom
        } else {
            &mut layout.offset_top
        }) = inset;
        layout.z_index = Some(3);
    })
}

/// 叠在图上的圆按钮：主区底色，什么颜色的图上都看得清。
pub(in crate::shell) fn round(
    icon: Icon,
    label: &'static str,
    size: ControlSize,
) -> El<IconButton> {
    let mut button = IconButton::new(icon, label).size(size).with_tooltip(label);
    button.style = icon_button_style(
        Square::Tier(SquareSize::Control(size)),
        RadiusTier::Full,
        SemanticColorRole::Text,
        Some(SemanticColorRole::Background),
    );
    widget(button.colors_from_style())
}

/// 从上往下渐渐压暗，圆角和图一样。颜色取主题的媒体遮罩色。
#[derive(Clone, Copy, Debug)]
struct Shade;

impl Painter for Shade {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let bounds = cx.bounds();
        let [red, green, blue, _] = cx.theme().effects().media_scrim.as_rgba_array();
        let shade = |alpha| [red, green, blue, alpha];
        let fill = Gradient::linear([bounds.x, bounds.y], [bounds.x, bounds.y + bounds.height])
            .stop(0.0, PaintColor::Rgba(shade(SHADE_TOP)))
            .stop(1.0, PaintColor::Rgba(shade(SHADE_BOTTOM)));
        cx.rounded_rect(bounds, RadiusTier::Md, BoxPaint::fill(fill));
        cx.draw_default();
    }

    fn paint_key(&self) -> u64 {
        1
    }
}
