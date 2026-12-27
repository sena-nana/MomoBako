//! 文件预览页的外框。
//!
//! 直接铺在主区白底上，没有页头和工具条。左边是正文：图片铺满这一栏，别的内容四边留出放返回按钮和前后素材的空，
//! 有同组列表时排在内容下面；两边露出前后素材，底下写第几项（`image_stage.rs`）。右边 332px 是详情：顶上几个
//! 图标，再是名字、文件夹，往下和文件详情一个次序。窗口不宽于 900px 时上下排，整页滚动。
//!
//! 常驻：外框、左上角的返回和底部播放条的位置只建一次，文件名、文件夹和按钮能不能点按字段绑定，
//! 按钮的处理器现读信号里的绝对路径。「返回」只收起预览，不重读目录。正文按「排法 + 预览目标」换一整块（滚动区回到顶部）；
//! 同一个目标里，预览框外框常驻，框里的内容按身份换（见 `shell/inspect_view/body.rs`），
//! 事实和元数据按字段绑定。

use nana_ui::runtime::view::{AnyView, IntoView, Signal, dynamic, signal, untrack, widget};
use nana_ui::runtime::{
    AlignSpec, LengthSpec, NodeStyle, ScrollAxes, ScrollView, SemanticColorRole, SizeChanged,
    Stack, Text,
};
use nana_ui_core::{OverflowSpec, PositionSpec, SpacingStep, TextWeight};

use super::super::ShellViewModel;
use super::super::completion;
use super::super::design_page::{self, BoardsView, DesignSignals};
use super::super::field_bind::StyleField;
use super::super::files_view::bind::fill_container;
use super::super::files_view::style as files_style;
use super::super::font_page::{self, FontSignals};
use super::super::group_list::{self, GroupSignals};
use super::super::hot::HotSignals;
use super::super::image_view::{ImageViewMessage, PAGE_INSET, image_message};
use super::super::inspect_library::{self, FactsView};
use super::super::inspect_metadata_view::{self, MetadataSignals};
use super::super::launch_page::{self, LaunchSignals};
use super::super::media_page::{self, Medium, PageSignals};
use super::super::model_page::{self, ModelSignals};
use super::super::page_track;
use super::super::player_view::bar::BarSignals;
use super::super::plugin_ui::{PluginBlock, SurfaceView, UiPlace, plugin_block_list};
use super::super::read_page::{self, ReadSignals};
use super::super::watch_page::{self, WatchSignals};
use super::super::work_page::{self, PageParts, Spread, WorkSignals};
use super::body::{self, PreviewSnapshot};
use super::image_stage::{ImageSignals, page_position, peeks};
use super::preview_box::preview_box;
use crate::theme_map::tiers::{self, Edge};

mod facts;
mod head;
mod swatches;

pub(crate) use facts::*;
#[cfg(test)]
pub(crate) use head::preview_open_target;
use head::{CORNER_Y, actions, back, head_view, titles};
pub(in crate::shell) use head::{HeadView, file_actions};
pub(in crate::shell) use head::{preview_folder, preview_name, preview_title};
use swatches::displayed_palette;
pub(in crate::shell) use swatches::swatch_strip;

/// 窗口不宽于 900px 时，正文和详情上下排。
pub(in crate::shell) const STACK_BREAKPOINT: f32 = 900.0;
/// 右侧详情的宽，里面的内容宽 284。
const DETAIL_WIDTH: f32 = 332.0;
/// 上下排时正文这一栏的高。
const STACKED_STAGE: f32 = 520.0;

/// 正文的整块身份：在不在预览、排法和预览目标（滚动区键里的仓库和路径）。
/// 不在预览时预览页藏着，正文不建，免得为藏着的页面解码、编码预览内容。
#[derive(Clone, Debug, PartialEq)]
struct MainKey {
    previewing: bool,
    stacked: bool,
    /// 预览的是音频时整页是一部作品，这里是它的排法。
    work: Option<Spread>,
    /// 预览的是视频：画面、选集和右边一栏。
    watch: bool,
    /// 预览的是书：一页一页的画面、各卷和右边一栏。
    read: bool,
    /// 预览的是字体：样张，或者（`true`）字表。
    font: Option<bool>,
    /// 预览的是 3D 模型：能拖着转的画面。
    model: bool,
    /// 预览的是游戏、软件或项目：截图、版本或说明，右边能启动。
    launch: bool,
    scope: String,
}

