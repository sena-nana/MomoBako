//! 有会话的界面：预览、设置和工具页。上方是宿主写的说明（读取中、失败和「重试」），下面是模板。

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, computed, css, dynamic, fields, on_cleanup, use_context, widget,
};
use nana_ui::runtime::{Activate, AlignSpec, LengthSpec, SemanticColorRole, Stack};
use nana_ui_core::{SpacingStep, TextWeight};
use nana_ui_template::Props;
use serde_json::Value;

use super::session::{LocalState, Notice, Target, UiEvent};
use super::view::{Live, live_instance};
use super::{LoadedUi, PluginUiMessage};
use crate::shell::ShellMessage;
use crate::shell::files_view::style::{self, ButtonLook};

/// 一个会话要显示的东西。
#[derive(Clone, Debug)]
pub(crate) struct SurfaceView {
    pub(super) instance: u64,
    pub(super) ui: Arc<LoadedUi>,
    pub(super) data: Arc<Value>,
    pub(super) local: LocalState,
    /// 第一份数据还没取到。
    pub(super) waiting: bool,
    pub(super) notice: Option<Notice>,
}

impl SurfaceView {
    /// 会话的编号，换了会话就重建。
    pub(in crate::shell) fn key(&self) -> u64 {
        self.instance
    }
}

impl PartialEq for SurfaceView {
    fn eq(&self, other: &Self) -> bool {
        self.instance == other.instance
            && self.waiting == other.waiting
            && self.notice == other.notice
            && (Arc::ptr_eq(&self.data, &other.data) || self.data == other.data)
    }
}

/// 模板下面由宿主画的东西。
pub(in crate::shell) type Footer = Box<dyn Fn() -> AnyView + Send>;

/// 把会话挂出来，换了会话重建。没有会话或模板画不出来时画 `fallback`。`fill` 时占满宿主给的框。
/// `footer` 只跟着模板出现，画 `fallback` 时没有。
pub(in crate::shell) fn surface(
    view: Signal<Option<SurfaceView>>,
    fill: bool,
    key: &'static str,
    footer: Option<Footer>,
    fallback: impl Fn() -> AnyView + Send + 'static,
) -> AnyView {
    let session = computed(move || view.with(|view| view.as_ref().map(SurfaceView::key)));
    let content = dynamic(session, move |_: &Option<u64>| {
        view.with_untracked(Clone::clone)
            .and_then(|shown| mounted(shown, view, fill, footer.as_ref()))
            .unwrap_or_else(&fallback)
    });
    if fill {
        content
            .css(css! {
                width: 100%; height: 100%; min-width: 0; min-height: 0;
                flex-grow: 1; flex-shrink: 1;
            })
            .key(key)
            .into_any()
    } else {
        content
            .css(css! { width: 100%; min-width: 0; })
            .key(key)
            .into_any()
    }
}

fn mounted(
    shown: SurfaceView,
    view: Signal<Option<SurfaceView>>,
    fill: bool,
    footer: Option<&Footer>,
) -> Option<AnyView> {
    let SurfaceView {
        instance,
        ui,
        data,
        local,
        ..
    } = shown;
    let stamp = ui.stamp;
    let current = move || {
        view.with(|view| view.as_ref().map(|view| view.data.clone()))
            .unwrap_or_else(|| data.clone())
    };
    let live = Live {
        state: local.get(),
        local: Some(local),
        send: Rc::new(move |event, state| UiEvent {
            target: Target::session(stamp, instance),
            name: event.name,
            args: event.args,
            state,
        }),
    };
    let content = live_instance(&ui, current, fill, live)?;
    let notice = move || view.with(|view| view.as_ref().and_then(|view| view.notice.clone()));
    let waiting = move || view.with(|view| view.as_ref().is_some_and(|view| view.waiting));
    let frame = if fill {
        Stack::fill_column(0.0)
    } else {
        Stack::column(0.0).width(LengthSpec::Fill)
    };
    Some(
        widget(frame.min_width(LengthSpec::Px(0.0)))
            .children((
                notice_line(notice, waiting, Some(instance)),
                content,
                footer.map_or_else(|| ().into_any(), |footer| footer()),
            ))
            .into_any(),
    )
}

