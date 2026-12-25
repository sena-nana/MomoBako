//! 把装好的模板放进卡片和详情，以及模板里的 `AssetImage`。

use std::rc::Rc;
use std::sync::Arc;

use nana_ui::TextureSlotName;
use nana_ui::runtime::view::{AnyView, FieldWrite, IntoView, untrack, watch_effect, widget};
use nana_ui::runtime::{ContentFit, LengthSpec, NodeStyle, RadiusTier, Stack, Thumbnail};
use nana_ui_core::{OverflowSpec, SpacingStep};
use nana_ui_template::{Event, Instance, InstanceError, Props};
use serde_json::Value;

use super::super::field_bind::StyleField;
use super::super::files_view::style;
use super::super::files_view::{PreviewLook, PreviewPainter};
use super::session::{LocalState, Notice, Target, UiEvent};
use super::surface::notice_line;
use super::{LoadedUi, PluginUiMessage};
use crate::shell::ShellMessage;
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

/// 详情里的一块：标题是界面的名字或插件名，下面是宿主的说明和模板。
pub(in crate::shell) fn panel(
    ui: &Arc<LoadedUi>,
    asset_id: Option<String>,
    data: impl Fn() -> Arc<Value> + 'static,
    notice: impl Fn() -> Option<Notice> + Clone + Send + 'static,
    key: String,
) -> Option<AnyView> {
    let stamp = ui.stamp;
    let live = Live {
        state: ui.state.clone(),
        local: None,
        send: Rc::new(move |event, state| UiEvent {
            target: Target::block(stamp, asset_id.clone()),
            name: event.name,
            args: event.args,
            state,
        }),
    };
    let content = live_instance(ui, data, false, live)?;
    let title = ui.label.clone().unwrap_or_else(|| ui.plugin_name.clone());
    Some(
        widget(
            style::column(SpacingStep::Md)
                .width(LengthSpec::Fill)
                .min_width(LengthSpec::Px(0.0)),
        )
        .children((
            (!title.is_empty())
                .then(|| widget(style::section_title(&title)).key(format!("{key}-label"))),
            notice_line(notice, || false, None),
            content,
        ))
        .key(key)
        .into_any(),
    )
}

/// 能交互的界面：本地状态的初值、状态写到哪里，以及事件怎么发。
pub(super) struct Live {
    pub state: Arc<Value>,
    pub local: Option<LocalState>,
    pub send: Rc<dyn Fn(Event, Arc<Value>) -> UiEvent>,
}

/// 只读的模板实例。
fn instance(
    ui: &Arc<LoadedUi>,
    data: impl Fn() -> Arc<Value> + 'static,
    fill: bool,
) -> Option<AnyView> {
    let made = Instance::new(&ui.template.0, untrack(&data));
    let made = made_or_log(ui, made)?;
    Some(follow(ui, made, data, fill))
}

/// 能交互的模板实例：状态变了写进 [`LocalState`]，事件发给归约。
pub(super) fn live_instance(
    ui: &Arc<LoadedUi>,
    data: impl Fn() -> Arc<Value> + 'static,
    fill: bool,
    live: Live,
) -> Option<AnyView> {
    let made = Instance::with_state(&ui.template.0, untrack(&data), &live.state);
    let made = made_or_log(ui, made)?;
    let source = made.clone();
    let send = live.send;
    made.on_event(move |event, cx| {
        let event = send(event, untrack(|| source.state()));
        cx.dispatch_program_all(ShellMessage::PluginUi(PluginUiMessage::Event(event)));
    });
    if let Some(local) = live.local {
        let source = made.clone();
        watch_effect(move || local.set(source.state()));
    }
    Some(follow(ui, made, data, fill))
}

fn made_or_log(ui: &LoadedUi, made: Result<Instance, InstanceError>) -> Option<Instance> {
    made.map_err(|error| {
        eprintln!("Nana 插件 {} 的 {} 画不出来：{error}", ui.plugin_id, ui.id);
    })
    .ok()
}

/// 挂出实例，`fill` 时占满宿主给的框，否则高度随内容。数据跟着 `data` 更新。更新被拒绝（超出上限）时
/// 保留原来的画面并记日志。
fn follow(
    ui: &Arc<LoadedUi>,
    made: Instance,
    data: impl Fn() -> Arc<Value> + 'static,
    fill: bool,
) -> AnyView {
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
    view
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
