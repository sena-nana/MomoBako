//! 文件页最上面的标题和一句话：「夏日企划」，「128 项，按 添加时间 排成 瀑布流」。
//!
//! 排序和布局是句子里的两个词，点了展开菜单；上级目录、清空记录、还原和清空回收站也写在这一句里。
//! 类型条件跟在后面，点叉去掉。库类型视图的标签和标题排在同一行。放不下时整句换行。
//!
//! 常驻：只建一次，按字段绑定；上级目录是带键的 `each`。

use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{AnyView, IntoView, Signal, css, each, signal, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, Chip, ChipDismissed, JustifySpec, LengthSpec, SemanticColorRole, Text,
    Toolbar,
};
use nana_ui_core::{SpacingStep, TextWeight};

use super::super::files::{FileContext, FilesMessage};
use super::super::inspect::search::FilterList;
use super::super::library_views::{ViewBody, words};
use super::super::workspace::{LibraryCategory, WorkspacePanel};
use super::super::{InspectMessage, ShellMessage, ShellViewModel, kind_view};
use super::file_message;
use super::library_tabs::{self, TabSignals};
use super::style;
use super::toolbar::{self, ArrangeSignals};
use crate::theme_map::tiers::{self, Edge};

/// 标题 26px，行高 34px。主题没有这一档，照写像素。
const TITLE_SIZE: f32 = 26.0;
const TITLE_LINE: f32 = 34.0;

/// 句子里的一个上级目录。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Parent {
    label: String,
    key: String,
    target: String,
    first: bool,
}

/// 句子里除排序和布局以外的字。
#[derive(Clone, Debug, Default, PartialEq)]
struct Sentence {
    title: String,
    /// 有多少、是什么：「128 项」。读取中为空。
    count: String,
    /// 能换排序时写「按 名称 排成」，不能换时直接写「排成」。
    sorted: bool,
    /// 库类型视图没读完整，可以再读一次。
    retry: bool,
}

/// 头部的常驻信号。
#[derive(Clone, Copy)]
pub(super) struct HeaderSignals {
    sentence: Signal<Sentence>,
    parents: Signal<Vec<Parent>>,
    /// 筛选里的类型，各一枚能去掉的芯片。
    kinds: Signal<Vec<(String, String)>>,
    arrange: ArrangeSignals,
    tabs: TabSignals,
}

impl HeaderSignals {
    /// 在常驻作用域里建信号，初值是这一刻的投影。
    pub(super) fn new(model: &ShellViewModel) -> Self {
        let ctx = FileContext::from_model(model);
        Self {
            sentence: signal(sentence(model, &ctx)),
            parents: signal(parents(model, &ctx)),
            kinds: signal(kind_view::filter_kinds(model)),
            arrange: ArrangeSignals::new(model, &ctx),
            tabs: TabSignals::new(model),
        }
    }

    /// 写入投影，只写变了的。
    pub(super) fn write(&self, model: &ShellViewModel) {
        let ctx = FileContext::from_model(model);
        self.sentence.try_set_if_changed(sentence(model, &ctx));
        self.parents.try_set_if_changed(parents(model, &ctx));
        self.kinds
            .try_set_if_changed(kind_view::filter_kinds(model));
        self.arrange.write(model, &ctx);
        self.tabs.write(model);
    }
}

fn sentence(model: &ShellViewModel, ctx: &FileContext) -> Sentence {
    Sentence {
        title: title(model, ctx),
        count: count(model, ctx),
        sorted: toolbar::sortable(model, ctx),
        retry: model.library_views.partial_error().is_some(),
    }
}

/// 现在在哪：打开的一组、智能文件夹、分类或文件夹的名字。
fn title(model: &ShellViewModel, ctx: &FileContext) -> String {
    if ctx.is_virtual() {
        if model.workspace.panel == WorkspacePanel::SmartFolder {
            return model.sidebar.smart_title();
        }
        return match model.workspace.library_category {
            LibraryCategory::All => "分类视图",
            LibraryCategory::Uncategorized => "未分类",
            LibraryCategory::Untagged => "未标签",
            LibraryCategory::Recent => "最近使用",
        }
        .to_string();
    }
    if let Some(group) = model.library_views.opened() {
        return group.label.clone();
    }
    let folder = model.files.current_path.rsplit('/').next();
    folder
        .filter(|name| !name.is_empty())
        .map_or_else(|| root_name(ctx).to_string(), str::to_string)
}