/// 界面上方的一行：失败的原因和「重试」，或者「读取中...」。都没有时不占位。
pub(super) fn notice_line(
    notice: impl Fn() -> Option<Notice> + Clone + Send + 'static,
    waiting: impl Fn() -> bool + Clone + Send + 'static,
    instance: Option<u64>,
) -> AnyView {
    let shown = {
        let (notice, waiting) = (notice.clone(), waiting.clone());
        move || waiting() || notice().is_some()
    };
    let line = |role, key: &'static str| {
        widget(style::text("", 12.0, TextWeight::Regular, role, 18.6)).key(key)
    };
    let (text, failed, idle) = (notice.clone(), notice.clone(), notice.clone());
    let reason = line(SemanticColorRole::Danger, "plugin-ui-notice")
        .prop::<String, fields::text::value>(move || {
            text().map(|notice| notice.text).unwrap_or_default()
        })
        .visible(move || failed().is_some());
    let loading = line(SemanticColorRole::Muted, "plugin-ui-loading")
        .prop::<String, fields::text::value>(|| "读取中...".to_string())
        .visible(move || waiting() && idle().is_none());
    let retry = widget(style::styled_button("重试", None, ButtonLook::QUIET))
        .visible(move || notice().is_some_and(|notice| notice.retry))
        .key("plugin-ui-retry")
        .on_cx(move |_, _: &Activate, cx| {
            if let Some(instance) = instance {
                let refresh = PluginUiMessage::Refresh(instance);
                cx.dispatch_program_all(ShellMessage::PluginUi(refresh));
            }
        });
    widget(
        style::row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .padding_step(SpacingStep::Md, SpacingStep::Md),
    )
    .visible(shown)
    .children((reason, loading, retry))
    .key("plugin-ui-notice-row")
    .into_any()
}

/// 模板里的宿主预览组件各画哪类内容。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum HostBody {
    Image,
    Media,
    Model,
}

/// 预览页交给模板的宿主画法：`ImageViewport`、`MediaPlayer` 和 `ModelViewport` 由它画。
#[derive(Clone)]
pub(in crate::shell) struct PreviewContext(pub Rc<dyn Fn(HostBody) -> AnyView>);

/// 文件页交给模板的素材网格，由 `AssetGrid` 画。一个界面里只画一个：网格的宽度和滚动位置只有一份。
#[derive(Clone)]
pub(in crate::shell) struct GridContext {
    draw: Rc<dyn Fn() -> AnyView>,
    taken: Rc<Cell<bool>>,
}

impl GridContext {
    pub(in crate::shell) fn new(draw: impl Fn() -> AnyView + 'static) -> Self {
        Self {
            draw: Rc::new(draw),
            taken: Rc::default(),
        }
    }
}

/// 模板里的 `AssetGrid`，占满它的框。
pub(super) fn asset_grid(props: &Props) -> AnyView {
    let content = match use_context::<GridContext>() {
        Some(context) if !context.taken.replace(true) => {
            let taken = context.taken.clone();
            on_cleanup(move || taken.set(false));
            (context.draw)()
        }
        Some(_) => {
            eprintln!("Nana 一个视图里只能有一个 AssetGrid，多出来的不画");
            ().into_any()
        }
        None => {
            eprintln!("Nana AssetGrid 用在了视图以外，不画");
            ().into_any()
        }
    };
    filling(props, content)
}

/// 模板里的宿主预览组件，占满它的框，大小由模板的样式定。
pub(super) fn host_body(props: &Props, body: HostBody) -> AnyView {
    let content = match use_context::<PreviewContext>() {
        Some(context) => (context.0)(body),
        None => {
            eprintln!("Nana 预览组件 {body:?} 用在了预览以外，不画");
            ().into_any()
        }
    };
    filling(props, content)
}

/// 宿主组件的外框：默认铺满，模板的样式盖在上面。
fn filling(props: &Props, content: AnyView) -> AnyView {
    let frame = Stack::fill_column(0.0)
        .min_width(LengthSpec::Px(0.0))
        .min_height(LengthSpec::Px(0.0));
    let base = frame.clone();
    props
        .style(widget(frame), move |frame| {
            frame.prop::<nana_ui::runtime::NodeStyle, crate::shell::field_bind::StyleField>(
                move || base.clone().node_style(),
            )
        })
        .children((content,))
        .into_any()
}
