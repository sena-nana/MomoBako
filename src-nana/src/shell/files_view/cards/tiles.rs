//! 以图为主的卡片：瀑布流、段落和版面用。
//!
//! 不画卡片底和边线，图占满外框，选中时外面一圈强调色。四种画法见 [`CardLook`]。
//! 字段和别的卡片一样绑在卡片仓上，缩略图到达、改名时只改这一张。

use std::sync::Arc;

use nana_ui::runtime::view::fields;
use nana_ui::runtime::view::{AnyView, FieldWrite, IntoView, StorePath, untrack, widget};
use nana_ui::runtime::{
    AlignSpec, IconGlyph, JustifySpec, LengthSpec, NodeStyle, RadiusTier, SemanticColorRole,
    SemanticPaint, Stack, Text,
};
use nana_ui_core::{
    Icon, OverflowSpec, PointerEventsSpec, PositionSpec, SemanticColorMix, SpacingStep, TextWeight,
};

use super::super::super::field_labels::field_text;
use super::super::super::files::{FileRow, Folded, progress};
use super::super::super::group_list::missing_label;
use super::super::super::motion::known_moving;
use super::super::style;
use super::hover::Hover;
use super::{CardBox, CardCell, CardFace, CardItem, CardView, PreviewLook, preview_box, view_key};
use crate::backend::services::repository::AssetGroup;
use crate::theme_map::tiers;

/// 选中圈的宽度，图从外框往里缩这么多。
pub(in crate::shell::files_view) const RING: f32 = 2.0;
/// 图下面那行标题的高度。
pub(in crate::shell::files_view) const CAPTION_HEIGHT: f32 = 26.0;
/// 只画图时，矮于这个高度就不在没有画面的卡片上写名字。
const NAMED_HEIGHT: f32 = 90.0;
/// 成组卡片最多列几个成员。
const PANEL_MEMBERS: usize = 3;
/// 一张图都没有的组画成清单，最多列几个。
const LISTED_FILES: usize = 5;
/// 成组卡片里成员一行的高度，和标题、说明占的高度。
const MEMBER_LINE: f32 = 23.0;
const PANEL_HEAD: f32 = 76.0;

/// 以图为主的卡片怎么画。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell::files_view) enum CardLook {
    /// 图在上，下面一行图标和标题。
    Captioned,
    /// 只有图。没有画面时画类型图标，够高再写名字。
    Bare,
    /// 没有画面的素材：一条，图标、名字、大小。
    Bar,
    /// 成组素材：左边封面，右边标题、说明和前几个成员。
    Panel,
}

/// 折在一起的一组在卡片上写什么。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell::files_view) struct GroupFace {
    pub title: String,
    pub subtitle: String,
    /// 角标：成员数，编号有缺时写缺哪几个。
    pub badge: String,
    /// 前几个成员的名字和时长。
    pub members: Vec<(String, String)>,
    /// 前几个成员的全名和大小，一张图都没有时画它。
    pub files: Vec<(String, String)>,
}

impl GroupFace {
    pub(in crate::shell::files_view) fn of(card: &Folded<'_>) -> Option<Self> {
        let group = card.lead.asset_group.as_ref().filter(|_| card.grouped())?;
        let total = Self::total(card, group);
        let badge = missing_label(group).unwrap_or_else(|| Self::counted(card, group));
        let subtitle = [Some(group.label.as_str()), group.subtitle.as_deref()]
            .into_iter()
            .flatten()
            .filter(|text| !text.trim().is_empty())
            .chain([total.as_str()])
            .collect::<Vec<_>>()
            .join(" · ");
        Some(Self {
            title: group.title.clone(),
            subtitle,
            badge,
            members: card
                .members
                .iter()
                .take(PANEL_MEMBERS)
                .map(|row| (row.display_title(), Self::length(row)))
                .collect(),
            files: card
                .members
                .iter()
                .take(LISTED_FILES)
                .map(|row| (row.name.clone(), row.size_label.clone()))
                .collect(),
        })
    }

    /// 角标上的成员数：「3 稿」「4 个版本」，看过几集的写「8 / 12 集」。
    fn counted(card: &Folded<'_>, group: &AssetGroup) -> String {
        let unit = Self::unit(group);
        match Self::watched(card, group) {
            Some(done) if done > 0 => format!("{done} / {} {unit}", group.count),
            _ => format!("{} {unit}", group.count),
        }
    }

    fn unit(group: &AssetGroup) -> &str {
        let unit = group.unit.as_deref().or(group.noun.as_deref());
        unit.unwrap_or("项")
    }

