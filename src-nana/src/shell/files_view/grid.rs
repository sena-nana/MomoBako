//! 文件卡片的列表区，以及读取、处理、出错三种状态框。
//!
//! 列表纵向滚动，内边距上 `Xxxl`、左右下 `PageTight`。文件夹一组、分隔线、文件一组，各段保持自身高度、
//! 段间距 `Xxl`，
//! 内容比列表高时由列表滚动。两组卡片都走虚拟列表（见 `shell/files_view/virtual_rows.rs`），只建视口附近的行。
//! 内容矮时段不被拉伸，内容高时段也不被压扁，卡片不会盖到分隔线上。
//!
//! 常驻：状态框和列表之间、换了显示内容（目录、回收站、分类、智能文件夹）时整块换，列表滚动区的键
//! 带上内容身份，所以换目录回到顶部；同一内容里滚动区一直留着，滚动位置自然保持。段的有无用
//! `.visible`，「滚动继续加载」的字、图标和可点按字段绑定。

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::Instant;

use nana_ui::icons_tabler::{ALERT_CIRCLE, LOADER_2, ROTATE};
use nana_ui::runtime::view::{
    AnyView, IntoView, NodeRef, Signal, callout, dynamic, fields, node_ref, signal, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, Divider, DocumentId, LengthSpec, RadiusTier, ScrollAxes, ScrollMetrics,
    ScrollView, SemanticColorRole, SizeChanged, Spinner, Stack, TextHorizontalAlignment, UiWorld,
    UserScroll, ViewContext,
};
use nana_ui_core::{Icon, SpacingStep, StatusTone, TextWeight};

use super::super::archive_page::{self, LockSignals};
use super::super::field_bind::ButtonIcon;
use super::super::files::{FileContext, FilesMessage};
use super::super::hot::HotSignals;
use super::super::library_views::ViewBody;
use super::super::workspace::{LibraryCategory, WorkspacePanel};
use super::super::{ShellMessage, ShellViewModel};
use super::bind::fill_container;
use super::board::{BoardSignals, GroupPresence};
use super::columns;
use super::file_message;
use super::groups::{self, GroupSignals};
use super::style;
use super::timeline::{self, TimelineHandle, TimelineSignals};
use super::virtual_rows::{self, GAP_STEP};
use crate::theme_map::tiers::{self, Edge, Hairline};

/// 列表区左右内边距的档。
pub(super) const LIST_PADDING_STEP: SpacingStep = SpacingStep::Md;
/// 列表区左右内边距（默认主题）。
pub(super) const LIST_PADDING_X: f32 = tiers::space_px(LIST_PADDING_STEP);
/// 续读的提前量：哨兵进入视口下沿再往外这么远就续读。
const LOAD_MORE_MARGIN: f32 = 320.0;

thread_local! {
    static LAST_ROW_CLICK: RefCell<Option<RowClick>> = const { RefCell::new(None) };
    /// 主键最近一次按下：第几次、在哪。
    static LAST_PRESS: Cell<(u64, f32, f32)> = const { Cell::new((0, 0.0, 0.0)) };
    /// 点按钮打开的菜单放在哪：鼠标点的是按下的位置，键盘按的是有焦点的控件下沿。
    static MENU_SPOT: Cell<(f32, f32)> = const { Cell::new((0.0, 0.0)) };
}

/// 列表里点过的一下。
struct RowClick {
    target: String,
    at: Instant,
    press: (u64, f32, f32),
}

/// 两次按下离得多近还算点在同一处。
const SAME_SPOT: f32 = 4.0;

/// 记下主键按在哪。点一下以后右边的详情会出来，卡片跟着重新分列，双击的第二下可能落在另一张上，
/// 要靠位置认出是同一处点了两次。
pub(crate) fn note_press(x: f32, y: f32) {
    LAST_PRESS.with(|press| press.set((press.get().0.wrapping_add(1), x, y)));
    note_menu_spot(x, y);
}

