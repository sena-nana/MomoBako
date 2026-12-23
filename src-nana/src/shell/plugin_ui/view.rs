//! 把装好的模板放进卡片和详情，以及模板里的 `AssetImage`。

use std::sync::Arc;

use nana_ui::TextureSlotName;
use nana_ui::runtime::view::{AnyView, FieldWrite, IntoView, untrack, watch_effect, widget};
use nana_ui::runtime::{ContentFit, LengthSpec, NodeStyle, RadiusTier, Stack, Thumbnail};
use nana_ui_core::{OverflowSpec, SpacingStep};
use nana_ui_template::{Instance, Props};
use serde_json::Value;

use super::super::field_bind::StyleField;
use super::super::files_view::style;
use super::super::files_view::{PreviewLook, PreviewPainter};
use super::LoadedUi;
use nana_ui::runtime::view::fields;

/// 图上类型图标的大小。
const ICON: f32 = 28.0;

/// 一张卡的画面：宿主定好矩形，模板画在里面，超出就裁掉。数据变了只改变了的地方；
/// 数据超出上限时返回 `None`，由宿主自己画。
pub(in crate::shell) fn tile(
    ui: &Arc<LoadedUi>,
    data: impl Fn() -> Arc<Value> + 'static,
    width: f32,
    height: f32,
    key: String,
) -> Option<AnyView> {
    let content = instance(ui, data, true)?;
    let frame = style::fixed(Stack::column(0.0), width, height)
        .radius(RadiusTier::Md)
        .with_layout(|layout| {
            layout.overflow_x = OverflowSpec::Hidden;
            layout.overflow_y = OverflowSpec::Hidden;
        });
    Some(widget(frame).children((content,)).key(key).into_any())
}

/// 详情里的一块：标题是界面的名字或插件名，下面是模板。
pub(in crate::shell) fn panel(
    ui: &Arc<LoadedUi>,
    data: impl Fn() -> Arc<Value> + 'static,
    key: String,
) -> Option<AnyView> {
    let content = instance(ui, data, false)?;
    let title = ui.label.clone().unwrap_or_else(|| ui.plugin_name.clone());
    Some(
        widget(
            style::column(SpacingStep::Md)
                .width(LengthSpec::Fill)
                .min_width(LengthSpec::Px(0.0)),
        )
        .children((
            widget(style::row_label(&title)).key(format!("{key}-label")),
            content,
        ))
        .key(key)
        .into_any(),
    )
}

/// 建一个模板实例，`fill` 时占满宿主给的框，否则高度随内容。数据跟着 `data` 更新。更新被拒绝（超出上限）时保留原来的画面并记日志。
fn instance(
    ui: &Arc<LoadedUi>,
    data: impl Fn() -> Arc<Value> + 'static,
    fill: bool,
) -> Option<AnyView> {
    let made = match Instance::new(&ui.template.0, untrack(&data)) {
        Ok(made) => made,
        Err(error) => {
            eprintln!("Nana 插件 {} 的 {} 画不出来：{error}", ui.plugin_id, ui.id);
            return None;
        }
    };
    let view = if fill {
        made.filling_view()
    } else {
        made.view()
    };
    let ui = ui.clone();
    watch_effect(move || {
        if let Err(error) = made.update(data()) {
            eprintln!("Nana 插件 {} 的 {} 没有更新：{error}", ui.plugin_id, ui.id);
        }
        for warning in ui.template.0.take_warnings() {
            eprintln!(
                "Nana 插件 {} 的 {} 第 {} 行：{}",
                ui.plugin_id, ui.id, warning.line, warning.message
            );
        }
    });
    Some(view)
}

/// 图怎么放进框里。
struct ImageFit;

impl FieldWrite<Thumbnail, ContentFit> for ImageFit {
    const FIELD: &'static str = "Thumbnail.fit";

    fn write(target: &mut Thumbnail, fit: ContentFit) {
        target.fit = fit;
    }

    fn differs(target: &Thumbnail, fit: &ContentFit) -> bool {
        target.fit != *fit
    }
}

/// 模板里的 `AssetImage`：素材的缩略图，没有时画占位底色和类型图标。默认铺满所在的框。
pub(super) fn asset_image(props: &Props) -> AnyView {
    let asset = props.get("asset");
    let look = move || asset.with(|asset| PreviewLook::from_value(&asset["_image"]));
    let current = untrack(&look);
    let mut thumb = Thumbnail::new(current.resource()).aspect(current.aspect);
    let layout = Arc::make_mut(&mut thumb.style.layout);
    layout.width = Some(LengthSpec::Fill);
    layout.height = Some(LengthSpec::Fill);
    let (frame_look, shown_look, slot_look) = (look.clone(), look.clone(), look.clone());
    let thumb = widget(thumb)
        .visible(move || shown_look().texture.is_some())
        .prop::<TextureSlotName, fields::thumbnail::resource>(move || slot_look().resource())
        .prop::<f32, fields::thumbnail::aspect>(move || look().aspect)
        .prop::<ContentFit, ImageFit>(props.get("fit").map(|fit| {
            if fit.as_str() == Some("contain") {
                ContentFit::Contain
            } else {
                ContentFit::Cover
            }
        }));
    let painter = move |look: &PreviewLook| PreviewPainter {
        tone: look.tone,
        icon: look.icon,
        icon_size: ICON,
        radius: RadiusTier::Xs,
    };
    let frame = Stack::column(0.0)
        .width(LengthSpec::Fill)
        .height(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
        .with_layout(|layout| {
            layout.min_height = Some(LengthSpec::Px(0.0));
            layout.overflow_x = OverflowSpec::Hidden;
            layout.overflow_y = OverflowSpec::Hidden;
        });
    let base = frame.clone();
    props
        .style(widget(frame.painter(painter(&current))), move |frame| {
            frame.prop::<NodeStyle, StyleField>(move || {
                base.clone().painter(painter(&frame_look())).node_style()
            })
        })
        .children((thumb,))
        .into_any()
}
