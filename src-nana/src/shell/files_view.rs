//! 文件页工作区：文件卡片、播放条和详情卡片。
//!
//! 左边是标题、一句话和素材列表，选中了东西右边才出现 300px 宽的详情，两列都直接铺在主区白底上。
//!双击或「预览」打开预览页时，整块换成预览页，播放条在预览页底部。
//! 外边距由壳层主区统一给，这里只负责两列本身；面板固定高度，列表和详情各自滚动。
//!
//! 常驻：文件列只建一次。工作台和预览页都留着，按「是否在预览」`.visible` 显隐；排法（窄窗口上下排）
//! 和外部文件拖入的描边按字段绑定。播放条只在预览页底部，工作台上正在放什么写在侧栏最下面
//! （`player_view/mini.rs`）；文件对话框和右键菜单在浮层里。外部文件拖放的处理器只发意图消息，当时能不能放、
//! 放到哪由归约按当时的 ViewModel 决定。

use nana_ui::runtime::view::{AnyView, IntoView, Signal, node_ref, provide, signal, when, widget};
use nana_ui::runtime::{
    AlignSpec, FileDropEvent, LengthSpec, NodeStyle, PositionSpec, RadiusTier, SemanticColorRole,
    Stack,
};

use super::hot::HotSignals;
use super::inspect_metadata_view::MetadataSignals;
use super::inspect_view::PreviewSignals;
use super::media_formats::{is_audio, is_video};
use super::motion::CardMotion;
use super::player_view::bar::{BarSignals, player_bar};
use super::plugin_ui::{self, GridContext, SurfaceView, UiPlace};
use super::view_part_primary::RouteKey;
use super::{ShellMessage, ShellPage, ShellViewModel};

mod batch;
pub(super) mod bind;
mod grid;
mod group_detail;
mod groups;
mod header;
mod library_tabs;
mod lookup;
mod open_line;
pub(super) mod style;
pub(super) mod take_card;
mod timeline;
mod toolbar;
mod words;
pub(in crate::shell) use grid::menu_spot;
#[cfg(test)]
pub(crate) use grid::reset_row_click_state;
pub(crate) use grid::{load_more_if_sentinel_near, note_menu_spot, note_press};
mod arrange;
mod board_lines;
mod cards;
pub(super) use cards::{PreviewLook, round, thumbnail_box};
pub(super) use style::PreviewPainter;
mod columns;
mod segments;
mod smart_sentence;
mod virtual_rows;
pub(crate) use board::estimated_list_width;
pub(super) use groups::{
    GROUP_CARD, card_key as group_card_key, cover_row, next_group, slots as group_slots,
    slots_at as group_slots_at,
};
pub(crate) use virtual_rows::{Packing, RowSlot, row_slots};
mod board;
mod detail;
pub(in crate::shell) use detail::plugin_blocks;
pub(crate) mod menu;
#[cfg(any(test, feature = "acceptance"))]
pub(crate) use menu::EntryMenuView;
#[cfg(test)]
pub(crate) use menu::open_and_reveal_targets;
pub(super) use toolbar::{AddSignals, ItemChecked, add_menu, trigger_style, word_trigger};
pub(super) use virtual_rows::collected_day;

use super::render::{PRIMARY_INSET_X, PRIMARY_INSET_Y};
use crate::theme_map::tiers::{self, Edge, Hairline};
use bind::StyleField;
use nana_ui_core::{SpacingStep, TextWeight};

/// 详情卡片宽。
const DETAIL_WIDTH: f32 = 300.0;
/// 两列之间的间距档。列表和详情自己还各留一档边距。
const DETAIL_GAP_STEP: SpacingStep = SpacingStep::Lg;
/// 两列之间的间距（默认主题），估算列表宽度用。
const DETAIL_GAP: f32 = tiers::space_px(DETAIL_GAP_STEP);
/// 窗口窄于 900 时详情排到文件卡片下面。
const STACKED_VIEWPORT_PX: f32 = 900.0;

