//! 文件路由（常驻）：文件面板，含回收站、智能文件夹和文件预览。
//!
//! 主体固定高度，由面板内部自己滚。分支只在进入路由时建一次，
//! 同步时只写信号：文件列的头部、列表、详情，元数据编辑区和预览页各有自己的信号组。首页外框上方是
//! 常驻筛选栏，它的信号是各首页路由共用的那一份（`RouteSignals::filter`），不在这里另存。
//!
//! 播放条在工作台左列底下和预览页底部各一处，哪一处露出来就在哪里建，用同一份信号
//! （`shell/player_view/bar.rs`）。

use nana_ui::runtime::view::{AnyView, IntoView, widget};
use nana_ui::runtime::{LengthSpec, Stack};

use super::ShellViewModel;
use super::files_view::{self, ColumnSignals};
use super::hot::HotSignals;
use super::inspect_metadata_view::MetadataSignals;
use super::inspect_search_view::{FilterBarSignals, resident_filter_bar};
use super::inspect_view::PreviewSignals;
use super::player_view::bar::BarSignals;
use super::route_home::home_page;

/// 文件路由的常驻信号。
#[derive(Clone, Copy)]
pub(crate) struct FilesRouteSignals {
    column: ColumnSignals,
    metadata: MetadataSignals,
    preview: PreviewSignals,
    bar: BarSignals,
}

impl FilesRouteSignals {
    /// 在主区块的常驻作用域里建信号，初值是这一刻的投影。
    pub(crate) fn new(model: &ShellViewModel) -> Self {
        Self {
            column: ColumnSignals::new(model),
            metadata: MetadataSignals::new(model),
            preview: PreviewSignals::new(model),
            bar: BarSignals::new(model),
        }
    }

    /// 写入投影，每组只写变了的信号。
    pub(crate) fn write(&self, model: &ShellViewModel) {
        self.column.write(model);
        self.metadata.write(model);
        self.preview.write(model);
        self.bar.write(model);
    }
}

/// 文件路由的分支：首页外框（左右 24、上下 20），常驻筛选栏在上，下面是固定高度的主体。
pub(super) fn view(
    filter: FilterBarSignals,
    signals: FilesRouteSignals,
    hot: HotSignals,
) -> AnyView {
    let column = files_view::file_column(
        signals.column,
        signals.metadata,
        signals.preview,
        signals.bar,
        hot,
    );
    let body = widget(Stack::fill_column(0.0).min_height(LengthSpec::Px(0.0)))
        .children((column,))
        .key("workspace-page-body");
    home_page(Some(resident_filter_bar(filter)), body.into_any())
}

#[cfg(test)]
mod tests;