    /// 连续编号的组看完了几个。成员没读全时数不准，没有放过的也不说。
    fn watched(card: &Folded<'_>, group: &AssetGroup) -> Option<usize> {
        group.unit.as_ref()?;
        let watched = card.members.iter().filter_map(|row| progress(row));
        if card.members.len() < group.count || watched.clone().next().is_none() {
            return None;
        }
        Some(watched.filter(|at| *at >= 100.0).count())
    }

    /// 成员数。连续编号的组用自己的量词，播过的写看完了几个。
    fn total(card: &Folded<'_>, group: &AssetGroup) -> String {
        let unit = Self::unit(group);
        match Self::watched(card, group) {
            Some(done) => format!("已看 {done} / {} {unit}", group.count),
            None => format!("{} {unit}", group.count),
        }
    }

    /// 视频和音频的时长；动图只说它会动，一遍多长没有用处。没有时为空。
    pub(in crate::shell::files_view) fn length(row: &FileRow) -> String {
        if known_moving(row) {
            return "动图".into();
        }
        row.metadata
            .get("durationMs")
            .map(|value| field_text("durationMs", value))
            .unwrap_or_default()
    }

    /// 组的封面：领头的有就用，没有时用第一个有封面的成员的。
    pub(in crate::shell::files_view) fn cover(card: &Folded<'_>) -> PreviewLook {
        std::iter::once(card.lead)
            .chain(card.members.iter().copied())
            .map(PreviewLook::of)
            .find(|look| look.slot.is_some())
            .unwrap_or_else(|| PreviewLook::of(card.lead))
    }
}

impl CardFace {
    /// 带上折在里面的组：标题换成组名，图换成组的封面。
    pub(in crate::shell::files_view) fn with_group(mut self, card: &Folded<'_>) -> Self {
        let Some(group) = GroupFace::of(card) else {
            return self;
        };
        self.preview = GroupFace::cover(card);
        self.name.clone_from(&group.title);
        self.title.clone_from(&group.title);
        // 网格和自适应没有角标，成员数写在标题下面那一行。
        self.library.clone_from(&group.badge);
        // 缺的集数先说；领头的文件自己有角标时用它的，不然写有几个。
        let own = card.lead.asset_group.as_ref();
        let missing = own.and_then(missing_label).is_some();
        if missing || self.badge.is_empty() {
            self.badge.clone_from(&group.badge);
        }
        self.group = Some(group);
        self
    }
}

impl CardBox {
    /// 外框 `width` × `height`、按 `look` 画的卡片。
    pub(in crate::shell::files_view) fn board(width: f32, height: f32, look: CardLook) -> Self {
        let inner = (width - RING * 2.0).max(1.0);
        let tall = (height - RING * 2.0).max(1.0);
        let (preview_width, preview_height) = match look {
            CardLook::Captioned => (inner, (tall - CAPTION_HEIGHT).max(1.0)),
            CardLook::Bare => (inner, tall),
            CardLook::Bar => (0.0, tall),
            // 封面不超过一小半，留出写字的地方。
            CardLook::Panel => (tall.min(inner * 0.42), tall),
        };
        Self {
            width,
            height,
            preview_width,
            preview_height,
            look: Some(look),
        }
    }
}

/// 外框：平时透明的一圈，选中时强调色；没有画面的两种垫浅底。
pub(super) fn frame_style(look: CardLook, height: f32, drop_target: bool) -> NodeStyle {
    let mut frame = Stack::column(0.0)
        .radius(RadiusTier::Lg)
        .width(LengthSpec::Fill)
        .height(LengthSpec::Px(height))
        .min_width(LengthSpec::Px(0.0))
        .align(AlignSpec::Stretch)
        .with_layout(|layout| {
            tiers::border(layout, RING as u8);
            layout.overflow_x = OverflowSpec::Hidden;
            layout.overflow_y = OverflowSpec::Hidden;
        });
    if matches!(look, CardLook::Bar | CardLook::Panel) {
        frame = frame.surface(SemanticColorRole::Subtle);
    }
    let mut style = frame.node_style();
    style.painter = Some(
        crate::shell::focus_ring::ItemFocusRing {
            radius: RadiusTier::Lg,
        }
        .into(),
    );
    let ring = |alpha| SemanticPaint {
        border_mix: Some(SemanticColorMix::alpha(SemanticColorRole::Accent, alpha)),
        ..SemanticPaint::default()
    };
    style.interaction.hovered = ring(0.35);
    style.interaction.pressed = ring(0.35);
    style.interaction.selected = ring(1.0);
    style.interaction.selected_hovered = ring(1.0);
    style.interaction.selected_pressed = ring(1.0);
    if drop_target {
        style.interaction.base = ring(0.6);
        style.interaction.hovered = ring(0.6);
    }
    style
}

