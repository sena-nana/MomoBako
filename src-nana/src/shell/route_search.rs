//! 搜索路由（常驻）：有仓库时的搜索结果，以及还没有资源库时的搜索面板。
//!
//! 按条件找出来的结果是文件网格，搜索面板只列在全部资源库里找到的。两条路由的分支只在进入时建一次，
//! 之后同步只写 [`SearchPanelSignals`]。外框和滚动主体是首页共用的那一套（`route_home.rs`）。

use nana_ui::runtime::view::AnyView;

use super::inspect_search_view::{SearchPanelSignals, resident_search_panel};
use super::route_home::{home_page, home_scroll};

/// 有仓库时的搜索结果：纵向滚动的搜索面板。
pub(super) fn view(search: SearchPanelSignals) -> AnyView {
    let panel = super::workbench::page(vec![resident_search_panel(search)]);
    home_page(home_scroll(
        "workspace-page-scroll-HasRepository-Search",
        panel,
    ))
}

/// 没有资源库时标题栏搜索也会切到搜索面板，由搜索面板画「还没有可搜索的资源库」。
pub(super) fn empty_library(search: SearchPanelSignals) -> AnyView {
    home_page(home_scroll(
        "workspace-page-scroll-EmptyRepository-Search",
        resident_search_panel(search),
    ))
}

#[cfg(test)]
mod tests;