fn root_name(ctx: &FileContext) -> &'static str {
    if ctx.trash { "回收站" } else { "全部" }
}

/// 上面几级目录。顶层文件夹的上一级就在侧栏里，不写；打开一组时，所在的文件夹也算上一级。
fn parents(model: &ShellViewModel, ctx: &FileContext) -> Vec<Parent> {
    if ctx.is_virtual() {
        return Vec::new();
    }
    let segments = model
        .files
        .current_path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    let grouped = model.library_views.opened().is_some();
    let above = if grouped {
        segments.len()
    } else {
        segments.len().saturating_sub(1)
    };
    let mut parents = Vec::new();
    if (ctx.trash && !segments.is_empty()) || (grouped && segments.is_empty()) {
        parents.push(Parent {
            label: root_name(ctx).into(),
            key: "file-crumb-root".into(),
            target: String::new(),
            first: true,
        });
    }
    for depth in 1..=above {
        let target = segments[..depth].join("/");
        parents.push(Parent {
            label: segments[depth - 1].to_string(),
            key: format!("file-crumb-{}", target.replace('/', "\u{2215}")),
            first: parents.is_empty(),
            target,
        });
    }
    parents
}

/// 有多少项。智能文件夹带着条件，库类型视图写自己的一句，读取中为空。
fn count(model: &ShellViewModel, ctx: &FileContext) -> String {
    let files = &model.files;
    if model.workspace.panel == WorkspacePanel::SmartFolder {
        if model.sidebar.smart_loading {
            return String::new();
        }
        if model.sidebar.filter_view().is_some() {
            return kind_view::filter_subline(model);
        }
        return model.sidebar.smart_summary();
    }
    if files.loading || !files.error.is_empty() {
        return String::new();
    }
    if let Some(text) = library_text(model) {
        return text;
    }
    let shown = files.listed_rows(ctx).len();
    if ctx.is_virtual() {
        return match model.workspace.library_category {
            LibraryCategory::Recent => format!("{shown} 项，最近访问的在前"),
            _ => format!("{shown} 项"),
        };
    }
    format!("{} 项", files.total_entries.max(shown))
}

/// 库类型视图的一句话：封面视图和时间线写总数和缺字段的数目，文件列表写文件数。不在视图里时为 `None`。
fn library_text(model: &ShellViewModel) -> Option<String> {
    let views = &model.library_views;
    let (body, view) = (views.body()?, views.view()?);
    let kind = views.kind_id();
    if views.partial_error().is_some() {
        let shown = model.files.category_rows.len();
        let unread = shown < views.rows_total() && !matches!(body, ViewBody::Groups(_));
        return Some(if unread {
            let total = words::files(kind, views.rows_total());
            format!("只读出 {shown} / {total}")
        } else {
            "没能更新，显示的是上次的内容".into()
        });
    }
    Some(match body {
        ViewBody::Loading | ViewBody::Failed(_) => String::new(),
        ViewBody::Groups(groups) => words::footer(view, kind, Some(groups.len()), views.counts()),
        ViewBody::Timeline => words::footer(view, kind, None, views.counts()),
        ViewBody::Files => words::files(kind, views.rows_total()),
    })
}

