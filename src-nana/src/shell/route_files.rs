//! 文件路由（常驻）：文件面板，含回收站、智能文件夹和文件预览。
//!
//! 主体固定高度，由面板内部自己滚。分支只在进入路由时建一次，
//! 同步时只写信号：文件列的头部、列表、详情，元数据编辑区和预览页各有自己的信号组。条件在标题栏的
//! 搜索框里（`shell/finder_view.rs`），不在这里。
//!
//! 播放条在工作台左列底下和预览页底部各一处，哪一处露出来就在哪里建，用同一份信号
//! （`shell/player_view/bar.rs`）。

use nana_ui::runtime::view::{AnyView, IntoView, widget};
use nana_ui::runtime::{LengthSpec, Stack};

use super::ShellViewModel;
use super::files_view::{self, ColumnSignals};
use super::hot::HotSignals;
use super::inspect_metadata_view::MetadataSignals;
use super::inspect_view::PreviewSignals;
use super::player_view::bar::BarSignals;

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

/// 文件路由的分支：固定高度的主体，页边由工作台自己留。
pub(super) fn view(signals: FilesRouteSignals, hot: HotSignals) -> AnyView {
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
    widget(Stack::fill_column(0.0).min_height(LengthSpec::Px(0.0)))
        .children((body,))
        .key("workspace-page")
        .into_any()
}

#[cfg(test)]
mod tests;