/// 记下按钮打开的菜单该放在哪。
pub(crate) fn note_menu_spot(x: f32, y: f32) {
    MENU_SPOT.with(|spot| spot.set((x, y)));
}

/// 点按钮打开的菜单放在哪。
pub(in crate::shell) fn menu_spot() -> (f32, f32) {
    MENU_SPOT.with(Cell::get)
}

/// 清掉离屏场景构造期间遗留的点击手势状态，避免一个场景的拖动影响另一个场景。
#[cfg(test)]
pub(crate) fn reset_row_click_state() {
    LAST_ROW_CLICK.with(|slot| *slot.borrow_mut() = None);
}

/// 记下这次点的是谁。400 毫秒内又点了同一个，或者又在同一处按了一下，算双击，返回第一下点的那个。
pub(super) fn second_click(target: &str) -> Option<String> {
    let press = LAST_PRESS.with(Cell::get);
    LAST_ROW_CLICK.with(|slot| {
        let mut slot = slot.borrow_mut();
        let now = Instant::now();
        let first = slot.take().filter(|last| {
            let same_spot = last.press.0 != press.0
                && (last.press.1 - press.1).hypot(last.press.2 - press.2) <= SAME_SPOT;
            now.duration_since(last.at).as_millis() < 400 && (last.target == target || same_spot)
        });
        let first = first.map(|last| last.target);
        *slot = Some(RowClick {
            target: first.clone().unwrap_or_else(|| target.to_string()),
            at: now,
            press,
        });
        first
    })
}

/// 400 毫秒内连点同一条算双击，第二次才进入目录或打开预览。
pub(super) fn row_activation(path: &str) -> FilesMessage {
    match second_click(path) {
        Some(first) => FilesMessage::OpenRow(first),
        None => FilesMessage::ActivateRow(path.to_string()),
    }
}

/// 列表区现在显示什么。换了值整块换。
#[derive(Clone, Debug, PartialEq)]
enum ListFrame {
    /// 出错、读取中、处理中时的状态框。
    State {
        label: String,
        error: bool,
        spinner: bool,
        /// 能就地重试：库类型视图的读取失败。
        retry: bool,
    },
    /// 分组列表。`scroll` 是列表滚动区的键，带上显示内容的身份。
    List { scroll: String },
    /// 封面视图：一组一张卡片。
    Groups { scroll: String },
    /// 时间线视图。
    Timeline { scroll: String },
    /// 要密码的压缩包。
    Locked,
}

/// 列表里各段有没有，以及「滚动继续加载」的样子。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Sections {
    groups: GroupPresence,
    /// 还有下一页或正在续读时显示；`loading` 时是「继续读取目录...」。
    more: Option<LoadMore>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct LoadMore {
    loading: bool,
    enabled: bool,
}

/// 列表区的常驻信号：显示什么、各段的有无，以及卡片仓。
#[derive(Clone, Copy)]
pub(super) struct ListSignals {
    frame: Signal<ListFrame>,
    sections: Signal<Sections>,
    board: BoardSignals,
    groups: GroupSignals,
    timeline: TimelineSignals,
    lock: LockSignals,
}

impl ListSignals {
    /// 在常驻作用域里建信号，初值是这一刻的投影。
    pub(super) fn new(model: &ShellViewModel) -> Self {
        let board = BoardSignals::new();
        let groups = board.write(model);
        Self {
            frame: signal(frame(model)),
            sections: signal(sections(model, groups)),
            board,
            groups: GroupSignals::new(model),
            timeline: TimelineSignals::new(model),
            lock: LockSignals::new(model),
        }
    }

    /// 写入投影，只写变了的。
    pub(super) fn write(&self, model: &ShellViewModel) {
        let groups = self.board.write(model);
        self.groups.write(model);
        self.timeline.write(model);
        self.lock.write(model);
        self.frame.try_set_if_changed(frame(model));
        self.sections.try_set_if_changed(sections(model, groups));
    }
}

