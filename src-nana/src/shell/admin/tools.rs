//! 拓展页：左侧插件工具导航和右侧工具页，下面是插件管理面板。
//!
//! 有工具页时先画两栏（导航 180–240 宽，页面占余下宽度，
//! 最小高 520），再画「文件系统与插件」。插件清单只声明工具页，内置的 API Playground、文件导入和
//! Eagle 导入画原生页面；别的工具页在页头下面画插件自带的界面，没有时写说明。
//!
//! 页面只建一次，只读 [`ToolsSignals`]：导航是 NanaUI 的 `List`，每个工具页一行 `ListItem`，按工具页 id
//! 做键，选中态是绑定；右侧按当前工具页
//! 的种类换内容（原生页面的输入框和按钮在各自的页面里绑定），没有内置页面的工具页的说明随工具页一起换。

use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, css, dynamic, each, signal, watch_effect, widget,
};
use nana_ui::runtime::{Activate, AlignSpec, LengthSpec, List, ListItem, Stack};
use nana_ui_core::{
    GridTrack, RadiusTier, SemanticColorRole as Role, SpacingStep, TextWeight, TypeRole,
};

use super::super::plugin_ui::{self, SurfaceView, UiPlace};
use super::super::{ShellMessage, ShellViewModel};
use super::api::view::PlaygroundSignals;
use super::marks;
use super::plugins_state::PluginPanelSignals;
use super::style::{self, Edge, Gap, column, inset, label, pad, wrapping};
use super::support::{self, TOOL_API_PLAYGROUND};
use super::tool_native::ImportSignals;
use super::{AdminMessage, ToolPageEntry};
use crate::theme_map::tiers;

/// 右侧工具页显示哪一种内容。原生页面按页面 id 区分，第三方页面带着它的说明。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ToolPageKind {
    None,
    Playground,
    Native(String),
    Foreign(ToolPageEntry),
}

/// 导航里的一个工具页。整行是它的身份：文字变了这一项重建。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ToolTab {
    pub id: String,
    pub label: String,
    /// 说明，空时用插件名。
    pub description: String,
}

/// 拓展页工具区要显示的东西。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ToolsView {
    pub tabs: Vec<ToolTab>,
    /// 选中的工具页：选中的 id 对不上时是第一个。
    pub active: Option<String>,
    pub page: ToolPageKind,
}

impl ToolsView {
    /// 从 ViewModel 取工具区的投影，取舍和旧视图一致。
    pub(crate) fn project(model: &ShellViewModel) -> Self {
        let active = active_page(model);
        // 同一个 id 只留第一个：节点键按 id 取，重复了挂不上。
        let mut seen = std::collections::HashSet::new();
        Self {
            tabs: model
                .admin
                .tool_pages
                .iter()
                .filter(|page| seen.insert(page.id.as_str()))
                .map(|page| ToolTab {
                    id: page.id.clone(),
                    label: page.label.clone(),
                    description: if page.description.trim().is_empty() {
                        page.plugin_name.clone()
                    } else {
                        page.description.clone()
                    },
                })
                .collect(),
            active: active.map(|page| page.id.clone()),
            page: match active {
                Some(page) if page.id == TOOL_API_PLAYGROUND => ToolPageKind::Playground,
                Some(page) if support::is_builtin_tool_page(&page.id) => {
                    ToolPageKind::Native(page.id.clone())
                }
                Some(page) => ToolPageKind::Foreign(page.clone()),
                None => ToolPageKind::None,
            },
        }
    }
}

/// 拓展页的信号：工具区、API Playground 和内置导入页各一份，插件管理面板和设置页共用另一份。
#[derive(Clone, Copy)]
pub(crate) struct ToolsSignals {
    pub(crate) tabs: Signal<Vec<ToolTab>>,
    pub(crate) active: Signal<Option<String>>,
    pub(crate) page: Signal<ToolPageKind>,
    pub(crate) playground: PlaygroundSignals,
    pub(crate) import: ImportSignals,
    /// 插件给当前工具页画的界面。
    pub(crate) surfaces: Signal<Vec<SurfaceView>>,
    /// 一个界面都没有时的说明。
    pub(crate) missing: Signal<String>,
}

impl ToolsSignals {
    /// 空的信号，进路由之前由同步写入第一份投影。
    pub(crate) fn new() -> Self {
        Self {
            tabs: signal(Vec::new()),
            active: signal(None),
            page: signal(ToolPageKind::None),
            playground: PlaygroundSignals::new(),
            import: ImportSignals::new(),
            surfaces: signal(Vec::new()),
            missing: signal(String::new()),
        }
    }