/// 列表内容宽：布局报过就用报的，还没有时按窗口估。
pub(crate) fn list_width(model: &ShellViewModel) -> f32 {
    model
        .files
        .list_width
        .unwrap_or_else(|| estimated_list_width(model))
}

/// 时间线正画着时全部图片的位置，别的时候为 `None`。
pub(crate) fn timeline_slots(model: &ShellViewModel) -> Option<Vec<RowSlot>> {
    timeline::showing(model).then(|| timeline::slots(model))
}

/// 文件右键菜单。没有目标时不占浮层。
pub(super) fn entry_menu(model: &ShellViewModel) -> Option<AnyView> {
    menu::entry_menu(model)
}

/// 右键菜单所属的文件条目卡片的键；菜单没开或条目已经不在列表里时为 `None`。
pub(super) fn entry_menu_card_key(model: &ShellViewModel) -> Option<String> {
    let path = &model.files.entry_menu.as_ref()?.path;
    let ctx = super::files::FileContext::from_model(model);
    let row = model
        .files
        .listed_rows(&ctx)
        .into_iter()
        .find(|row| &row.path == path)?;
    Some(cards::view_key("file-row", &row.key()))
}

/// 文件列的样子：在不在预览、排法和外部文件拖入。
#[derive(Clone, Copy, Debug, PartialEq)]
struct ColumnLook {
    previewing: bool,
    /// 插件画的音视频预览自己没有播放控制，底下放播放条。别的预览没有东西可放，在播放的内容看侧栏底下。
    bar: bool,
    stacked: bool,
    dragging: bool,
}

impl ColumnLook {
    fn of(model: &ShellViewModel) -> Self {
        Self {
            previewing: previewing(model),
            bar: previewing(model)
                && (matches!(model.inspect.body, super::inspect::PreviewBody::Media(_))
                    || shows_media(model))
                && !super::page_track::shown(model),
            stacked: model.viewport_width <= STACKED_VIEWPORT_PX,
            dragging: model.input.dragging_files,
        }
    }
}

/// 看的是音频或视频文件，读取中的那一会儿也认得出。
fn shows_media(model: &ShellViewModel) -> bool {
    let path = model.inspect.open_path();
    path.and_then(|path| path.rsplit_once('.'))
        .is_some_and(|(_, extension)| is_video(extension) || is_audio(extension))
}

/// 预览页在屏幕上，而且它底下有播放条。
pub(crate) fn preview_bar_on_screen(model: &ShellViewModel) -> bool {
    preview_on_screen(model) && ColumnLook::of(model).bar
}

/// 预览页替换文件列表：已选文件、而且是双击或「预览」打开的（单击只在右侧详情里看）。
pub(crate) fn previewing(model: &ShellViewModel) -> bool {
    model.page == ShellPage::SelectedFile
        && model
            .files
            .preview_open(model.inspect.target_path.as_deref())
}

/// 预览页就在屏幕上：没有切到日志、继续这些面板。按键和滚轮只在这时归它。
pub(crate) fn preview_on_screen(model: &ShellViewModel) -> bool {
    previewing(model) && RouteKey::of(model) == RouteKey::Files
}

/// 正在看的文件在列表里那一行记着的组。
pub(super) fn listed_group(model: &ShellViewModel) -> Option<&str> {
    let path = model.inspect.open_path()?;
    let rows = model
        .files
        .listed_rows(&super::files::FileContext::from_model(model));
    let group = rows
        .into_iter()
        .find(|row| row.path == path)?
        .asset_group
        .as_ref()?;
    (group.count > 1).then_some(group.key.as_str())
}

