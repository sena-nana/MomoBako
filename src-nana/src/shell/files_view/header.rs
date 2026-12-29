//! 文件页最上面的标题和一句话：「夏日企划」，「128 项，按 添加时间 排成 瀑布流」。
//!
//! 排序和布局是句子里的两个词，点了展开菜单；上级目录、清空记录、还原和清空回收站也写在这一句里。
//! 按条件看时标题照条件写，后面能把条件存成智能文件夹；
//! 刚收进来的一批、盯着哪个文件夹也接在这一句里（`watch_sentence.rs`）；
//! 打开智能文件夹时标题下先是它收什么（`smart_sentence.rs`）。库类型视图的标签和标题排在同一行。放不下时整句换行。
//!
//! 常驻：只建一次，按字段绑定；上级目录是带键的 `each`。

use nana_ui::icons_tabler::CHEVRON_LEFT;
use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{AnyView, IntoView, Signal, css, each, signal, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, JustifySpec, LengthSpec, SemanticColorRole, Stack, Toolbar,
};
use nana_ui_core::{ControlSize, SpacingStep, TextWeight};

use super::super::archive_page::{self, ArchiveMessage, Step, archive_message};
use super::super::collections;
use super::super::files::{FileContext, FilesMessage};
use super::super::gather::{GatherMessage, Outcome, gather_message};
use super::super::library_views::{ViewBody, words};
use super::super::workspace::{LibraryCategory, WorkspacePanel};
use super::super::{InspectMessage, ShellMessage, ShellViewModel, kind_view};
use super::cards::{known_in_sentence, sentence_choices};
use super::library_tabs::{self, TabSignals};
use super::place_heading::{self, PlaceSignals};
use super::smart_sentence::{self, SmartSignals};
use super::style;
use super::toolbar::{self, ArrangeSignals};
use super::watch_sentence::{self, WatchSignals};
use super::{file_message, round};
use crate::theme_map::tiers::{self, Edge};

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
    /// 顺序的方向，写在「排成」前面。只有智能文件夹写出来。
    direction: &'static str,
    /// 库类型视图没读完整，可以再读一次。
    retry: bool,
    /// 正在按条件看，可以存成智能文件夹。
    savable: bool,
    /// 在压缩包里，左边有「返回」。
    packed: bool,
    /// 停在密码页，只留「返回」。
    locked: bool,
    /// 刚收进来的一批，接在后面说，没有时为空串。
    gathered: String,
    /// 「库里有了」不在网格里写，动作接在这句后面。
    known: bool,
    /// 刚收进来的能撤。
    undoable: bool,
}

/// 头部的常驻信号。
#[derive(Clone, Copy)]
pub(super) struct HeaderSignals {
    sentence: Signal<Sentence>,
    parents: Signal<Vec<Parent>>,
    /// 压缩包里标题前面的几级。
    steps: Signal<Vec<Step>>,
    arrange: ArrangeSignals,
    tabs: TabSignals,
    smart: SmartSignals,
    watch: WatchSignals,
    /// 直接改的名字、说明和图标，里面的合集。
    place: PlaceSignals,
}

impl HeaderSignals {
    /// 在常驻作用域里建信号，初值是这一刻的投影。
    pub(super) fn new(model: &ShellViewModel) -> Self {
        let ctx = FileContext::from_model(model);
        Self {
            sentence: signal(sentence(model, &ctx)),
            parents: signal(parents(model, &ctx)),
            steps: signal(steps(model)),
            arrange: ArrangeSignals::new(model, &ctx),
            tabs: TabSignals::new(model),
            smart: SmartSignals::new(model),
            watch: WatchSignals::new(model),
            place: PlaceSignals::new(model),
        }
    }

    /// 写入投影，只写变了的。
    pub(super) fn write(&self, model: &ShellViewModel) {
        let ctx = FileContext::from_model(model);
        self.sentence.try_set_if_changed(sentence(model, &ctx));
        self.parents.try_set_if_changed(parents(model, &ctx));
        self.steps.try_set_if_changed(steps(model));
        self.arrange.write(model, &ctx);
        self.tabs.write(model);
        self.smart.write(model);
        self.watch.write(model);
        self.place.write(model);
    }
}