/// 卡片里的内容。
pub(super) fn content(
    cell: &CardCell,
    look: CardLook,
    item: CardItem,
    current: &CardView,
    hover: Hover,
) -> AnyView {
    match look {
        CardLook::Captioned => widget(filling(Stack::column(0.0)))
            .children((
                picture(cell, item, current, false, hover),
                caption(cell, item, current),
            ))
            .into_any(),
        CardLook::Bare => picture(cell, item, current, true, hover),
        CardLook::Bar => bar(cell, item, current),
        CardLook::Panel => panel(cell, item, current, hover),
    }
}

fn filling(stack: Stack) -> Stack {
    stack
        .width(LengthSpec::Fill)
        .height(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
}

/// 绑在卡片仓里这一张上的一段字。
fn bound(
    text: Text,
    item: CardItem,
    key: String,
    read: impl Fn(&CardFace) -> String + Send + 'static,
) -> AnyView {
    widget(text.truncating())
        .prop::<String, fields::text::value>(move || {
            item.try_with(|card| read(&card.face)).unwrap_or_default()
        })
        .key(key)
        .into_any()
}

/// 可以缩短、放不下时截断的一行字。
fn line(text: String, size: f32, weight: TextWeight, role: SemanticColorRole) -> Text {
    let mut node = style::text(text, size, weight, role, size * style::LINE_BODY).truncating();
    let layout = Arc::make_mut(&mut node.style.layout);
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.flex_shrink = Some(1.0);
    node
}

/// 图，成组的右下角带成员数。`named` 时没有画面的卡片在底部写名字。
fn picture(
    cell: &CardCell,
    item: CardItem,
    current: &CardView,
    named: bool,
    hover: Hover,
) -> AnyView {
    let geometry = cell.geometry;
    let look = move || {
        item.try_with(|card| card.face.preview.clone())
            .unwrap_or_default()
    };
    let icon = (geometry.preview_height * 0.3).clamp(18.0, 40.0);
    let tile = super::plugin::draw(cell, item, current);
    let preview = tile.unwrap_or_else(|| {
        preview_box(
            look,
            Some(geometry.preview_width),
            geometry.preview_height,
            icon,
            RadiusTier::Md,
            &cell.key,
        )
    });
    let listing = file_list(cell, item);
    // 成员可能后读到，数目也会变，跟着卡片仓走。
    let badge = move || {
        item.try_with(|card| card.face.badge.clone())
            .unwrap_or_default()
    };
    let badge = {
        widget(pinned(
            crate::theme_map::tiers::pad_xy(Stack::row(0.0), SpacingStep::Sm, SpacingStep::Xxs)
                .radius(RadiusTier::Full)
                .with_layout(|layout| {
                    layout.paint_colors.background = Some(crate::theme_map::MEDIA_CHIP);
                }),
            if named { Pin::TopEnd } else { Pin::BottomEnd },
        ))
        .visible(move || !hover.get() && !badge().is_empty())
        .children((widget(line(
            untrack(badge),
            12.0,
            TextWeight::Medium,
            SemanticColorRole::OnMedia,
        ))
        .prop::<String, fields::text::value>(badge),))
        .key(view_key("file-badge", &cell.key))
        .into_any()
    };
    let name = (named && geometry.preview_height >= NAMED_HEIGHT).then(|| {
        widget(pinned(
            crate::theme_map::tiers::pad_xy(Stack::row(0.0), SpacingStep::Md, SpacingStep::Sm),
            Pin::Bottom,
        ))
        .visible(move || {
            item.try_with(|card| {
                card.face.preview.texture.is_none() && files_of(&card.face).is_empty()
            })
            .unwrap_or(false)
        })
        .children((bound(
            style::centered(line(
                current.face.title.clone(),
                12.0,
                TextWeight::Regular,
                SemanticColorRole::Text,
            )),
            item,
            view_key("file-title", &cell.key),
            |face| face.title.clone(),
        ),))
        .into_any()
    });
    widget(style::fixed(
        Stack::column(0.0).with_layout(|layout| layout.position = PositionSpec::Relative),
        geometry.preview_width,
        geometry.preview_height,
    ))
    .children((
        preview,
        listing,
        name,
        badge,
        super::hover::layers(cell, item, current, hover),
    ))
    .into_any()
}

/// 折起来的一组一张图都没有时，要列出来的文件。
fn files_of(face: &CardFace) -> &[(String, String)] {
    let group = face.group.as_ref().filter(|_| face.preview.slot.is_none());
    group.map_or(&[], |group| &group.files)
}

/// 没有图的一组：盖在占位底色上的清单，名字在左、大小在右。
pub(super) fn file_list(cell: &CardCell, item: CardItem) -> AnyView {
    let count = move || {
        item.try_with(|card| files_of(&card.face).len())
            .unwrap_or_default()
    };
    let muted = SemanticColorRole::Muted;
    widget(
        filling(Stack::column(0.0).gap_theme(SpacingStep::Sm))
            .surface(SemanticColorRole::Subtle)
            .radius(RadiusTier::Md)
            .with_layout(|layout| {
                tiers::padding(layout, &tiers::Edge::X, SpacingStep::Xl);
                tiers::padding(layout, &tiers::Edge::Y, SpacingStep::Xl);
                layout.position = PositionSpec::Absolute;
                layout.offset_left = Some(LengthSpec::Px(0.0));
                layout.offset_top = Some(LengthSpec::Px(0.0));
                layout.overflow_y = OverflowSpec::Hidden;
                layout.pointer_events = Some(PointerEventsSpec::None);
            }),
    )
    .visible(move || count() > 0)
    .children(
        (0..LISTED_FILES)
            .map(|at| {
                let text = move |pick: fn(&(String, String)) -> &String| {
                    move || {
                        item.try_with(|card| {
                            files_of(&card.face).get(at).map(|file| pick(file).clone())
                        })
                        .flatten()
                        .unwrap_or_default()
                    }
                };
                let mut name = line(
                    String::new(),
                    12.0,
                    TextWeight::Regular,
                    SemanticColorRole::Text,
                );
                Arc::make_mut(&mut name.style.layout).flex_grow = Some(1.0);
                let size = line(String::new(), 12.0, TextWeight::Regular, muted);
                widget(
                    style::row(SpacingStep::Md)
                        .align(AlignSpec::Center)
                        .width(LengthSpec::Fill)
                        .min_width(LengthSpec::Px(0.0)),
                )
                .visible(move || count() > at)
                .children((
                    widget(name).prop::<String, fields::text::value>(text(|file| &file.0)),
                    widget(size).prop::<String, fields::text::value>(text(|file| &file.1)),
                ))
                .into_any()
            })
            .collect::<Vec<_>>(),
    )
    .key(view_key("file-listing", &cell.key))
    .into_any()
}

/// 图上面的一层钉在哪里：两个右角，或者横贯底边。
#[derive(Clone, Copy)]
enum Pin {
    TopEnd,
    BottomEnd,
    Bottom,
}

fn pinned(stack: Stack, pin: Pin) -> Stack {
    stack.with_layout(move |layout| {
        layout.position = PositionSpec::Absolute;
        let corner = Some(LengthSpec::Px(8.0));
        let edge = Some(LengthSpec::Px(0.0));
        match pin {
            Pin::TopEnd => (layout.offset_right, layout.offset_top) = (corner, corner),
            Pin::BottomEnd => (layout.offset_right, layout.offset_bottom) = (corner, corner),
            Pin::Bottom => {
                layout.offset_left = edge;
                layout.offset_right = edge;
                layout.offset_bottom = edge;
            }
        }
        layout.z_index = Some(1);
        layout.pointer_events = Some(PointerEventsSpec::None);
    })
}

/// 图下面一行：类型图标和标题。
fn caption(cell: &CardCell, item: CardItem, current: &CardView) -> AnyView {
    widget(
        style::row(SpacingStep::Sm)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .height(LengthSpec::Px(CAPTION_HEIGHT))
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        type_icon(item, current, 14.0),
        bound(
            line(
                current.face.title.clone(),
                12.0,
                TextWeight::Regular,
                SemanticColorRole::Text,
            ),
            item,
            view_key("file-title", &cell.key),
            |face| face.title.clone(),
        ),
    ))
    .into_any()
}