/// 出错、读取中、处理中时只显示状态框，否则是分组列表。
///
/// 智能文件夹面板的读取中：面板是智能文件夹时看
/// 智能文件夹查询是否在途，文件列换成「正在读取目录」，不继续画上一个目录或上一个智能文件夹的行。
/// 目录自己的失败不属于这一页，不能盖住这次查询。
fn frame(model: &ShellViewModel) -> ListFrame {
    let files = &model.files;
    let smart = model.workspace.panel == WorkspacePanel::SmartFolder;
    if smart && model.sidebar.smart_loading {
        return ListFrame::State {
            label: "正在读取目录".into(),
            error: false,
            spinner: true,
            retry: false,
        };
    }
    if !smart && !files.error.is_empty() {
        return ListFrame::State {
            label: files.error.clone(),
            error: true,
            spinner: false,
            retry: false,
        };
    }
    if !smart && files.loading {
        return ListFrame::State {
            label: "正在读取目录".into(),
            error: false,
            spinner: true,
            retry: false,
        };
    }
    if !smart && files.mutating {
        return ListFrame::State {
            label: "正在处理文件".into(),
            error: false,
            spinner: true,
            retry: false,
        };
    }
    if archive_page::locked(model) {
        return ListFrame::Locked;
    }
    let scroll = list_scroll_key(model);
    match model.library_views.body() {
        Some(ViewBody::Loading) => ListFrame::State {
            label: "正在读取".into(),
            error: false,
            spinner: true,
            retry: false,
        },
        Some(ViewBody::Failed(error)) => ListFrame::State {
            label: error.to_string(),
            error: true,
            spinner: false,
            retry: true,
        },
        Some(ViewBody::Groups(_)) => ListFrame::Groups { scroll },
        Some(ViewBody::Timeline) if timeline::showing(model) => ListFrame::Timeline { scroll },
        _ => ListFrame::List { scroll },
    }
}

/// 目录还有下一页，或这一页还在续读时，列表末尾有「滚动继续加载」。
///
/// 分类视图和智能文件夹没有下一页，不因为底下的目录还有下一页就画出这一行。
/// 续读进行中这一行仍出现，文案是「继续读取目录...」。
fn sections(model: &ShellViewModel, groups: GroupPresence) -> Sections {
    let ctx = FileContext::from_model(model);
    let loading = model.files.loading_more;
    let own = !ctx.is_virtual() && !model.files.off_directory(&ctx);
    let paging = own && model.files.has_more;
    let more = (paging || (loading && !model.files.off_directory(&ctx))).then(|| LoadMore {
        loading,
        enabled: !ctx.is_virtual() && (model.files.can_load_more(&ctx) || loading),
    });
    Sections { groups, more }
}

/// 列表滚动区的键，按显示的内容取：仓库、面板或分类、所在目录或智能文件夹。
///
/// 换目录、回收站或智能文件夹时键变了，列表从顶部开始；同一内容里滚动区常驻，位置保持。
/// 不沿用上一个目录的滚动偏移：文件管理器换目录从顶部开始更合理。
fn list_scroll_key(model: &ShellViewModel) -> String {
    let repo = model.workspace.active_repo_id.as_deref().unwrap_or("none");
    let view = match model.workspace.panel {
        WorkspacePanel::Trash => format!("trash-{}", model.files.current_path),
        WorkspacePanel::SmartFolder => format!(
            "smart-{}",
            model
                .sidebar
                .active_smart_folder_id
                .as_deref()
                .unwrap_or("")
        ),
        _ => match model.workspace.library_category {
            LibraryCategory::All => {
                let views = &model.library_views;
                let view = views.view().map_or("", |view| view.id.as_str());
                let group = views.opened().map_or("", |group| group.group_id.as_str());
                format!("files-{}-{view}-{group}", model.files.current_path)
            }
            category => format!("category-{category:?}"),
        },
    };
    format!(
        "files-scroll-{}-{}",
        style::key_part(repo),
        style::key_part(&view)
    )
}