fn sentence(model: &ShellViewModel, ctx: &FileContext) -> Sentence {
    let plain = !ctx.is_virtual() && !ctx.trash && archive_page::inside(model).is_none();
    let gathered = model.gather.outcome_in(&model.files.current_path);
    let gathered = gathered.filter(|_| plain);
    Sentence {
        gathered: gathered.map(Outcome::sentence).unwrap_or_default(),
        known: known_in_sentence(model),
        undoable: gathered.is_some_and(|outcome| outcome.operation_id.is_some()),
        title: title(model, ctx),
        count: count(model, ctx),
        sorted: toolbar::sortable(model, ctx),
        direction: if smart_sentence::shown(model).is_some() {
            toolbar::sort(model).direction_text()
        } else {
            ""
        },
        retry: model.library_views.partial_error().is_some(),
        savable: model.workspace.panel == WorkspacePanel::SmartFolder
            && model.sidebar.filter_view().is_some()
            && collections::shown(model).is_none(),
        packed: archive_page::inside(model).is_some(),
        locked: archive_page::locked(model),
    }
}

/// 压缩包里标题前面的几级：包名和上面的文件夹。
fn steps(model: &ShellViewModel) -> Vec<Step> {
    let mut steps = archive_page::inside(model).map_or_else(Vec::new, archive_page::steps);
    steps.pop();
    steps
}