fn type_icon(item: CardItem, current: &CardView, size: f32) -> AnyView {
    widget(
        IconGlyph::new(current.face.type_icon)
            .size(size)
            .role(SemanticColorRole::Muted),
    )
    .prop::<Icon, TypeIcon>(move || {
        item.try_with(|card| card.face.type_icon)
            .unwrap_or(super::FILE)
    })
    .into_any()
}

/// 类型图标跟着扩展名变。
struct TypeIcon;

impl FieldWrite<IconGlyph, Icon> for TypeIcon {
    const FIELD: &'static str = "IconGlyph.icon";

    fn write(target: &mut IconGlyph, icon: Icon) {
        target.icon = icon;
    }

    fn differs(target: &IconGlyph, icon: &Icon) -> bool {
        target.icon != *icon
    }
}

/// 一条：图标、名字，右边是大小。
fn bar(cell: &CardCell, item: CardItem, current: &CardView) -> AnyView {
    let row = filling(style::row(SpacingStep::Lg).align(AlignSpec::Center))
        .with_layout(|layout| tiers::padding(layout, &tiers::Edge::X, SpacingStep::PageTight));
    let mut name = line(
        current.face.title.clone(),
        14.0,
        TextWeight::Semibold,
        SemanticColorRole::Text,
    );
    Arc::make_mut(&mut name.style.layout).flex_grow = Some(1.0);
    widget(row)
        .children((
            type_icon(item, current, 20.0),
            bound(name, item, view_key("file-title", &cell.key), |face| {
                face.title.clone()
            }),
            widget(style::small_muted(current.face.size.clone()).nowrap(true))
                .prop::<String, fields::text::value>(move || {
                    item.try_with(|card| card.face.size.clone())
                        .unwrap_or_default()
                })
                .key(view_key("file-size", &cell.key)),
        ))
        .into_any()
}