    /// 写入工具区和当前工具页的投影。不显示的原生页面不算。
    pub(crate) fn write(&self, model: &ShellViewModel) {
        let view = ToolsView::project(model);
        match &view.page {
            ToolPageKind::Playground => self.playground.write(model),
            ToolPageKind::Native(id) => self.import.write(model, id),
            ToolPageKind::None | ToolPageKind::Foreign(_) => {}
        }
        let surfaces = match &view.page {
            ToolPageKind::Foreign(page) => {
                let problem = model.admin.plugin_uis.problem(&page.plugin_id);
                self.missing.try_set_if_changed(problem.map_or_else(
                    || "插件没有给这个工具页画界面。".to_string(),
                    |problem| format!("插件自带的界面没有装上：{problem}"),
                ));
                tool_surfaces(model, page)
            }
            _ => Vec::new(),
        };
        self.surfaces.try_set_if_changed(surfaces);
        self.tabs.try_set_if_changed(view.tabs);
        self.active.try_set_if_changed(view.active);
        self.page.try_set_if_changed(view.page);
    }
}

/// 整个拓展页：工具区和插件管理，间距 `Xxl`。没有工具页时工具区不占布局。
pub(crate) fn extensions_page(signals: ToolsSignals, plugins: PluginPanelSignals) -> AnyView {
    let tabs = signals.tabs;
    let body = (
        tools(signals).visible(move || tabs.with(|tabs| !tabs.is_empty())),
        widget(
            Stack::column(0.0)
                .with_layout(|layout| layout.min_height = Some(LengthSpec::Px(420.0))),
        )
        .children((super::plugins_view::manager_panel(
            plugins,
            &super::plugins_view::EXTENSIONS_COPY,
        ),)),
    );
    widget(column(SpacingStep::Xxl))
        .children(body)
        .key("admin-extensions")
        .into_any()
}

/// 工具区：两栏网格，最小高 520。
fn tools(signals: ToolsSignals) -> nana_ui::runtime::view::El<Stack, (AnyView, AnyView)> {
    let grid = Stack::from_layout(nana_ui_core::LayoutStyle::default()).with_layout(|layout| {
        layout.display = Some(nana_ui_core::DisplaySpec::Grid);
        layout.grid.columns = Some(vec![
            style::capped(180.0, 240.0),
            GridTrack::MinMax {
                min_px: 0.0,
                fr: 1.0,
                max_px: None,
            },
        ]);
        tiers::gap(layout, SpacingStep::Xl);
        layout.width = Some(LengthSpec::Fill);
        layout.min_height = Some(LengthSpec::Px(520.0));
        layout.align_items = AlignSpec::Stretch;
    });
    widget(grid)
        .children((nav(signals), page_frame(signals)))
        .key("admin-tool-workbench")
}

/// 左侧导航：`bg-elev` 底、md 圆角、内边距 `Xxl`、间距 `Md`；工具页是一列 NanaUI 列表行，按 id 做键。
fn nav(signals: ToolsSignals) -> AnyView {
    let active = signals.active;
    let tabs = widget(List::new().label("插件工具")).children((nana_ui::runtime::view::each(
        signals.tabs,
        ToolTab::clone,
        move |tab: ToolTab| tool_tab(tab, active),
    ),));
    widget(
        inset(column(SpacingStep::Md), SpacingStep::Xxl)
            .surface(Role::Surface)
            .radius(RadiusTier::Md),
    )
    .children((
        widget(style::eyebrow_text("插件工具")).key("admin-tool-nav-eyebrow"),
        tabs,
    ))
    .key("admin-tool-nav")
    .into_any()
}

/// 导航里的一个工具：NanaUI 的 `ListItem`，名称下面一行弱色说明，行高随内容；选中态绑在当前工具页上。
/// 行的身份是工具页 id，文字随建行时的工具页。
fn tool_tab(page: ToolTab, active: Signal<Option<String>>) -> AnyView {
    let tid = style::key_part(&page.id);
    let id = page.id.clone();
    let content = widget(
        Stack::column(0.0)
            .gap_step(SpacingStep::Xs)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        widget(wrapping(label(
            page.label.clone(),
            TypeRole::Body,
            TextWeight::Bold,
            Role::Text,
        )))
        .key(format!("admin-tool-{tid}")),
        widget(wrapping(style::label_lh(
            page.description.clone(),
            TypeRole::Meta,
            TextWeight::Regular,
            Role::Muted,
            1.35,
        )))
        .key(format!("admin-tool-desc-{tid}")),
    ));
    let page_id = page.id.clone();
    widget(ListItem::new(page.label.clone()).auto_height(true))
        .selected(move || active.with(|active| active.as_deref() == Some(id.as_str())))
        .content(content)
        .key(format!("admin-tool-tab-{tid}"))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(ShellMessage::Admin(AdminMessage::SelectToolPage(
                page_id.clone(),
            )));
        })
        .into_any()
}