/// 预览页的常驻信号。元数据编辑区的信号在 [`MetadataSignals`]，和文件详情共用。
#[derive(Clone, Copy)]
pub(crate) struct PreviewSignals {
    head: Signal<HeadView>,
    image: ImageSignals,
    main: Signal<MainKey>,
    content: Signal<PreviewSnapshot>,
    /// 插件画这种素材的预览时开着的会话。
    surface: Signal<Option<SurfaceView>>,
    palette: Signal<Vec<String>>,
    group: GroupSignals,
    /// 右列里插件画的信息。
    blocks: Signal<Vec<PluginBlock>>,
    /// 预览框的高度；没有值时占满。
    media: Signal<Option<f32>>,
    facts: Signal<FactsView>,
    work: WorkSignals,
    /// 视频页和书的预览页画面以外的部分。
    page: PageSignals,
    watch: WatchSignals,
    read: ReadSignals,
    font: FontSignals,
    model: ModelSignals,
    design: DesignSignals,
    launch: LaunchSignals,
}

impl PreviewSignals {
    /// 在常驻作用域里建信号，初值是这一刻的投影。
    pub(crate) fn new(model: &ShellViewModel) -> Self {
        Self {
            head: signal(head_view(model)),
            image: ImageSignals::new(model, false),
            main: signal(main_key(model)),
            content: signal(PreviewSnapshot::project(model, None)),
            surface: signal(model.plugin_ui.surface(&UiPlace::Preview)),
            palette: signal(displayed_palette(model)),
            group: GroupSignals::new(model),
            blocks: signal(inspect_metadata_view::viewed_blocks(model)),
            media: signal(group_list::media_height(model)),
            facts: signal(FactsView::project(model)),
            work: WorkSignals::new(model),
            page: PageSignals::new(model),
            watch: WatchSignals::new(model),
            read: ReadSignals::new(model, false),
            font: FontSignals::new(model, false),
            model: ModelSignals::new(model, false),
            design: DesignSignals::new(model),
            launch: LaunchSignals::new(model),
        }
    }

    /// 写入投影，只写变了的；预览框内容的身份没变时不抄大块数据。
    pub(crate) fn write(&self, model: &ShellViewModel) {
        self.head.try_set_if_changed(head_view(model));
        self.image.write(model, false);
        self.main.try_set_if_changed(main_key(model));
        if self.content.defined_at().is_some() {
            let snapshot = self
                .content
                .with_untracked(|previous| PreviewSnapshot::project(model, Some(previous)));
            self.content.set_if_changed(snapshot);
        }
        self.surface
            .try_set_if_changed(model.plugin_ui.surface(&UiPlace::Preview));
        self.palette.try_set_if_changed(displayed_palette(model));
        self.group.write(model);
        self.blocks
            .try_set_if_changed(inspect_metadata_view::viewed_blocks(model));
        self.media
            .try_set_if_changed(group_list::media_height(model));
        self.facts.try_set_if_changed(FactsView::project(model));
        self.work.write(model);
        self.page.write(model);
        self.watch.write(model);
        self.read.write(model);
        self.font.write(model);
        self.model.write(model);
        self.design.write(model);
        self.launch.write(model);
    }
}

fn main_key(model: &ShellViewModel) -> MainKey {
    let previewing = super::super::files_view::previewing(model);
    let work = work_page::shown(model).then(|| Spread::of(model.viewport_width));
    let medium = media_page::medium(model);
    let font = font_page::shown(model).then(|| font_page::table_open(model));
    let solid = model_page::shown(model);
    let launch = launch_page::shown(model);
    let scope = if work.is_some() || medium.is_some() || font.is_some() || solid || launch {
        page_track::scope(model)
    } else if previewing {
        body::scope(model)
    } else {
        String::new()
    };
    MainKey {
        previewing,
        stacked: model.viewport_width <= STACK_BREAKPOINT,
        work,
        watch: medium == Some(Medium::Video),
        read: medium == Some(Medium::Book),
        font,
        model: solid,
        launch,
        scope,
    }
}

/// 预览页。`bar` 是页底的播放条，`playback` 给作品页里的播放控制用。
pub(super) fn preview_page(
    signals: PreviewSignals,
    metadata: MetadataSignals,
    playback: (BarSignals, HotSignals),
    bar: AnyView,
) -> AnyView {
    let main = dynamic(signals.main, move |key: &MainKey| {
        main(key, signals, metadata, playback)
    })
    .css(fill_container());
    widget(Stack::column(0.0).style(page_style()))
        .children((
            main,
            bar,
            // 视频页、书和 3D 模型的返回在画面上，字表从右边的叉回去。
            widget(Stack::column(0.0))
                .visible(move || {
                    let shown = |key: &MainKey| {
                        !key.watch && !key.read && !key.model && key.font != Some(true)
                    };
                    signals.main.with(shown)
                })
                .children((back(signals.head, move || signals.launch.pictured()),)),
        ))
        .key("inspect-preview-page")
        .into_any()
}