/// 成组：封面，右边标题、说明，底部几个成员。放不下的成员不画。
fn panel(cell: &CardCell, item: CardItem, current: &CardView, hover: Hover) -> AnyView {
    let room = ((cell.geometry.preview_height - PANEL_HEAD) / MEMBER_LINE).max(0.0) as usize;
    let members = (0..PANEL_MEMBERS.min(room))
        .map(|index| {
            let read = move |face: &CardFace| {
                face.group
                    .as_ref()
                    .and_then(|group| group.members.get(index).cloned())
                    .unwrap_or_default()
            };
            let (title, length) = read(&current.face);
            let mut name = line(title, 12.0, TextWeight::Regular, SemanticColorRole::Text);
            Arc::make_mut(&mut name.style.layout).flex_grow = Some(1.0);
            let key = view_key("file-member", &cell.key);
            widget(
                style::row(SpacingStep::Md)
                    .align(AlignSpec::Center)
                    .width(LengthSpec::Fill)
                    .height(LengthSpec::Px(MEMBER_LINE))
                    .min_width(LengthSpec::Px(0.0)),
            )
            .children((
                bound(name, item, format!("{key}-{index}"), move |face| {
                    read(face).0
                }),
                bound(
                    line(length, 12.0, TextWeight::Regular, SemanticColorRole::Muted),
                    item,
                    format!("{key}-{index}-length"),
                    move |face| read(face).1,
                ),
            ))
            .into_any()
        })
        .collect::<Vec<_>>();
    let subtitle = |face: &CardFace| {
        face.group
            .as_ref()
            .map(|group| group.subtitle.clone())
            .unwrap_or_default()
    };
    let head = widget(Stack::column(0.0).width(LengthSpec::Fill))
        .children((
            bound(
                line(
                    current.face.title.clone(),
                    17.0,
                    TextWeight::Bold,
                    SemanticColorRole::Text,
                ),
                item,
                view_key("file-title", &cell.key),
                |face| face.title.clone(),
            ),
            bound(
                line(
                    subtitle(&current.face),
                    12.0,
                    TextWeight::Regular,
                    SemanticColorRole::Muted,
                ),
                item,
                view_key("file-subtitle", &cell.key),
                subtitle,
            ),
        ))
        .into_any();
    let list = widget(Stack::column(0.0).width(LengthSpec::Fill))
        .children(members)
        .into_any();
    let side = crate::theme_map::tiers::pad_xy(
        Stack::column(0.0)
            .justify(JustifySpec::SpaceBetween)
            .height(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0)
            .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0))),
        SpacingStep::PageTight,
        SpacingStep::Lg,
    );
    let mut cover = current.clone();
    // 成员数已经写在说明里，封面上不再挂角标。
    Arc::make_mut(&mut cover.face).group = None;
    widget(filling(Stack::row(0.0)))
        .children((
            picture(cell, item, &cover, false, hover),
            widget(side).children((head, list)),
        ))
        .into_any()
}