/// 列表区：状态框或分组列表，占满卡片头部以下的高度。
pub(super) fn body(signals: ListSignals, hot: HotSignals) -> AnyView {
    dynamic(signals.frame, move |frame: &ListFrame| match frame {
        ListFrame::State {
            label,
            error,
            spinner,
            retry,
        } => state_box(label.clone(), *error, *spinner, *retry),
        ListFrame::List { scroll } => list(scroll, signals, hot),
        ListFrame::Groups { scroll } => {
            let node = node_ref();
            let content = groups::group_grid(signals.groups, node);
            let list = scroll_area(scroll, node, vec![content], hot, |_| false);
            widget(
                Stack::fill_column(0.0)
                    .min_width(LengthSpec::Px(0.0))
                    .min_height(LengthSpec::Px(0.0)),
            )
            .children((list,))
            .key(format!("{scroll}-frame"))
            .on_cx(report_width)
            .into_any()
        }
        ListFrame::Timeline { scroll } => timeline_frame(scroll, signals, hot),
        ListFrame::Locked => archive_page::lock_page(signals.lock),
    })
    .css(fill_container())
    .into_any()
}

/// 状态框：圆角小框，白底发丝边。左右各留列表内边距那么宽的边距撑满列表宽，不随文字收窄。
/// 出错时换成危险色调的 NanaUI 提示条，边距不变。
fn state_box(label: String, error: bool, spinner: bool, retry: bool) -> AnyView {
    if error {
        let again = retry.then(|| {
            let look = style::ButtonLook {
                background: Some(SemanticColorRole::Background),
                ..style::ButtonLook::TOOLBAR
            };
            widget(style::styled_button("重试", Some(ROTATE), look))
                .key("library-view-retry")
                .on_cx(|_, _: &Activate, cx| {
                    cx.dispatch_program_all(file_message(FilesMessage::RetryLibraryView));
                })
        });
        let again = again.map(|again| widget(style::row(SpacingStep::Md)).children((again,)));
        return widget(state_margin(
            style::column(SpacingStep::Lg).width(LengthSpec::Fill),
        ))
        .children((callout(ALERT_CIRCLE, StatusTone::Danger, label), again))
        .key("file-error")
        .into_any();
    }
    let frame = state_margin(Hairline::hairline(
        crate::theme_map::tiers::pad_xy(
            style::row(SpacingStep::Md)
                .align(AlignSpec::Center)
                .width(LengthSpec::Fill),
            SpacingStep::Xl,
            SpacingStep::Lg,
        )
        .radius(RadiusTier::Xl)
        .surface(SemanticColorRole::Background),
        SemanticColorRole::Border,
    ));
    // 读取中、处理中的转圈是 NanaUI 的 `Spinner`，旋转由框架的动画时间线驱动。文字照旧写在右边，
    // 转圈自己的标签只作无障碍名字。
    let icon = spinner.then(|| {
        widget(Spinner::new(label.clone()).size(16.0).label_visible(false))
            .key("file-state-spinner")
    });
    widget(frame)
        .children((
            icon,
            widget(style::text(
                label,
                14.0,
                TextWeight::Regular,
                SemanticColorRole::Muted,
                21.7,
            ))
            .key("file-state-text"),
        ))
        .key("file-state")
        .into_any()
}

/// 状态框上方留 `Xxxl`，左右各留列表的内边距。
fn state_margin(frame: Stack) -> Stack {
    frame.with_layout(|layout| {
        tiers::margin(layout, &[Edge::Top], SpacingStep::Xxxl);
        tiers::margin(layout, &Edge::X, LIST_PADDING_STEP);
    })
}