/// 文件列的常驻信号。
#[derive(Clone, Copy)]
pub(super) struct ColumnSignals {
    look: Signal<ColumnLook>,
    /// 有可放的东西。
    player: Signal<bool>,
    list: grid::ListSignals,
    header: header::HeaderSignals,
    /// 只看一种类型时由插件画的视图；没有时是宿主的网格。
    view: Signal<Option<SurfaceView>>,
    detail: detail::DetailSignals,
}

impl ColumnSignals {
    /// 在常驻作用域里建信号，初值是这一刻的投影。
    pub(super) fn new(model: &ShellViewModel) -> Self {
        Self {
            look: signal(ColumnLook::of(model)),
            player: signal(model.workbench_player_visible()),
            list: grid::ListSignals::new(model),
            header: header::HeaderSignals::new(model),
            view: signal(model.plugin_ui.surface(&UiPlace::View)),
            detail: detail::DetailSignals::new(model),
        }
    }

    /// 写入投影，只写变了的。
    pub(super) fn write(&self, model: &ShellViewModel) {
        self.look.try_set_if_changed(ColumnLook::of(model));
        self.player
            .try_set_if_changed(model.workbench_player_visible());
        self.list.write(model);
        self.header.write(model);
        self.view
            .try_set_if_changed(model.plugin_ui.surface(&UiPlace::View));
        self.detail.write(model);
    }
}

/// 文件面板主体：工作台和预览页二选一显示。整列都是外部文件的拖放目标。
pub(super) fn file_column(
    signals: ColumnSignals,
    metadata: MetadataSignals,
    preview: PreviewSignals,
    bar: BarSignals,
    hot: HotSignals,
) -> AnyView {
    let look = signals.look;
    let drop = node_ref();
    super::input::accept_file_drops(drop);
    // 工作台自己留页边；预览页的图片和两边的前后素材要贴着主区的边。
    let workbench = widget(fill().padding_step(PRIMARY_INSET_X, PRIMARY_INSET_Y))
        .visible(move || look.with(|look| !look.previewing))
        .children((workbench(signals, metadata, hot),))
        .key("file-workbench");
    let preview_page = widget(fill())
        .visible(move || look.with(|look| look.previewing))
        .children((super::inspect_view::preview_page(
            preview,
            metadata,
            (bar, hot),
            when(
                move || look.with(|look| look.bar),
                move || {
                    widget(
                        Stack::column(0.0)
                            .width(LengthSpec::Fill)
                            .grow(0.0)
                            .shrink(0.0)
                            .padding_step(PRIMARY_INSET_X, PRIMARY_INSET_Y),
                    )
                    .children((player_bar(bar, hot),))
                    .key("inspect-preview-bar-row")
                },
            )
            .key("inspect-preview-bar")
            .into_any(),
        ),))
        .key("file-preview-page");
    widget(fill())
        .node_ref(drop)
        .on_cx(|_, event: &FileDropEvent, cx| {
            cx.dispatch_program_all(file_message(super::files::FilesMessage::HostDrop(
                event.clone(),
            )))
        })
        .children((workbench, preview_page))
        .key("file-column")
        .into_any()
}

/// 铺满父级、可以收窄的一列。
fn fill() -> Stack {
    Stack::fill_column(0.0)
        .min_width(LengthSpec::Px(0.0))
        .min_height(LengthSpec::Px(0.0))
}

/// 工作台：文件列和详情。窄窗口里详情排到下面。
fn workbench(signals: ColumnSignals, metadata: MetadataSignals, hot: HotSignals) -> AnyView {
    let look = signals.look;
    let main = widget(
        Stack::fill_column(0.0)
            .min_width(LengthSpec::Px(0.0))
            .min_height(LengthSpec::Px(0.0))
            .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0))),
    )
    .children((browser_card(signals, hot),))
    .key("file-workbench-main")
    .into_any();
    let initial = look.get_untracked();
    widget(Stack::column(0.0).style(workbench_style(initial.stacked)))
        .prop::<NodeStyle, StyleField>(move || workbench_style(look.with(|look| look.stacked)))
        .children((main, detail::detail_aside(signals.detail, metadata)))
        .key("file-browser")
        .into_any()
}

