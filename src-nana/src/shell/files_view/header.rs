//! 标题栏里属于文件页的两块：左边是位置，右边是工具条（`toolbar.rs`）。不在文件列表时都藏起来。
//!
//! 位置是面包屑；分类视图和智能文件夹只有一枚标题，后面跟一句说明。放不下时上级目录先截断，
//! 现在这一级最后截断。
//!
//! 常驻：两块跟着标题栏只建一次。说明和各工具按字段绑定；面包屑是带键的 `each`，每一级按「路径 + 文字」认。

use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{AnyView, IntoView, Signal, css, each, signal, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, Chip, ChipDismissed, LengthSpec, NodeStyle, SemanticColorRole, Stack,
};

use super::super::files::{FileContext, FilesMessage};
use super::super::inspect::search::FilterList;
use super::super::title_bar::TOGGLE_ROOM;
use super::super::view_part_primary::RouteKey;
use super::super::workspace::{LibraryCategory, WorkspacePanel};
use super::super::{InspectMessage, ShellMessage, ShellViewModel, kind_view};
use super::bind::StyleField;
use super::file_message;
use super::style::{self, ButtonLook, Height, Inset};
use super::toolbar::{self, ToolbarSignals};
use crate::theme_map::tiers;
use nana_ui_core::{ControlSize, SpacingStep};

/// 一枚面包屑：文字、组装键，以及点了去哪个目录（分类视图的标题点不了）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Crumb {
    label: String,
    key: String,
    target: Option<String>,
    /// 现在就在这一级。
    current: bool,
}

/// 头部的常驻信号。
#[derive(Clone, Copy)]
pub(in crate::shell) struct HeaderSignals {
    /// 分类视图和智能文件夹的说明，空时不占位。
    subline: Signal<String>,
    crumbs: Signal<Vec<Crumb>>,
    /// 筛选里的类型，各一枚能去掉的芯片。
    kinds: Signal<Vec<(String, String)>>,
    toolbar: ToolbarSignals,
    /// 主区正显示文件列表。
    shown: Signal<bool>,
    /// 位置前面空出的宽度：和主区左边对齐，窄时让出来。
    indent: Signal<f32>,
}

impl HeaderSignals {
    /// 在常驻作用域里建信号，初值是这一刻的投影。
    pub(in crate::shell) fn new(model: &ShellViewModel) -> Self {
        let ctx = FileContext::from_model(model);
        Self {
            subline: signal(subline(model, &ctx)),
            crumbs: signal(crumbs(model, &ctx)),
            kinds: signal(kind_view::filter_kinds(model)),
            toolbar: ToolbarSignals::new(model, &ctx),
            shown: signal(shown(model)),
            indent: signal(indent(model)),
        }
    }

    /// 写入投影，只写变了的。
    pub(in crate::shell) fn write(&self, model: &ShellViewModel) {
        let ctx = FileContext::from_model(model);
        self.subline.try_set_if_changed(subline(model, &ctx));
        self.crumbs.try_set_if_changed(crumbs(model, &ctx));
        self.kinds
            .try_set_if_changed(kind_view::filter_kinds(model));
        self.toolbar.write(model, &ctx);
        self.shown.try_set_if_changed(shown(model));
        self.indent.try_set_if_changed(indent(model));
    }
}

fn shown(model: &ShellViewModel) -> bool {
    RouteKey::of(model) == RouteKey::Files && !super::previewing(model)
}

/// 侧栏展开时，侧栏开关右边到主区内容左边的距离。
fn indent(model: &ShellViewModel) -> f32 {
    if model.workspace.sidebar_collapsed {
        0.0
    } else {
        (model.workspace.sidebar_width - TOGGLE_ROOM).max(0.0)
    }
}

fn subline(model: &ShellViewModel, ctx: &FileContext) -> String {
    if ctx.is_virtual() {
        virtual_subline(model, ctx)
    } else {
        String::new()
    }
}

/// 根目录加上每一级路径，都是同一种白底药丸。分类视图只有一枚不可点的标题。
fn crumbs(model: &ShellViewModel, ctx: &FileContext) -> Vec<Crumb> {
    if ctx.is_virtual() {
        return vec![Crumb {
            label: virtual_title(model),
            key: "file-crumb-root".into(),
            target: None,
            current: true,
        }];
    }
    let root = if ctx.trash { "回收站" } else { "根目录" };
    let mut crumbs = vec![Crumb {
        label: root.into(),
        key: "file-crumb-root".into(),
        target: Some(String::new()),
        current: false,
    }];
    let mut cursor = String::new();
    for segment in model
        .files
        .current_path
        .split('/')
        .filter(|segment| !segment.is_empty())
    {
        cursor = if cursor.is_empty() {
            segment.to_string()
        } else {
            format!("{cursor}/{segment}")
        };
        let key = format!("file-crumb-{}", cursor.replace('/', "\u{2215}"));
        crumbs.push(Crumb {
            label: segment.to_string(),
            key,
            target: Some(cursor.clone()),
            current: false,
        });
    }
    if let Some(group) = model.library_views.opened() {
        crumbs.push(Crumb {
            label: group.label.clone(),
            key: "file-crumb-group".into(),
            target: None,
            current: false,
        });
    }
    if let Some(last) = crumbs.last_mut() {
        last.current = true;
    }
    crumbs
}