/// 分组列表。宽度按实际布局回报；还没回报时按窗口宽估算，保证首帧就是对的列数。
/// 两组卡片都跟着这个滚动区虚拟化，滚动区的引用交给它们。
fn list(scroll_key: &str, signals: ListSignals, hot: HotSignals) -> AnyView {
    let scroll = node_ref();
    let (sections, board) = (signals.sections, signals.board);
    let groups = move || sections.with(|sections| sections.groups);
    let directories = virtual_rows::group_view(
        board.groups[0].shape,
        board.groups[0].lines,
        board.cards,
        scroll,
        "file-virtual-directories",
    );
    let files = virtual_rows::group_view(
        board.groups[1].shape,
        board.groups[1].lines,
        board.cards,
        scroll,
        "file-virtual-files",
    );
    let content = vec![
        section(directories, "file-group-directories", move || {
            groups().directories
        }),
        section(divider(), "file-group-divider", move || {
            groups().directories && groups().files
        }),
        section(files, "file-group-files", move || groups().files),
        section(load_more(sections), "file-group-more", move || {
            sections.with(|sections| sections.more.is_some())
        }),
    ];
    // 滚到尽头（哨兵贴住视口下沿）立刻续读。还差不到 320px 的那一段由准备帧补上。
    let list = scroll_area(scroll_key, scroll, content, hot, move |event| {
        event.at_end && sections.with(|sections| sections.more.is_some())
    });
    // 列头在滚动区外面，滚动时一直看得见。
    widget(
        Stack::fill_column(0.0)
            .min_width(LengthSpec::Px(0.0))
            .min_height(LengthSpec::Px(0.0)),
    )
    .children((columns::header(board.header, LIST_PADDING_STEP), list))
    .key(format!("{scroll_key}-frame"))
    .on_cx(report_width)
    .into_any()
}

/// 时间线：左边是跟着滚的图片，右边是不动的年份列。
fn timeline_frame(scroll_key: &str, signals: ListSignals, hot: HotSignals) -> AnyView {
    let node = node_ref();
    let handle = TimelineHandle::new(signals.timeline);
    let content = timeline::timeline(signals.timeline, signals.board.cards, node, &handle);
    let follow = handle.clone();
    let list = scroll_area(scroll_key, node, vec![content], hot, move |_| {
        follow.follow(signals.timeline);
        false
    });
    widget(
        Stack::fill_row(0.0)
            .align(AlignSpec::Stretch)
            .min_width(LengthSpec::Px(0.0))
            .min_height(LengthSpec::Px(0.0)),
    )
    .children((list, timeline::year_column(signals.timeline, handle)))
    .key(format!("{scroll_key}-frame"))
    .on_cx(report_width)
    .into_any()
}

/// 列表整块的宽变了，回报放得下内容的宽。
fn report_width(_: &mut Stack, event: &SizeChanged, cx: &mut ViewContext<'_, Stack>) {
    // 预览页打开时工作台藏起来，列表量出来是 0 宽：这不是新宽度，不回报。
    if event.width > 0.0 {
        cx.dispatch_program_all(file_message(FilesMessage::ListResized(
            event.width - LIST_PADDING_X * 2.0,
        )));
    }
}

/// 列表的滚动区：内边距和框选。`scrolled` 返回真时续读下一页。
fn scroll_area(
    scroll_key: &str,
    scroll: NodeRef,
    children: Vec<AnyView>,
    hot: HotSignals,
    mut scrolled: impl FnMut(&UserScroll) -> bool + Send + 'static,
) -> AnyView {
    let content = widget(
        style::column(GAP_STEP)
            .width(LengthSpec::Fill)
            .height(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .with_layout(|layout| {
                tiers::padding(layout, &[Edge::Top], SpacingStep::Xxxl);
                tiers::padding(
                    layout,
                    &[Edge::Left, Edge::Right, Edge::Bottom],
                    LIST_PADDING_STEP,
                );
            }),
    )
    .children(children)
    .key("file-list-content")
    .into_any();
    let area = widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
        layout.min_height = Some(LengthSpec::Px(0.0));
        layout.min_width = Some(LengthSpec::Px(0.0));
        layout.width = Some(LengthSpec::Fill);
    }))
    .node_ref(scroll)
    .children(vec![content])
    .key(scroll_key.to_string())
    .on_cx(move |_, event: &UserScroll, cx| {
        if scrolled(event) {
            cx.dispatch_program_all(file_message(FilesMessage::LoadMore));
        }
    })
    .into_any();
    super::super::files_selection_box::overlay(area, hot.selection_box, hot.drop_tip)
}

