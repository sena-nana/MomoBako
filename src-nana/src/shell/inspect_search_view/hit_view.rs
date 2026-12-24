//! 搜索结果的一行：左边封面（没有封面时是文件图标块），中间文件名和「仓库 / 路径」，右边是资源库类型声明的
//! 前几个字段，按列对齐，字段前面是标签、颜色、形状和评分芯片；认不出类型时只有芯片，另加格式。

use std::sync::Arc;

use nana_ui::runtime::view::{
    AnyView, InlineStyle, IntoView, Item, Store, StorePath, computed, css, each, fields, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, ContentFit, LengthSpec, ListItem, RadiusTier, SemanticColorRole, Stack,
    TextHorizontalAlignment, TextureSlotName, Thumbnail, TrailingAlign,
};
use nana_ui_core::{SpacingStep, TextWeight};

use super::super::files_view::style as files_style;
use super::super::inspect::InspectMessage;
use super::super::inspect_library;
use super::super::{ShellMessage, thumbnail_slot};
use super::panel_state::{HitChip, HitField, HitRow};
use super::{paint, widgets};
use crate::theme_map::tiers::{self, Edge};

/// 封面和图标块边长：图标块尺寸不是间距，照写像素。
const HIT_TILE: f32 = 40.0;
/// 一个字段一列的宽度，各行的同一个字段上下对齐。
const FIELD_WIDTH: f32 = 112.0;
/// 时长一列窄一些，靠右。
const TIME_WIDTH: f32 = 52.0;

/// 结果行在 Store 里的句柄。
type HitItem = Item<Store<Vec<HitRow>>, String, HitRow>;

/// 行内一段文字：行已经删掉时读空值，不去读不存在的行。
fn hit_text(item: HitItem, pick: fn(&HitRow) -> &String) -> impl Fn() -> String + Send + 'static {
    move || item.try_with(|row| pick(row).clone()).unwrap_or_default()
}

/// 芯片靠右，放不下时折行。
fn chips_style() -> InlineStyle {
    css! { flex-wrap: wrap; gap: theme(space-sm); justify-content: flex-end; flex-grow: 0; flex-shrink: 1; }
}

/// 封面。缩略图节点一直引用自己的纹理槽，宿主按挂着的槽决定解码哪些；没有纹理时露出底下的图标块。
fn cover(item: HitItem, key: &str) -> AnyView {
    let slot = move || {
        TextureSlotName::from(thumbnail_slot(
            &item.try_with(|row| row.cover.clone()).unwrap_or_default(),
        ))
    };
    let mut thumb = Thumbnail::new(thumbnail_slot(&item.get_untracked().cover))
        .fit(ContentFit::Cover)
        .aspect(1.0);
    {
        let layout = Arc::make_mut(&mut thumb.style.layout);
        layout.width = Some(LengthSpec::Px(HIT_TILE));
        layout.height = Some(LengthSpec::Px(HIT_TILE));
        thumb.style.set_radius(Some(RadiusTier::Lg));
    }
    widget(
        Stack::row(0.0)
            .width(LengthSpec::Px(HIT_TILE))
            .height(LengthSpec::Px(HIT_TILE))
            .min_width(LengthSpec::Px(HIT_TILE))
            .grow(0.0)
            .shrink(0.0)
            .radius(RadiusTier::Lg)
            .painter(paint::HitIconPainter),
    )
    .children((widget(thumb)
        .visible(move || item.try_with(|row| row.cover_ready).unwrap_or_default())
        .prop::<TextureSlotName, fields::thumbnail::resource>(slot)
        .key(format!("search-hit-cover-{key}")),))
    .key(format!("search-hit-icon-{key}"))
    .into_any()
}

/// 一列字段，放不下时截断。
fn field_cell(key: &str, field: &HitField) -> AnyView {
    let width = if field.time { TIME_WIDTH } else { FIELD_WIDTH };
    let mut text = widgets::label(
        field.text.clone(),
        13.0,
        TextWeight::Regular,
        SemanticColorRole::Muted,
    );
    {
        let layout = Arc::make_mut(&mut text.style.layout);
        layout.width = Some(LengthSpec::Px(width));
        layout.min_width = Some(LengthSpec::Px(width));
        layout.white_space = nana_ui_core::WhiteSpaceSpec::Nowrap;
        layout.text_overflow_ellipsis = true;
    }
    if field.time {
        text.style.text_horizontal_alignment = TextHorizontalAlignment::End;
    }
    widget(text)
        .key(format!("search-hit-field-{key}-{}", field.index))
        .into_any()
}

