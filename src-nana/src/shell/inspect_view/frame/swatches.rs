//! 素材的主要颜色连成一条，点一段就找带这种颜色的素材。文件详情和预览页共用。

use nana_ui::runtime::view::{AnyView, IntoView, dynamic, widget};
use nana_ui::runtime::{Activate, Button, LengthSpec, RadiusTier, SemanticColorRole, Stack};
use nana_ui_core::{PaintColor, SpacingStep};

use super::super::super::files_view::style as files_style;
use super::super::super::{InspectMessage, ShellMessage, ShellViewModel};
use crate::theme_map::tiers::Hairline;

/// 色块的高度，加上下发丝边一共 22。
const SWATCH_HEIGHT: f32 = 20.0;

/// 预览页色板。元数据里的颜色优先；没有时用这条缩略图解码后取出的颜色。
pub(super) fn displayed_palette(model: &ShellViewModel) -> Vec<String> {
    let metadata = if !model.inspect.palette.is_empty() {
        model.inspect.palette.clone()
    } else {
        list_palette(model)
    };
    super::super::super::palette::swatch_colors(&metadata, preview_thumbnail(model), &model.files)
}

/// 列表行上已经记下的元数据色板。详情还没读回来时用它，避免把取样颜色当成元数据。
fn list_palette(model: &ShellViewModel) -> Vec<String> {
    let Some(path) = model
        .inspect
        .target_path
        .as_deref()
        .or(model.files.primary.as_deref())
    else {
        return Vec::new();
    };
    model
        .files
        .rows
        .iter()
        .chain(model.files.virtual_rows.iter())
        .chain(model.files.category_rows.iter())
        .find(|row| row.path == path)
        .map(|row| row.palette.clone())
        .unwrap_or_default()
}

/// 这条预览对应的缩略图文件。素材详情里的路径优先，还没有时用列表行上的。
fn preview_thumbnail(model: &ShellViewModel) -> Option<&str> {
    model
        .inspect
        .facts
        .thumbnail_path
        .as_deref()
        .filter(|path| !path.trim().is_empty())
        .or_else(|| {
            let path = model
                .inspect
                .target_path
                .as_deref()
                .or(model.files.primary.as_deref())?;
            model
                .files
                .rows
                .iter()
                .chain(model.files.virtual_rows.iter())
                .chain(model.files.category_rows.iter())
                .find(|row| row.path == path)
                .and_then(|row| row.thumbnail_path.as_deref())
        })
}

/// 连在一起的一条色带，每段等宽。没有颜色时不占位。
pub(in crate::shell) fn swatch_strip(
    palette: impl Fn() -> Vec<String> + Send + Clone + 'static,
) -> AnyView {
    let shown = palette.clone();
    widget(
        files_style::column(SpacingStep::Sm)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .visible(move || files_style::any_color(&shown()))
    .children((dynamic(palette, |colors: &Vec<String>| {
        // 同一个颜色大小写写了两遍的只画一段。
        let mut seen = std::collections::HashSet::new();
        let swatches = colors
            .iter()
            .filter(|color| seen.insert(color.to_ascii_lowercase()))
            .filter_map(|color| Some(swatch(color, files_style::hex_rgba(color)?)))
            .take(5)
            .collect::<Vec<_>>();
        let strip = Hairline::hairline(
            Stack::row(0.0).width(LengthSpec::Fill),
            SemanticColorRole::BorderSoft,
        )
        .radius(RadiusTier::Md)
        .with_layout(|layout| {
            layout.overflow_x = nana_ui_core::OverflowSpec::Hidden;
            layout.overflow_y = nana_ui_core::OverflowSpec::Hidden;
        });
        widget(strip).children(swatches)
    }),))
    .key("inspect-colors")
    .into_any()
}

/// 一块颜色。
fn swatch(color: &str, rgba: [f32; 4]) -> AnyView {
    let mut button = Button::new("").accessible_name(format!("找 {color} 的素材"));
    button.style = Stack::row(0.0)
        .grow(1.0)
        .shrink(1.0)
        .min_width(LengthSpec::Px(0.0))
        .height(LengthSpec::Px(SWATCH_HEIGHT))
        .with_layout(|layout| {
            layout.flex_basis = Some(LengthSpec::Px(0.0));
            layout.paint_colors.background = Some(PaintColor::srgb(rgba));
        })
        .node_style();
    let value = color.to_string();
    widget(button)
        .key(format!("inspect-color-{}", color.trim_start_matches('#')))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(ShellMessage::Inspect(InspectMessage::SearchColor(
                value.clone(),
            )));
        })
        .into_any()
}
