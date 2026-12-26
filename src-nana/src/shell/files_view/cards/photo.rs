//! 时间线里的图片格：只有图，没有卡片底和文字。指针移到动图上时同样会放。

use std::sync::Arc;

use nana_ui::runtime::view::{AnyView, IntoView, StorePath, signal, widget};
use nana_ui::runtime::{
    LengthSpec, NodeStyle, PointerHoverChanged, RadiusTier, SemanticColorRole, SemanticPaint, Stack,
};

use super::{CardBox, CardCell, Cards, card_item, current, entry_item, hover, preview_box};
use crate::theme_map::tiers;

/// 时间线里的一张图：没有文字，选中时描一圈强调色。
pub(in crate::shell::files_view) fn photo_tile(
    key: &Arc<str>,
    path: &Arc<str>,
    width: f32,
    height: f32,
    cards: Cards,
) -> AnyView {
    let border = tiers::hairline_px() * 2.0;
    let cell = CardCell {
        key: key.clone(),
        kind: "file".into(),
        path: path.clone(),
        geometry: CardBox {
            width,
            height,
            preview_width: (width - border * 2.0).max(1.0),
            preview_height: (height - border * 2.0).max(1.0),
            look: None,
        },
        lines: 0,
        tile: 0,
        columns: Arc::default(),
        at: None,
    };
    let item = card_item(cards, key);
    let current = current(&cell, item);
    let look = move || {
        item.try_with(|card| card.face.preview.clone())
            .unwrap_or_default()
    };
    let preview = preview_box(
        look,
        Some(cell.geometry.preview_width),
        cell.geometry.preview_height,
        24.0,
        RadiusTier::Sm,
        key,
    );
    let hover = signal(false);
    let moving = current
        .face
        .tools
        .moving
        .then(|| hover::motion_layers(&cell, item, RadiusTier::Sm, hover).into_iter());
    let mut layers = vec![preview];
    layers.extend(moving.into_iter().flatten());
    let framed = widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .with_layout(|layout| layout.position = nana_ui_core::PositionSpec::Relative),
    )
    .children(layers)
    .into_any();
    let entry = entry_item(&cell, item, &current, framed, move |_| photo_style(height));
    let path = path.clone();
    widget(
        Stack::column(0.0)
            .grow(0.0)
            .shrink(0.0)
            .width(LengthSpec::Px(width)),
    )
    .on_cx(move |_, event: &PointerHoverChanged, cx| {
        hover.try_set_if_changed(event.hovered);
        if let Some(message) = hover::hover_motion(&path, item, event.hovered) {
            cx.dispatch_program_all(message);
        }
    })
    .children((entry,))
    .into_any()
}

fn photo_style(height: f32) -> NodeStyle {
    let mut style = NodeStyle::default();
    style.set_radius(Some(RadiusTier::Md));
    let selected = SemanticPaint {
        border: Some(SemanticColorRole::Accent),
        ..SemanticPaint::default()
    };
    style.interaction.hovered = SemanticPaint {
        border: Some(SemanticColorRole::BorderStrong),
        ..SemanticPaint::default()
    };
    style.interaction.pressed = style.interaction.hovered;
    style.interaction.selected = selected;
    style.interaction.selected_hovered = selected;
    style.interaction.selected_pressed = selected;
    let layout = Arc::make_mut(&mut style.layout);
    layout.direction = Some(nana_ui_core::FlexDirection::Column);
    tiers::border(layout, 2);
    layout.width = Some(LengthSpec::Fill);
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.height = Some(LengthSpec::Px(height));
    layout.padding = Some(LengthSpec::Px(0.0));
    style
}