/// 当前选中的工具页：选中的 id 对不上时是第一个。
pub(crate) fn active_page(model: &ShellViewModel) -> Option<&ToolPageEntry> {
    model
        .admin
        .tool_pages
        .iter()
        .find(|page| Some(page.id.as_str()) == model.admin.active_tool_page_id.as_deref())
        .or(model.admin.tool_pages.first())
}

/// 右侧页面框：`bg-elev` 底、md 圆角、裁切溢出。里面按工具页的种类换内容，
/// 换内容的容器排版和 `Stack::fill_column(0)` 相同，内容和直接放在框里一样占满。
fn page_frame(signals: ToolsSignals) -> AnyView {
    let body = dynamic(signals.page, move |page: &ToolPageKind| match page {
        ToolPageKind::Playground => super::api::view::playground(signals.playground),
        ToolPageKind::Native(id) => super::tool_native::import_page(id, signals.import),
        ToolPageKind::Foreign(page) => foreign_page(page, signals),
        ToolPageKind::None => widget(column(Gap::None)).into_any(),
    })
    .css(css! { height: 100%; min-height: 0; flex-grow: 1; flex-shrink: 1; });
    widget(
        Stack::fill_column(0.0)
            .surface(Role::Surface)
            .radius(RadiusTier::Md)
            .with_layout(|layout| {
                layout.overflow_x = nana_ui_core::OverflowSpec::Hidden;
                layout.overflow_y = nana_ui_core::OverflowSpec::Hidden;
                layout.height = Some(LengthSpec::Fill);
            }),
    )
    .children((body,))
    .key("admin-tool-page")
    .into_any()
}

/// 这一页开着的插件界面，按声明的次序。
fn tool_surfaces(model: &ShellViewModel, page: &ToolPageEntry) -> Vec<SurfaceView> {
    let uis = model.admin.plugin_uis.tools(&page.plugin_id, &page.id);
    uis.iter()
        .filter_map(|ui| model.plugin_ui.surface(&UiPlace::Tool(ui.stamp)))
        .collect()
}

/// 宿主没有内置的工具页：页头下面是插件自带的界面，一个都没有时说明原因。
fn foreign_page(page: &ToolPageEntry, signals: ToolsSignals) -> AnyView {
    let (surfaces, missing) = (signals.surfaces, signals.missing);
    let mut header = vec![
        widget(style::eyebrow_text(&page.plugin_name))
            .key(format!(
                "admin-foreign-tool-eyebrow-{}",
                style::key_part(&page.id)
            ))
            .into_any(),
        widget(pad(column(Gap::None), &[Edge::Top], SpacingStep::Xs))
            .children((widget(style::label_lh(
                page.label.clone(),
                TypeRole::Display,
                TextWeight::Bold,
                Role::Text,
                1.25,
            ))
            .key(format!(
                "admin-foreign-tool-title-{}",
                style::key_part(&page.id)
            )),))
            .into_any(),
    ];
    if !page.description.trim().is_empty() {
        header.push(
            widget(pad(column(Gap::None), &[Edge::Top], SpacingStep::Md))
                .children((widget(wrapping(label(
                    page.description.clone(),
                    TypeRole::Body,
                    TextWeight::Regular,
                    Role::Muted,
                ))),))
                .into_any(),
        );
    }
    let notice = marks::notice(move || missing.get(), false, "admin-foreign-tool-notice")
        .visible(move || surfaces.with(Vec::is_empty))
        .into_any();
    let body = each(surfaces, SurfaceView::key, move |first: SurfaceView| {
        let key = first.key();
        let shown = signal(Some(first));
        watch_effect(move || {
            let current = surfaces.with(|surfaces| {
                let mut all = surfaces.iter();
                all.find(|surface| surface.key() == key).cloned()
            });
            shown.set_if_changed(current);
        });
        plugin_ui::surface(shown, false, "admin-tool-plugin-ui", None, || {
            marks::notice(
                "这个界面画不出来，原因见系统日志。",
                true,
                "admin-tool-plugin-broken",
            )
            .into_any()
        })
    })
    .css(css! { gap: theme(space-xxl); });
    widget(inset(column(SpacingStep::Xxl), SpacingStep::PageTight))
        .children((widget(column(Gap::None)).children(header), notice, body))
        .key(format!("admin-foreign-tool-{}", style::key_part(&page.id)))
        .into_any()
}
