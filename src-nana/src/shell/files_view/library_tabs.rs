//! 头部第二行的视图标签：「文件」和这种资源库声明的视图。没认出类型时整行不占位。

use nana_ui::runtime::view::{AnyView, IntoView, Signal, each, signal, widget};
use nana_ui::runtime::{
    LengthSpec, SegmentedControl, SegmentedOption, SegmentedOptionChosen, SelectionChrome,
};

use super::super::library_views::LibraryViewMessage;
use super::super::{ShellMessage, ShellViewModel};
use super::style;

/// 一枚标签：视图编号（「文件」是 `None`）和名字。
type Tab = (Option<String>, String);

#[derive(Clone, Copy)]
pub(super) struct TabSignals {
    tabs: Signal<Vec<Tab>>,
    active: Signal<Option<String>>,
}

impl TabSignals {
    pub(super) fn new(model: &ShellViewModel) -> Self {
        Self {
            tabs: signal(tabs(model)),
            active: signal(active(model)),
        }
    }

    pub(super) fn write(&self, model: &ShellViewModel) {
        self.tabs.try_set_if_changed(tabs(model));
        self.active.try_set_if_changed(active(model));
    }
}

fn tabs(model: &ShellViewModel) -> Vec<Tab> {
    let views = model.library_views.tabs();
    if views.is_empty() {
        return Vec::new();
    }
    std::iter::once((None, "文件".to_string()))
        .chain(views.into_iter().map(|(id, label)| (Some(id), label)))
        .collect()
}

fn active(model: &ShellViewModel) -> Option<String> {
    model.library_views.view().map(|view| view.id.clone())
}

/// 标签行。选中的标签再点一次，从打开的一组回到全部组。
pub(super) fn library_tabs(signals: TabSignals) -> AnyView {
    let TabSignals { tabs, active } = signals;
    let mut strip = SegmentedControl::new()
        .label("浏览方式")
        .chrome(SelectionChrome::Tabs);
    strip.style.control_height = None;
    {
        let layout = std::sync::Arc::make_mut(&mut strip.style.layout);
        layout.width = Some(LengthSpec::Fill);
        layout.min_width = Some(LengthSpec::Px(0.0));
        // 视图多、列窄时换行，不截断标签。
        layout.flex_wrap = nana_ui_core::FlexWrap::Wrap;
    }
    let options = each(tabs, Tab::clone, move |(id, label): Tab| {
        let key = id.as_deref().unwrap_or("files");
        let selected = id.clone();
        widget(SegmentedOption::new(label))
            .selected(move || active.with(|active| *active == selected))
            .key(format!("library-tab-{}", style::key_part(key)))
            .on_cx(move |_, _: &SegmentedOptionChosen, cx| {
                cx.dispatch_program_all(ShellMessage::LibraryView(LibraryViewMessage::SelectView(
                    id.clone(),
                )));
            })
    });
    widget(strip)
        .visible(move || tabs.with(|tabs| !tabs.is_empty()))
        .children((options,))
        .key("library-tabs")
        .into_any()
}