/// 外框：没有底色，裁掉溢出，「返回」按它定位。
fn page_style() -> NodeStyle {
    Stack::fill_column(0.0)
        .min_height(LengthSpec::Px(0.0))
        .with_layout(|layout| {
            layout.flex_basis = Some(LengthSpec::Px(0.0));
            layout.position = PositionSpec::Relative;
            layout.overflow_x = OverflowSpec::Hidden;
            layout.overflow_y = OverflowSpec::Hidden;
        })
        .node_style()
}

/// 左边正文，右边详情。单列时详情跟在下面，整体滚动。不在预览时没有正文。
fn main(
    key: &MainKey,
    signals: PreviewSignals,
    metadata: MetadataSignals,
    (bar, hot): (BarSignals, HotSignals),
) -> AnyView {
    if !key.previewing {
        return ().into_any();
    }
    if key.watch || key.read || key.work.is_some() {
        let parts = PageParts {
            head: signals.head,
            blocks: signals.blocks,
            facts: signals.facts,
            metadata,
            bar,
            hot,
        };
        return match key.work {
            Some(spread) => work_page::page(signals.work, parts, spread, &key.scope),
            None if key.read => {
                read_page::page(signals.read, signals.page, parts, key.stacked, &key.scope)
            }
            None => watch_page::page(
                signals.watch,
                signals.page,
                signals.content,
                parts,
                key.stacked,
                &key.scope,
            ),
        };
    }
    let stacked = key.stacked;
    let frame = if stacked {
        Stack::fill_column(0.0)
    } else {
        Stack::fill_row(0.0).align(AlignSpec::Stretch)
    };
    let frame = frame.min_height(LengthSpec::Px(0.0)).with_layout(|layout| {
        layout.flex_basis = Some(LengthSpec::Px(0.0));
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.height = Some(LengthSpec::Fill);
    });
    let left = match key.font {
        Some(_) => font_page::page(signals.font, stacked),
        None if key.model => model_page::page(signals.model, stacked),
        None if key.launch => launch_page::page(signals.launch, stacked),
        None => preview_shell(signals, stacked),
    };
    let right = match key.font {
        Some(true) => font_page::one_glyph(signals.font, stacked),
        _ => stats(signals, metadata, stacked, key),
    };
    let content = widget(frame)
        .children((left, right))
        .key("inspect-preview-body")
        .into_any();
    if !stacked {
        return content;
    }
    widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
        layout.min_height = Some(LengthSpec::Px(0.0));
        layout.width = Some(LengthSpec::Fill);
    }))
    .children((content,))
    .key(format!("preview-body-{}", key.scope))
    .into_any()
}

/// 正文这一栏：预览框和同组列表，两边露出前后素材，底下写第几项。没有同组列表时预览框铺满。
fn preview_shell(signals: PreviewSignals, stacked: bool) -> AnyView {
    let (group, image) = (signals.group, signals.image);
    let style = move || {
        let spread = image.boards.with(BoardsView::is_spread);
        let mut style = shell_style(stacked, image.image.get(), group.shown());
        style.set_background(spread.then_some(SemanticColorRole::Subtle));
        style
    };
    let (previous, next) = peeks(image, group);
    widget(Stack::column(0.0).style(untrack(style)))
        .prop::<NodeStyle, StyleField>(style)
        .children((
            preview_box(signals.content, signals.surface, signals.media, image),
            group_list::group_card(group, stacked),
            previous,
            next,
            page_position(image, group),
        ))
        .key("inspect-preview-shell")
        .on_cx(|_, event: &SizeChanged, cx| {
            cx.dispatch_program_all(image_message(ImageViewMessage::PageSized(event.height)));
        })
        .into_any()
}

/// 图片（`bleed`）铺满这一栏，适合窗口时自己按 [`PAGE_INSET`] 留边；别的内容照同样的边距排。
/// 有同组列表时不写第几项，下面只留和上面一样多。
fn shell_style(stacked: bool, bleed: bool, grouped: bool) -> NodeStyle {
    let frame = if stacked {
        // 详情跟在下面，开头要露得出来，所以不占满窗口。
        let frame = files_style::column(SpacingStep::Lg)
            .grow(0.0)
            .shrink(0.0)
            .min_height(LengthSpec::Px(STACKED_STAGE));
        if grouped {
            frame
        } else {
            frame.height(LengthSpec::Px(STACKED_STAGE))
        }
    } else {
        Stack::fill_column(0.0)
            .gap_theme(SpacingStep::Lg)
            .min_height(LengthSpec::Px(0.0))
    };
    frame
        .min_width(LengthSpec::Px(0.0))
        .with_layout(|layout| {
            if !stacked {
                layout.flex_basis = Some(LengthSpec::Px(0.0));
            }
            layout.position = PositionSpec::Relative;
            layout.overflow_x = OverflowSpec::Hidden;
            layout.overflow_y = OverflowSpec::Hidden;
            if !bleed {
                let bottom = if grouped {
                    PAGE_INSET.top
                } else {
                    PAGE_INSET.bottom
                };
                // 这几个数和图片留边、两边露出来的宽是一套，不是间距档。
                tiers::pad_px(layout, PAGE_INSET.x, PAGE_INSET.top, bottom);
            }
        })
        .node_style()
}

