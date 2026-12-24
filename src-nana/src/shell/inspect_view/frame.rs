//! 文件预览页的外框。
//!
//! bg-elev 圆角面板，自上而下：一行页头（`frame/head.rs`）、正文两栏（左边预览框、同组列表和前后素材，
//! 右边 300px 的文件事实、颜色和元数据卡），最底下贴着播放条。正文在窗口不宽于 900px 时上下排。
//!
//! 常驻：外框、页头和底部播放条的位置只建一次，文件名、文件夹和按钮能不能点按字段绑定，
//! 按钮的处理器现读信号里的绝对路径。「返回」只收起预览，不重读目录。正文按「排法 + 预览目标」换一整块（滚动区回到顶部）；
//! 同一个目标里，预览框外框常驻，框里的内容按身份换（见 `shell/inspect_view/body.rs`），
//! 事实和元数据按字段绑定。

use nana_ui::runtime::view::{AnyView, IntoView, Signal, dynamic, signal, widget};
use nana_ui::runtime::{
    AlignSpec, LengthSpec, NodeStyle, RadiusTier, ScrollAxes, ScrollView, SemanticColorRole, Stack,
    Text,
};
use nana_ui_core::{SpacingStep, TextWeight};

use super::super::ShellViewModel;
use super::super::completion;
use super::super::files_view::bind::fill_container;
use super::super::files_view::style as files_style;
use super::super::group_list::{self, GroupSignals};
use super::super::image_view::showing_image;
use super::super::inspect_library::{self, FactsView};
use super::super::inspect_metadata_view::{self, MetadataSignals};
use super::super::plugin_ui::{PluginBlock, SurfaceView, UiPlace, plugin_block_list};
use super::body::{self, PreviewSnapshot};
use super::image_stage::{ImageSignals, neighbor_strip};
use super::preview_box::preview_box;
use crate::theme_map::tiers::{self, Edge};

mod facts;
mod head;
mod swatches;

pub(crate) use facts::*;
pub(in crate::shell) use head::preview_name;
#[cfg(test)]
pub(crate) use head::preview_open_target;
use head::{HeadView, head_view, header};
use swatches::displayed_palette;
pub(in crate::shell) use swatches::swatch_strip;

/// 窗口不宽于 900px 时，正文和页头改成单列。
pub(in crate::shell) const STACK_BREAKPOINT: f32 = 900.0;
/// 右侧文件事实卡宽度，对应 `--workspace-file-detail-width`。
const DETAIL_WIDTH: f32 = 300.0;
/// 正文两栏间距和正文四周的内边距，对应 `--workspace-file-detail-gap`。
const DETAIL_GAP_STEP: SpacingStep = SpacingStep::PageTight;

/// 正文的整块身份：在不在预览、排法和预览目标（滚动区键里的仓库和路径）。
/// 不在预览时预览页藏着，正文不建，免得为藏着的页面解码、编码预览内容。
#[derive(Clone, Debug, PartialEq)]
struct MainKey {
    previewing: bool,
    stacked: bool,
    /// 预览的是图片：右列把补全放到最后。
    image: bool,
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
    /// 右列最上面插件画的信息。
    blocks: Signal<Vec<PluginBlock>>,
    /// 预览框的高度；没有值时占满。
    media: Signal<Option<f32>>,
    facts: Signal<FactsView>,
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
    }
}

fn main_key(model: &ShellViewModel) -> MainKey {
    let previewing = super::super::files_view::previewing(model);
    let scope = if previewing {
        body::scope(model)
    } else {
        String::new()
    };
    MainKey {
        previewing,
        stacked: model.viewport_width <= STACK_BREAKPOINT,
        image: showing_image(model),
        scope,
    }
}

/// 预览页。`bar` 是页底的播放条。
pub(super) fn preview_page(
    signals: PreviewSignals,
    metadata: MetadataSignals,
    bar: AnyView,
) -> AnyView {
    let main = dynamic(signals.main, move |key: &MainKey| {
        main(key, signals, metadata)
    })
    .css(fill_container());
    widget(Stack::column(0.0).style(page_style()))
        .children((header(signals.head), main, bar))
        .key("inspect-preview-page")
        .into_any()
}

/// 外框：bg-elev、`--radius-2xl` 的面板，裁掉溢出，四边留一根发丝边宽。
fn page_style() -> NodeStyle {
    Stack::fill_column(0.0)
        .surface(SemanticColorRole::Surface)
        .radius(RadiusTier::Xxl)
        .min_height(LengthSpec::Px(0.0))
        .with_layout(|layout| {
            layout.flex_basis = Some(LengthSpec::Px(0.0));
            layout.overflow_x = nana_ui_core::OverflowSpec::Hidden;
            layout.overflow_y = nana_ui_core::OverflowSpec::Hidden;
            crate::theme_map::tiers::padding_by(
                layout,
                &crate::theme_map::tiers::Edge::ALL,
                crate::theme_map::tiers::hairline_expr(1.0),
            );
        })
        .node_style()
}