/// 工具条，放在标题栏右边。
pub(in crate::shell) fn tools(signals: HeaderSignals) -> AnyView {
    widget(Stack::row(0.0).align(AlignSpec::Center))
        .visible(signals.shown)
        .children((toolbar::toolbar(signals.toolbar),))
        .key("file-tools")
        .into_any()
}

/// 面包屑和分类视图的说明，排在一行里，放在标题栏左边。
pub(in crate::shell) fn location(signals: HeaderSignals) -> AnyView {
    let subline = signals.subline;
    let breadcrumbs = each(signals.crumbs, Crumb::clone, crumb)
        .horizontal(tiers::space_px(SpacingStep::Xxs))
        .css(css! { flex-shrink: 1; min-width: 0; align-items: center; gap: theme(space-xxs); })
        .key("file-breadcrumbs");
    // 先让出空出的宽度，再截断面包屑。
    let indent = signals.indent;
    let spacer = widget(spacer(indent.get_untracked()))
        .prop::<NodeStyle, StyleField>(move || spacer(indent.get()).node_style());
    widget(
        style::row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .grow(1.0)
            .shrink(1.0)
            .min_width(LengthSpec::Px(0.0)),
    )
    .visible(signals.shown)
    .children((
        spacer,
        breadcrumbs,
        widget(style::small_muted(subline.get_untracked()).truncating())
            .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || subline.get())
            .key("file-location-subline"),
        each(signals.kinds, Clone::clone, kind_chip)
            .horizontal(tiers::space_px(SpacingStep::Xs))
            .css(css! { flex-shrink: 0; align-items: center; gap: theme(space-xs); })
            .key("file-location-kinds"),
    ))
    .key("file-location")
    .into_any()
}

/// 「类型：番剧」，点叉去掉这个条件。
fn kind_chip((id, label): (String, String)) -> AnyView {
    widget(
        Chip::new(format!("类型：{label}"))
            .dismissible(true)
            .close_label(format!("不再只看{label}")),
    )
    .key(format!("file-location-kind-{}", style::key_part(&id)))
    .on_cx(move |_, _: &ChipDismissed, cx| {
        cx.dispatch_program_all(ShellMessage::Inspect(InspectMessage::ToggleFilter {
            key: FilterList::Kinds,
            value: id.clone(),
        }));
    })
    .into_any()
}

/// 面包屑前面的空位，和主区左边对齐。
fn spacer(width: f32) -> Stack {
    Stack::row(0.0)
        .width(LengthSpec::Px(width))
        .min_width(LengthSpec::Px(0.0))
        .grow(0.0)
        .shrink(1_000_000.0)
}

/// 面包屑项：小号控件高，上级目录弱化色，现在这一级是正文色，单行截断。
fn crumb(crumb: Crumb) -> AnyView {
    let look = ButtonLook {
        height: Height::Control(ControlSize::Small),
        padding_x: Inset::Step(SpacingStep::Md),
        foreground: if crumb.current {
            SemanticColorRole::Text
        } else {
            SemanticColorRole::Muted
        },
        ..ButtonLook::TOOLBAR
    };
    let mut button = style::styled_button(crumb.label, None, look).disabled(crumb.target.is_none());
    if crumb.target.is_none() {
        // 分类标题点不了，但不是停用的样子。
        button.style.interaction.disabled.foreground = Some(SemanticColorRole::Text);
    }
    {
        let layout = std::sync::Arc::make_mut(&mut button.style.layout);
        layout.flex_shrink = Some(if crumb.current { 1.0 } else { 8.0 });
        layout.min_width = Some(LengthSpec::Px(if crumb.current { 48.0 } else { 24.0 }));
    }
    let mut node = widget(button).key(crumb.key);
    if let Some(target) = crumb.target {
        node = node.on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(file_message(FilesMessage::OpenPath(target.clone())))
        });
    }
    node.into_any()
}

/// 智能文件夹名（子级也认得，见 `SidebarState::smart_title`）或分类名。
fn virtual_title(model: &ShellViewModel) -> String {
    if model.workspace.panel == WorkspacePanel::SmartFolder {
        return model.sidebar.smart_title();
    }
    category_label(model.workspace.library_category)
        .unwrap_or("分类视图")
        .to_string()
}

/// 虚拟视图的说明行：智能文件夹是查询结果的摘要（查回来以前为空），分类视图是条目说明。
fn virtual_subline(model: &ShellViewModel, ctx: &FileContext) -> String {
    if model.workspace.panel == WorkspacePanel::SmartFolder {
        if model.sidebar.filter_view().is_some() {
            return kind_view::filter_subline(model);
        }
        return model.sidebar.smart_summary();
    }
    let files = &model.files;
    let count = if ctx.category_virtual {
        files.category_rows.len()
    } else {
        files.rows.len()
    };
    match model.workspace.library_category {
        LibraryCategory::All => String::new(),
        LibraryCategory::Recent => format!("按最近访问时间排序，共 {count} 项。"),
        category => format!(
            "{}共 {count} 项。",
            category_label(category).unwrap_or("分类视图")
        ),
    }
}

fn category_label(category: LibraryCategory) -> Option<&'static str> {
    match category {
        LibraryCategory::All => None,
        LibraryCategory::Uncategorized => Some("未分类"),
        LibraryCategory::Untagged => Some("未标签"),
        LibraryCategory::Recent => Some("最近使用"),
    }
}