/// 列表滚到「滚动继续加载」附近时给出续读消息。同一段靠近只给一次，滚开以后才能再给，
/// 避免准备帧每帧都请求。没有下一页、虚拟视图或正在读时不给。
pub(crate) fn load_more_if_sentinel_near(
    model: &mut ShellViewModel,
    document: &nana_ui::runtime::RuntimeDocument,
) -> Option<ShellMessage> {
    let ctx = FileContext::from_model(model);
    let document_id = document.document();
    let context = document.context();
    let near = scroll_sentinel_near(context.world(), document_id, |node| {
        context.assembly_path(node)
    });
    if !near {
        model.files.note_scroll_left_sentinel();
        return None;
    }
    if !model.files.arm_scroll_page(&ctx) {
        return None;
    }
    Some(ShellMessage::Files(FilesMessage::LoadMore))
}

/// 哨兵进入视口下沿往外 320px。内容还没高过视口时，高度几乎为 0 是度量还没写上，不当成已经到底。
fn scroll_sentinel_near(
    world: &UiWorld,
    document: DocumentId,
    assembly: impl Fn(nana_ui::runtime::StableNodeId) -> Option<String>,
) -> bool {
    let Some(scroll) = world
        .nodes_of_component(
            document,
            crate::component_type::<nana_ui::runtime::ScrollView>(),
        )
        .find(|node| {
            assembly(*node).is_some_and(|path| {
                path.rsplit('/')
                    .next()
                    .is_some_and(|key| key.starts_with("files-scroll-"))
            })
        })
    else {
        return false;
    };
    let Some(metrics) = world.scroll_metrics(scroll) else {
        return false;
    };
    let offset = world.scroll_offset(scroll).unwrap_or_default().y;
    sentinel_entered(metrics, offset)
}

fn sentinel_entered(metrics: ScrollMetrics, offset_y: f32) -> bool {
    let max_offset = metrics.max_offset().y;
    if max_offset > 0.0 {
        return max_offset - offset_y <= LOAD_MORE_MARGIN;
    }
    metrics.viewport_height > 0.0
        && metrics.content_height > 64.0
        && metrics.content_height <= metrics.viewport_height + 1.0
}

/// 一段：保持自身高度，段间距 `Xxl`。没有内容时藏着，不占位也不多一个间距。
fn section(
    content: AnyView,
    key: &'static str,
    shown: impl Fn() -> bool + Send + 'static,
) -> AnyView {
    let section = Stack::column(0.0)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0));
    widget(section)
        .visible(shown)
        .children(vec![content])
        .key(key)
        .into_any()
}

/// 文件夹组和文件组之间的分隔线：NanaUI 的 `Divider`，`--border-strong` 色，上下各 `Xxs`。
fn divider() -> AnyView {
    let mut line = Divider::horizontal();
    line.style
        .set_background(Some(SemanticColorRole::BorderStrong));
    let layout = Arc::make_mut(&mut line.style.layout);
    tiers::margin(layout, &Edge::Y, SpacingStep::Xxs);
    widget(line).key("file-list-divider").into_any()
}

