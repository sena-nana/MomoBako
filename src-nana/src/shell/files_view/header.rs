//! 文件卡片头部：左边是位置，右边是工具条（`toolbar.rs`），放得下时只占一行。
//!
//! 位置是面包屑药丸；分类视图和智能文件夹只有一枚标题，后面跟一句说明。两边一行放不下时工具条整条
//! 换到下一行，不把面包屑挤断。
//!
//! 常驻：头部只建一次。说明和各工具按字段绑定；面包屑是带键的 `each`，每一级按「路径 + 文字」认。

use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{AnyView, IntoView, Signal, css, each, signal, widget};
use nana_ui::runtime::{Activate, AlignSpec, JustifySpec, LengthSpec, SemanticColorRole, Stack};

use super::super::ShellViewModel;
use super::super::files::{FileContext, FilesMessage};
use super::super::workspace::{LibraryCategory, WorkspacePanel};
use super::file_message;
use super::library_tabs::{TabSignals, library_tabs};
use super::style::{self, ButtonLook, Height};
use super::toolbar::{self, ToolbarSignals};
use crate::theme_map::tiers::{self, Edge};
use nana_ui_core::{ControlSize, SpacingStep, TextWeight};

/// 一枚面包屑：文字、组装键，以及点了去哪个目录（分类视图的标题点不了）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Crumb {
    label: String,
    key: String,
    target: Option<String>,
}

/// 头部的常驻信号。
#[derive(Clone, Copy)]
pub(super) struct HeaderSignals {
    /// 分类视图和智能文件夹的说明，空时不占位。
    subline: Signal<String>,
    crumbs: Signal<Vec<Crumb>>,
    toolbar: ToolbarSignals,
    tabs: TabSignals,
}

impl HeaderSignals {
    /// 在常驻作用域里建信号，初值是这一刻的投影。
    pub(super) fn new(model: &ShellViewModel) -> Self {
        let ctx = FileContext::from_model(model);
        Self {
            subline: signal(subline(model, &ctx)),
            crumbs: signal(crumbs(model, &ctx)),
            toolbar: ToolbarSignals::new(model, &ctx),
            tabs: TabSignals::new(model),
        }
    }

    /// 写入投影，只写变了的。
    pub(super) fn write(&self, model: &ShellViewModel) {
        let ctx = FileContext::from_model(model);
        self.subline.try_set_if_changed(subline(model, &ctx));
        self.crumbs.try_set_if_changed(crumbs(model, &ctx));
        self.toolbar.write(model, &ctx);
        self.tabs.write(model);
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
        }];
    }
    let root = if ctx.trash { "回收站" } else { "根目录" };
    let mut crumbs = vec![Crumb {
        label: root.into(),
        key: "file-crumb-root".into(),
        target: Some(String::new()),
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
        });
    }
    if let Some(group) = model.library_views.opened() {
        crumbs.push(Crumb {
            label: group.label.clone(),
            key: "file-crumb-group".into(),
            target: None,
        });
    }
    crumbs
}

/// 头部：左边位置、右边工具条，下边一条发丝线。左右留 `PageTight`，上下留 `Lg`。
pub(super) fn header(signals: HeaderSignals) -> AnyView {
    let row = Stack::bar(0.0)
        .gap_theme(SpacingStep::Lg)
        .align(AlignSpec::Center)
        .justify(JustifySpec::SpaceBetween)
        .with_layout(|layout| {
            tiers::padding(layout, &Edge::X, SpacingStep::PageTight);
            tiers::padding(layout, &Edge::Y, SpacingStep::Lg);
            tiers::row_gap(layout, SpacingStep::Md);
        })
        .wrap(true);
    widget(style::bottom_rule(row))
        .children((
            location(signals),
            toolbar::toolbar(signals.toolbar),
            library_tabs(signals.tabs),
        ))
        .key("file-browser-header")
        .into_any()
}

/// 面包屑和分类视图的说明，排在一行里。
fn location(signals: HeaderSignals) -> AnyView {
    let subline = signals.subline;
    let breadcrumbs = each(signals.crumbs, Crumb::clone, crumb)
        .horizontal(tiers::space_px(SpacingStep::Xs))
        .css(css! { flex-wrap: wrap; gap: theme(space-xs); })
        .key("file-breadcrumbs");
    widget(
        style::row(SpacingStep::Lg)
            .align(AlignSpec::Center)
            .grow(1.0)
            .shrink(1.0)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        breadcrumbs,
        widget(style::text(
            subline.get_untracked(),
            12.0,
            TextWeight::Regular,
            SemanticColorRole::Muted,
            18.6,
        ))
        .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || subline.get())
        .key("file-location-subline"),
    ))
    .key("file-location")
    .into_any()
}

/// 面包屑项：小号控件高、左右取控件内边距档、白底、弱化色 14px/500，单行不折。
fn crumb(crumb: Crumb) -> AnyView {
    let look = ButtonLook {
        height: Height::Control(ControlSize::Small),
        background: Some(SemanticColorRole::Background),
        hover: Some(SemanticColorRole::Hover),
        foreground: SemanticColorRole::Muted,
        ..ButtonLook::TOOLBAR
    };
    let button = style::styled_button(crumb.label, None, look).disabled(crumb.target.is_none());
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