/// 右边的详情：顶上几个图标不动，下面从名字往下滚动，次序和文件详情一样。滚动区按预览目标取键。
fn stats(
    signals: PreviewSignals,
    metadata: MetadataSignals,
    stacked: bool,
    key: &MainKey,
) -> AnyView {
    let facts = widget(
        files_style::column(SpacingStep::Xxs)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        inspect_library::fact_column(signals.facts),
        inspect_metadata_view::metadata_link(metadata),
    ));
    let rows = widget(
        files_style::column(SpacingStep::Xxl)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .with_layout(|layout| {
                tiers::padding(layout, &Edge::X, DETAIL_INSET);
                tiers::padding(layout, &[Edge::Top], SpacingStep::Md);
                tiers::padding(layout, &[Edge::Bottom], DETAIL_INSET);
            }),
    )
    .children((
        titles(signals.head),
        match key.launch {
            true => {
                inspect_metadata_view::words_around(metadata, launch_page::buttons(signals.launch))
            }
            false => inspect_metadata_view::metadata_words(metadata),
        },
        // 图标的配色没有用处。
        (!key.launch).then(|| swatch_strip(move || signals.palette.get())),
        // 字体自己写的那几行在前，收了多少字和文件多大接在后面。
        match key.font {
            Some(_) => (
                plugin_block_list(signals.blocks, "preview-plugin"),
                widget(files_style::column(SpacingStep::Xxs).width(LengthSpec::Fill))
                    .children((font_page::counted(signals.font), facts)),
            )
                .into_any(),
            // 多大由宿主按现在朝上的轴写，贴图是资源库里的图片。
            None if key.model => (
                widget(files_style::column(SpacingStep::Xs).width(LengthSpec::Fill)).children((
                    model_page::sides(signals.model),
                    plugin_block_list(signals.blocks, "preview-plugin"),
                )),
                facts,
                model_page::picture_list(signals.model),
            )
                .into_any(),
            None if key.launch => (
                launch_page::aside(signals.launch),
                plugin_block_list(signals.blocks, "preview-plugin"),
                inspect_metadata_view::metadata_link(metadata),
            )
                .into_any(),
            None => (
                facts,
                inspect_library::motion_hint(signals.facts),
                plugin_block_list(signals.blocks, "preview-plugin"),
                design_page::aside(signals.design),
            )
                .into_any(),
        },
        // 压缩包里的文件：取出来，放在哪。
        super::super::archive_page::take_section(metadata.take()),
        completion::completion_section(metadata.completion()),
        inspect_metadata_view::metadata_more(metadata),
    ));
    let scroll = widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.width = Some(LengthSpec::Fill);
        layout.min_height = Some(LengthSpec::Px(0.0));
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = (!stacked).then_some(LengthSpec::Px(0.0));
    }))
    .children((rows,))
    .key(format!("preview-stats-{}", key.scope));
    let top = widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .grow(0.0)
            .shrink(0.0)
            .with_layout(|layout| {
                tiers::padding(layout, &Edge::X, DETAIL_INSET);
                tiers::pad_px(layout, 0.0, CORNER_Y, 0.0);
            }),
    )
    .children((actions(signals.head),));
    let column = Stack::column(0.0)
        .min_width(LengthSpec::Px(0.0))
        .grow(0.0)
        .shrink(0.0)
        .with_layout(|layout| {
            layout.width = Some(if stacked {
                LengthSpec::Fill
            } else {
                LengthSpec::Px(DETAIL_WIDTH)
            });
            if !stacked {
                layout.min_height = Some(LengthSpec::Px(0.0));
                layout.height = Some(LengthSpec::Fill);
            }
        });
    widget(column)
        .children((top, scroll))
        .key("inspect-preview-detail")
        .into_any()
}

/// 详情左右和底下的边距。
const DETAIL_INSET: SpacingStep = SpacingStep::Page;

pub(super) fn text(
    label: &str,
    size: f32,
    weight: TextWeight,
    role: SemanticColorRole,
    line_height: f32,
) -> Text {
    let mut node = files_style::text(label, size, weight, role, line_height);
    std::sync::Arc::make_mut(&mut node.style.layout).min_width = Some(LengthSpec::Px(0.0));
    node
}

#[cfg(test)]
mod lead_tests;

#[cfg(test)]
mod fact_tests;