/// 还有下一页或正在续读时，跟在卡片后面的「滚动继续加载」。
/// 滚到它上面 320px 以内会续读（`load_more_if_sentinel_near`），贴到底时滚轮也会续读，点一下也续读。
///
/// 「滚动继续加载」这一行没有自己的样式：列表里的一块普通文字，继承正文 14px、
/// 行高 1.55，左对齐，高度就是这一行。没有下一页时调用方不画这一段。
fn load_more(sections: Signal<Sections>) -> AnyView {
    let more = move || {
        sections.with(|sections| {
            sections.more.unwrap_or(LoadMore {
                loading: false,
                enabled: false,
            })
        })
    };
    let current = sections.with_untracked(|sections| {
        sections.more.unwrap_or(LoadMore {
            loading: false,
            enabled: false,
        })
    });
    let look = style::ButtonLook {
        height: style::Height::Px(14.0 * style::LINE_BODY),
        padding_x: style::Inset::None,
        hover: None,
        gap: SpacingStep::Xs,
        ..style::ButtonLook::TOOLBAR
    };
    let mut button = style::styled_button(
        more_label(current.loading),
        more_icon(current.loading),
        look,
    )
    .disabled(!current.enabled);
    button.content_align = TextHorizontalAlignment::Start;
    button.style.text_horizontal_alignment = TextHorizontalAlignment::Start;
    let layout = std::sync::Arc::make_mut(&mut button.style.layout);
    // 动态切换「滚动继续加载」与「继续读取目录...」时，Nana 不会为 Shrink 宽度重新测量
    // 初始文本；固定为最长状态的实测宽度，保证增量同步和新挂载的布局一致。
    layout.width = Some(LengthSpec::Px(115.7));
    layout.align_self = Some(AlignSpec::Start);
    widget(button)
        .prop::<String, fields::button::label>(move || more_label(more().loading).to_string())
        .prop::<Option<Icon>, ButtonIcon>(move || more_icon(more().loading))
        .prop::<bool, fields::button::disabled>(move || !more().enabled)
        .key("file-load-more")
        .on_cx(|_, _: &Activate, cx| cx.dispatch_program_all(file_message(FilesMessage::LoadMore)))
        .into_any()
}

fn more_label(loading: bool) -> &'static str {
    if loading {
        "继续读取目录..."
    } else {
        "滚动继续加载"
    }
}

fn more_icon(loading: bool) -> Option<Icon> {
    loading.then_some(LOADER_2)
}

#[cfg(test)]
mod tests {
    use super::{LAST_ROW_CLICK, row_activation};
    use crate::shell::input::InputMessage;
    use crate::shell::{FilesMessage, ShellMessage, ShellViewModel};

    fn reset_clicks() {
        LAST_ROW_CLICK.with(|slot| *slot.borrow_mut() = None);
    }

    /// 本地可写仓库里开始拖这一行。
    fn begin_drag(model: &mut ShellViewModel, path: &str) {
        model.reduce(ShellMessage::Input(InputMessage::BeginEntryDrag {
            path: path.into(),
            selected: vec![path.into()],
            x: 0.0,
            y: 0.0,
            writable: true,
            trash: false,
            smart_folder: false,
            backend_kind: "filesystem".into(),
            repo_root: "C:\\repo".into(),
            hover_folder: None,
            over_browser: true,
        }));
    }

    /// 拖动松手由 NanaUI 吞掉，不会再来一次激活；拖过的行下一次单击照常选中，
    /// 400 毫秒内再点同一行才算连点打开。
    #[test]
    fn a_drag_leaves_the_next_click_alone() {
        reset_clicks();
        let mut model = ShellViewModel::default();
        begin_drag(&mut model, "cover.png");
        assert!(model.input.internal_active, "可写的本地目录拖动要起步");
        assert!(
            matches!(row_activation("cover.png"), FilesMessage::ActivateRow(path) if path == "cover.png"),
            "拖过的那一行下一次单击只选中"
        );
        assert!(
            matches!(row_activation("cover.png"), FilesMessage::OpenRow(path) if path == "cover.png"),
            "紧接着再点同一行是连点"
        );
        assert!(
            matches!(row_activation("notes.pdf"), FilesMessage::ActivateRow(path) if path == "notes.pdf"),
            "别的行照常单击选中"
        );
    }
}