/// 标题和句子。
pub(super) fn header(signals: HeaderSignals) -> AnyView {
    let sentence = signals.sentence;
    let read = move |pick: fn(&Sentence) -> String| move || sentence.with(pick);
    let mut title = style::text(
        sentence.with_untracked(|view| view.title.clone()),
        TITLE_SIZE,
        TextWeight::Bold,
        SemanticColorRole::Text,
        TITLE_LINE,
    )
    .truncating();
    {
        let layout = std::sync::Arc::make_mut(&mut title.style.layout);
        layout.min_width = Some(LengthSpec::Px(0.0));
        layout.flex_shrink = Some(1.0);
    }
    let first = widget(
        style::row(SpacingStep::Xxxl)
            .align(AlignSpec::Center)
            .justify(JustifySpec::SpaceBetween)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        widget(title)
            .prop::<String, fields::text::value>(read(|view| view.title.clone()))
            .key("file-heading"),
        library_tabs::library_tabs(signals.tabs),
    ));
    let parents = signals.parents;
    let nested = move || parents.with(|parents| !parents.is_empty());
    let place = widget(style::row(SpacingStep::Xs).align(AlignSpec::Center))
        .visible(nested)
        .children((
            widget(plain("在")),
            each(parents, Parent::clone, parent)
                .horizontal(tiers::space_px(SpacingStep::Xs))
                .css(css! { flex-wrap: wrap; align-items: center; gap: theme(space-xs); })
                .key("file-breadcrumbs"),
            widget(plain("里，")),
        ))
        .key("file-place");
    let before = |view: &Sentence| match (view.count.is_empty(), view.sorted) {
        (true, true) => "按".into(),
        (true, false) => "排成".into(),
        (false, true) => format!("{}，按", view.count),
        (false, false) => format!("{}，排成", view.count),
    };
    let row = style::row(SpacingStep::Xs)
        .wrap(true)
        .align(AlignSpec::Center)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
        .with_layout(|layout| tiers::row_gap(layout, SpacingStep::Xs));
    // 读屏把这一句里能点的词念成一组。里面有菜单，方向键留给它们，不做方向键焦点组。
    let line = widget(
        Toolbar::new()
            .chrome(false)
            .label("排列方式")
            .style(row.node_style()),
    )
    .children((
        place,
        widget(plain(""))
            .prop::<String, HiddenWhenEmpty<fields::text::value>>(read(before))
            .key("file-sentence"),
        toolbar::sort_menu(signals.arrange),
        widget(plain("排成"))
            .visible(move || sentence.with(|view| view.sorted))
            .key("file-sentence-layout"),
        toolbar::layout_menu(signals.arrange),
        style::text_action(
            "library-view-retry",
            || "重试".into(),
            SemanticColorRole::Accent,
            move || sentence.with(|view| view.retry.then_some(true)),
            || Some(file_message(FilesMessage::RetryLibraryView)),
        ),
        toolbar::place_actions(signals.arrange),
        each(signals.kinds, Clone::clone, kind_chip)
            .horizontal(tiers::space_px(SpacingStep::Xs))
            .css(css! { flex-shrink: 0; align-items: center; gap: theme(space-xs); })
            .key("file-location-kinds"),
    ))
    .key("file-toolbar");
    let frame = style::column(SpacingStep::Xs)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
        .grow(0.0)
        .shrink(0.0)
        .with_layout(|layout| {
            tiers::padding(layout, &Edge::X, super::grid::LIST_PADDING_STEP);
            tiers::padding(layout, &[Edge::Top], SpacingStep::Md);
        });
    widget(frame)
        .children((first, line))
        .key("file-header")
        .into_any()
}

/// 句子里不能点的字：14px 弱化色，单行。
fn plain(text: &str) -> Text {
    style::text(
        text,
        14.0,
        TextWeight::Regular,
        SemanticColorRole::Muted,
        14.0 * style::LINE_BODY,
    )
    .nowrap(true)
}

/// 一个上级目录，后面几级前面带斜线。
fn parent(parent: Parent) -> AnyView {
    let Parent {
        label,
        key,
        target,
        first,
    } = parent;
    widget(style::row(SpacingStep::Xs).align(AlignSpec::Center))
        .children((
            (!first).then(|| widget(plain("/"))),
            widget(style::word_button(label))
                .key(key)
                .on_cx(move |_, _: &Activate, cx| {
                    cx.dispatch_program_all(file_message(FilesMessage::OpenPath(target.clone())))
                }),
        ))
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