/// 点一下打开这条命中。行的身份（仓库和素材 id）建行时就定了，处理器只带它们。
pub(super) fn result_row(item: HitItem) -> AnyView {
    let (key, repo_id, asset_id) = item.get_untracked().identity();
    let mut list_item = ListItem::new(String::new())
        .auto_height(true)
        .trailing_align(TrailingAlign::Center)
        .gap(tiers::space_px(SpacingStep::Xl));
    {
        let style = &mut list_item.style;
        style.set_background(Some(SemanticColorRole::Background));
        style.set_radius(Some(RadiusTier::Xl));
        style.set_control_height(None);
        style.set_control_padding_x(None);
        style.interaction.hovered.background = Some(SemanticColorRole::Hover);
        let layout = Arc::make_mut(&mut style.layout);
        layout.width = Some(LengthSpec::Fill);
        layout.min_width = Some(LengthSpec::Px(0.0));
        layout.min_height = None;
        tiers::padding(layout, &Edge::X, SpacingStep::Xl);
        tiers::padding(layout, &[Edge::Top, Edge::Bottom], SpacingStep::Md);
        layout.white_space = nana_ui_core::WhiteSpaceSpec::Normal;
        layout.text_overflow_ellipsis = false;
        crate::theme_map::control_weight(layout, TextWeight::Medium);
    }
    let body = widget(
        files_style::column(SpacingStep::Xs)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0),
    )
    .children((
        widgets::bound(
            widgets::wrapping_label(
                String::new(),
                14.0,
                TextWeight::Bold,
                SemanticColorRole::Text,
            ),
            hit_text(item, |row| &row.filename),
        )
        .key(format!("search-hit-name-{key}")),
        widgets::bound(
            widgets::wrapping_label(
                String::new(),
                12.0,
                TextWeight::Regular,
                SemanticColorRole::Muted,
            ),
            hit_text(item, |row| &row.detail),
        )
        .key(format!("search-hit-path-{key}")),
    ))
    .key(format!("search-hit-body-{key}"));
    // 行删掉时读成空表，不去读不存在的行。
    let columns = computed(move || item.try_with(|row| row.fields.clone()).unwrap_or_default());
    let field_key = key.clone();
    let columns = each(columns, HitField::clone, move |field: HitField| {
        field_cell(&field_key, &field)
    })
    .horizontal(tiers::space_px(SpacingStep::Lg))
    .css(css! { gap: theme(space-lg); })
    .key(format!("search-hit-fields-{key}"));
    let chips = computed(move || item.try_with(|row| row.chips.clone()).unwrap_or_default());
    let chip_key = key.clone();
    let tags = each(chips, HitChip::clone, move |chip: HitChip| {
        inspect_library::label_tag(
            &chip.text,
            false,
            format!("search-hit-chip-{chip_key}-{}", chip.index),
        )
    })
    .horizontal(tiers::space_px(SpacingStep::Sm))
    .css(chips_style())
    .key(format!("search-hit-tags-{key}"));
    let trailing = widget(
        Stack::row(0.0)
            .gap_theme(SpacingStep::Lg)
            .align(AlignSpec::Center)
            .min_width(LengthSpec::Px(0.0))
            .grow(0.0)
            .shrink(1.0),
    )
    .children((tags, columns));
    widget(list_item)
        .prop::<String, fields::list_item::label>(hit_text(item, |row| &row.filename))
        .key(format!("search-hit-{key}"))
        .leading(cover(item, &key))
        .content(body)
        .trailing(trailing)
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(ShellMessage::Inspect(InspectMessage::OpenHit {
                repo_id: repo_id.clone(),
                asset_id: asset_id.clone(),
            }));
        })
        .into_any()
}