fn workbench_style(stacked: bool) -> NodeStyle {
    let frame = if stacked {
        Stack::fill_column(0.0).gap_theme(DETAIL_GAP_STEP)
    } else {
        Stack::fill_row(0.0)
            .gap_theme(DETAIL_GAP_STEP)
            .align(AlignSpec::Stretch)
    };
    frame
        .min_width(LengthSpec::Px(0.0))
        .min_height(LengthSpec::Px(0.0))
        .node_style()
}

/// 文件列：标题和句子在上，列表占满下面，直接铺在主区白底上。外部文件拖进来时描强调色发丝边，
/// 平时四边先留一根发丝边宽的内边距。
///
/// 这一列自己不裁内容，列表的滚动区自己裁，句子里的菜单可以伸出去。
fn browser_card(signals: ColumnSignals, hot: HotSignals) -> AnyView {
    let look = signals.look;
    let initial = look.get_untracked();
    widget(Stack::column(0.0).style(card_style(initial)))
        .prop::<NodeStyle, StyleField>(move || card_style(look.get()))
        .children((
            header::header(signals.header),
            content(signals, hot),
            drop_hint(look),
        ))
        .key("file-browser-card")
        .into_any()
}

/// 卡片里的内容：插件的视图，画不出来或没有时是素材网格。
fn content(signals: ColumnSignals, hot: HotSignals) -> AnyView {
    let list = signals.list;
    provide(CardMotion(hot.motion_card));
    provide(GridContext::new(move || grid::body(list, hot)));
    plugin_ui::surface(signals.view, true, "file-kind-view", None, move || {
        grid::body(list, hot)
    })
}

fn card_style(look: ColumnLook) -> NodeStyle {
    let mut card = Stack::fill_column(0.0)
        .min_width(LengthSpec::Px(0.0))
        .min_height(LengthSpec::Px(0.0))
        .with_layout(|layout| {
            tiers::padding_by(layout, &Edge::ALL, tiers::hairline_expr(1.0));
        })
        .radius(RadiusTier::Lg)
        .with_layout(|layout| layout.position = PositionSpec::Relative);
    if look.dragging {
        card = Hairline::hairline(card, SemanticColorRole::Accent);
    }
    card.node_style()
}

/// 拖入提示：四周内缩 `Xl` 的虚线框，中间写「拖放到此处添加」。拖入时才显示。
fn drop_hint(look: Signal<ColumnLook>) -> AnyView {
    let frame = Hairline::hairline(
        Stack::column(0.0)
            .align(AlignSpec::Center)
            .justify(nana_ui::runtime::JustifySpec::Center),
        SemanticColorRole::Accent,
    )
    .radius(RadiusTier::Xl)
    .with_layout(|layout| {
        layout.position = PositionSpec::Absolute;
        crate::theme_map::tiers::offset(layout, &Edge::ALL, SpacingStep::Xl);
        layout.z_index = Some(2);
        layout.border_style = Some(nana_ui_core::BorderStyle::Dashed);
        layout.pointer_events = Some(nana_ui_core::PointerEventsSpec::None);
    });
    let mut style = frame.node_style();
    style.interaction.base.background_mix = Some(nana_ui_core::SemanticColorMix::alpha(
        SemanticColorRole::Surface,
        0.78,
    ));
    widget(frame.style(style))
        .visible(move || look.with(|look| look.dragging))
        .children((widget(style::text(
            "拖放到此处添加",
            14.0,
            TextWeight::Bold,
            SemanticColorRole::Accent,
            21.7,
        ))
        .key("file-drop-hint"),))
        .key("file-drop-overlay")
        .into_any()
}

/// 壳层消息的简写。
pub(super) fn file_message(message: super::files::FilesMessage) -> ShellMessage {
    ShellMessage::Files(message)
}