/// 正文：左边预览框、同组列表和前后素材，右边文件事实卡。单列时事实卡跟在下面，正文整体滚动。
/// 不在预览时没有正文。
fn main(key: &MainKey, signals: PreviewSignals, metadata: MetadataSignals) -> AnyView {
    if !key.previewing {
        return ().into_any();
    }
    let stacked = key.stacked;
    let frame = if stacked {
        Stack::fill_column(0.0).gap_theme(DETAIL_GAP_STEP)
    } else {
        Stack::fill_row(0.0)
            .gap_theme(DETAIL_GAP_STEP)
            .align(AlignSpec::Stretch)
    };
    let frame = crate::theme_map::tiers::pad_xy(frame, DETAIL_GAP_STEP, DETAIL_GAP_STEP)
        .min_height(LengthSpec::Px(0.0))
        .with_layout(|layout| {
            layout.flex_basis = Some(LengthSpec::Px(0.0));
            layout.flex_grow = Some(1.0);
            layout.flex_shrink = Some(1.0);
            layout.height = Some(LengthSpec::Fill);
        });
    let content = widget(frame)
        .children((
            preview_shell(signals, stacked),
            stats(signals, metadata, key),
        ))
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

/// 预览框、同组列表和前后素材那一排。没有同组列表时预览框铺满。
fn preview_shell(signals: PreviewSignals, stacked: bool) -> AnyView {
    let group = signals.group;
    let frame = if stacked {
        files_style::column(SpacingStep::Lg).min_height(LengthSpec::Px(360.0))
    } else {
        Stack::fill_column(0.0)
            .gap_theme(SpacingStep::Lg)
            .with_layout(|layout| {
                layout.flex_basis = Some(LengthSpec::Px(0.0));
                layout.overflow_x = nana_ui_core::OverflowSpec::Hidden;
                layout.overflow_y = nana_ui_core::OverflowSpec::Hidden;
            })
    };
    widget(
        frame
            .min_width(LengthSpec::Px(0.0))
            .min_height(LengthSpec::Px(0.0)),
    )
    .children((
        preview_box(
            signals.content,
            signals.surface,
            signals.media,
            signals.image,
        ),
        group_list::group_card(group, stacked),
        neighbor_strip(signals.image.strip),
    ))
    .key("inspect-preview-shell")
    .into_any()
}

/// 右侧事实卡：bg 底、`Xl` 圆角、`Xxxl` 内边距，行距 `Xl`，内容超高时卡内滚动。滚动区按预览目标取键。
fn stats(signals: PreviewSignals, metadata: MetadataSignals, key: &MainKey) -> AnyView {
    let MainKey {
        stacked,
        image,
        ref scope,
        ..
    } = *key;
    let blocks = signals.blocks;
    let completion = metadata.completion();
    let rule = || {
        widget(files_style::bottom_rule(
            Stack::column(0.0).width(LengthSpec::Fill),
        ))
    };
    let fill_in = move || {
        (
            completion::completion_section(completion, false),
            rule().visible(move || completion.shown()),
        )
    };
    let fill_in_last = move || {
        (
            rule().visible(move || completion.shown()),
            completion::completion_section(completion, false),
        )
    };
    let rows = widget(
        files_style::column(SpacingStep::Xl)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        plugin_block_list(blocks, "preview-plugin"),
        rule().visible(move || blocks.with(|blocks| !blocks.is_empty())),
        // 别的类型常要先补全信息；图片先看尺寸和颜色，补全放到最后。
        (!image).then(fill_in),
        inspect_library::fact_column(signals.facts),
        inspect_metadata_view::metadata_link(metadata),
        swatch_strip(move || signals.palette.get()),
        inspect_metadata_view::metadata_words(metadata),
        inspect_metadata_view::metadata_more(metadata),
        image.then(fill_in_last),
    ));
    let card = ScrollView::new(ScrollAxes::Vertical).with_layout(move |layout| {
        layout.width = Some(if stacked {
            LengthSpec::Fill
        } else {
            LengthSpec::Px(DETAIL_WIDTH)
        });
        layout.min_width = Some(LengthSpec::Px(0.0));
        layout.flex_grow = Some(0.0);
        layout.flex_shrink = Some(0.0);
        layout.min_height = Some(LengthSpec::Px(0.0));
        if !stacked {
            layout.height = Some(LengthSpec::Fill);
        }
        tiers::padding(layout, &Edge::ALL, SpacingStep::Xxxl);
    });
    let mut style = card.style.clone();
    style.set_background(Some(SemanticColorRole::Background));
    style.set_radius(Some(RadiusTier::Xl));
    widget(card.style(style))
        .children((rows,))
        .key(format!("preview-stats-{scope}"))
        .into_any()
}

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