/// 现在在哪：打开的一组、智能文件夹、分类或文件夹的名字。
fn title(model: &ShellViewModel, ctx: &FileContext) -> String {
    if ctx.is_virtual() {
        if model.workspace.panel == WorkspacePanel::SmartFolder {
            return model.smart_view_title();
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
    if let Some(path) = archive_page::inside(model) {
        let last = archive_page::steps(path).pop();
        return last.map(|step| step.label).unwrap_or_default();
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
    // 压缩包里的几级写在标题上。
    if ctx.is_virtual() || archive_page::inside(model).is_some() {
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

/// 有多少项。库类型视图写自己的一句，读取中为空。
fn count(model: &ShellViewModel, ctx: &FileContext) -> String {
    let files = &model.files;
    if smart_sentence::shown(model).is_some() {
        // 改条件时照旧写上一次的，数出来再换。
        let result = model.sidebar.shown_result();
        return result.map_or_else(String::new, |result| {
            format!("现在有 {} 项{}", result.count, result.unread_note())
        });
    }
    if model.workspace.panel == WorkspacePanel::SmartFolder {
        if model.sidebar.smart_loading {
            return String::new();
        }
        let note = model.sidebar.shown_result();
        let note = note.map_or_else(String::new, |result| result.unread_note());
        return kind_view::filter_subline(model) + &note;
    }
    if files.loading || !files.error.is_empty() {
        return String::new();
    }
    if let Some(text) = archive_page::count_text(model) {
        return text;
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
    let unit = views.unit();
    if views.partial_error().is_some() {
        let shown = model.files.category_rows.len();
        let unread = shown < views.rows_total() && !matches!(body, ViewBody::Groups(_));
        return Some(if unread {
            let total = words::files(unit, views.rows_total());
            format!("只读出 {shown} / {total}")
        } else {
            "没能更新，显示的是上次的内容".into()
        });
    }
    Some(match body {
        ViewBody::Loading | ViewBody::Failed(_) => String::new(),
        ViewBody::Groups(groups) => words::footer(view, unit, Some(groups.len()), views.counts()),
        ViewBody::Timeline => words::footer(view, unit, None, views.counts()),
        ViewBody::Files => words::files(unit, views.rows_total()),
    })
}

/// 标题和句子。
pub(super) fn header(signals: HeaderSignals) -> AnyView {
    let sentence = signals.sentence;
    let watch = signals.watch;
    let read = move |pick: fn(&Sentence) -> String| move || sentence.with(pick);
    let mut title =
        style::page_title(sentence.with_untracked(|view| view.title.clone())).truncating();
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
        widget(
            style::row(SpacingStep::Md)
                .align(AlignSpec::Center)
                .min_width(LengthSpec::Px(0.0)),
        )
        .children((
            each(signals.steps, Step::clone, step)
                .horizontal(tiers::space_px(SpacingStep::Md))
                .css(css! { align-items: center; gap: theme(space-md); })
                .visible(move || signals.steps.with(|steps| !steps.is_empty()))
                .key("archive-steps"),
            widget(title)
                .prop::<String, fields::text::value>(read(|view| view.title.clone()))
                .visible(move || !signals.place.names())
                .key("file-heading"),
            place_heading::name_field(signals.place),
        )),
        library_tabs::library_tabs(signals.tabs),
    ));
    let parents = signals.parents;
    let nested = move || parents.with(|parents| !parents.is_empty());
    let place = widget(style::row(SpacingStep::Xs).align(AlignSpec::Center))
        .visible(nested)
        .children((
            widget(style::sentence("在")),
            each(parents, Parent::clone, parent)
                .horizontal(tiers::space_px(SpacingStep::Xs))
                .css(css! { flex-wrap: wrap; align-items: center; gap: theme(space-xs); })
                .key("file-breadcrumbs"),
            widget(style::sentence("里，")),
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
        widget(style::sentence(""))
            .prop::<String, HiddenWhenEmpty<fields::text::value>>(read(before))
            .key("file-sentence"),
        toolbar::sort_menu(signals.arrange),
        widget(style::sentence("排成"))
            .prop::<String, fields::text::value>(read(|view| format!("{}排成", view.direction)))
            .visible(move || sentence.with(|view| view.sorted))
            .key("file-sentence-layout"),
        style::tight(
            toolbar::layout_menu(signals.arrange),
            widget(style::full_stop())
                .visible(move || {
                    let more = sentence.with(|view| view.savable || !view.gathered.is_empty());
                    more || watch.told()
                })
                .key("file-sentence-end")
                .into_any(),
        ),
        style::text_action(
            "library-view-retry",
            || "重试".into(),
            SemanticColorRole::Accent,
            move || sentence.with(|view| view.retry.then_some(true)),
            || Some(file_message(FilesMessage::RetryLibraryView)),
        ),
        toolbar::place_actions(signals.arrange),
        style::word_action(
            "file-save-search",
            "存成智能文件夹",
            move || sentence.with(|view| view.savable.then_some(true)),
            || Some(ShellMessage::Inspect(InspectMessage::SaveAsSmartFolder)),
        ),
        watch_sentence::words(watch),
        (
            widget(style::sentence(""))
                .prop::<String, HiddenWhenEmpty<fields::text::value>>(read(|view| {
                    view.gathered.clone()
                }))
                .key("file-gathered"),
            sentence_choices(move || sentence.with(|view| view.known)),
            style::word_action(
                "file-gathered-undo",
                "撤销",
                move || sentence.with(|view| view.undoable.then_some(true)),
                || Some(gather_message(GatherMessage::Undo)),
            ),
        ),
    ))
    .key("file-toolbar");
    let shown = move || sentence.with(|view| !view.locked);
    let words = widget(
        style::column(SpacingStep::Xs)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0),
    )
    .visible(shown)
    .children((
        first,
        place_heading::note_field(signals.place),
        smart_sentence::smart_sentence(signals.smart),
        line,
    ));
    let back = round(CHEVRON_LEFT, "返回", ControlSize::Large)
        .visible(move || sentence.with(|view| view.packed))
        .key("archive-back")
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(archive_message(ArchiveMessage::Back));
        });
    let frame = style::row(SpacingStep::Xl)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
        .grow(0.0)
        .shrink(0.0)
        .with_layout(|layout| {
            tiers::padding(layout, &Edge::X, super::grid::LIST_PADDING_STEP);
            tiers::padding(layout, &[Edge::Top], SpacingStep::Md);
        });
    let frame = widget(frame)
        .children((back, place_heading::mark(signals.place), words))
        .key("file-header");
    let whole = Stack::column(0.0)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
        .grow(0.0)
        .shrink(0.0);
    widget(whole)
        .children((frame, place_heading::inner_collections(signals.place)))
        .into_any()
}

/// 压缩包里标题前面的一级：灰字，和标题一样大，点了去那里。
fn step(step: Step) -> AnyView {
    let look = style::ButtonLook {
        height: style::Height::Px(style::TITLE_LINE),
        padding_x: style::Inset::None,
        foreground: SemanticColorRole::Muted,
        hover: None,
        ..style::ButtonLook::TOOLBAR
    };
    let mut button = style::styled_button(step.label, None, look);
    let layout = std::sync::Arc::make_mut(&mut button.style.layout);
    layout.font_size = Some(style::TITLE_SIZE);
    layout.theme.font_size = None;
    crate::theme_map::control_weight(layout, TextWeight::Regular);
    let slash = style::text(
        "/",
        style::TITLE_SIZE,
        TextWeight::Regular,
        SemanticColorRole::Muted,
        style::TITLE_LINE,
    );
    let target = step.target;
    widget(style::row(SpacingStep::Md).align(AlignSpec::Center))
        .children((
            widget(button)
                .key(format!("archive-step-{}", style::key_part(&target)))
                .on_cx(move |_, _: &Activate, cx| {
                    cx.dispatch_program_all(file_message(FilesMessage::OpenPath(target.clone())))
                }),
            widget(slash),
        ))
        .into_any()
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
            (!first).then(|| widget(style::sentence("/"))),
            widget(style::word_button(label))
                .key(key)
                .on_cx(move |_, _: &Activate, cx| {
                    cx.dispatch_program_all(file_message(FilesMessage::OpenPath(target.clone())))
                }),
        ))
        .into_any()
}
