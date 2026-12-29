//! 打开着的合集：和按条件看的结果是同一个网格（`sidebar/filter_view.rs`），只是范围在这个合集里。
//! 所以在合集里照样能按条件找、换排序和布局，过期判断和静默重查也是同一套。

use super::super::ShellViewModel;
use super::super::inspect::search::finder;
use super::super::sidebar::reveal;
use super::super::workspace::WorkspacePanel;

/// 正在看的合集。
pub(crate) fn shown(model: &ShellViewModel) -> Option<&str> {
    if model.workspace.panel != WorkspacePanel::SmartFolder {
        return None;
    }
    let view = model.sidebar.filter_view()?;
    view.request.query.collection_id.as_deref()
}

/// 打开一个合集，从头看：在搜的条件不带过来，开着的预览收起来。
pub(super) fn open(model: &mut ShellViewModel, collection_id: &str) {
    model.collections.menu = None;
    if model.navigation_locked() || model.collections.get(collection_id).is_none() {
        eprintln!("Nana 合集现在打不开：{collection_id}");
        return;
    }
    model.collections.unfold_to(collection_id);
    let here = shown(model) == Some(collection_id);
    if !here || !model.inspect.criteria.is_empty() {
        model.inspect.enter_collection(collection_id);
        super::order::align(model);
    }
    reveal(model);
    model.leave_settings_page();
}

/// 重读以后正看着的合集没有了（删了、撤掉了新建）：有条件时改在整个资源库里找，没有时回到文件。
pub(super) fn leave_missing(model: &mut ShellViewModel) {
    let Some(id) = shown(model) else {
        return;
    };
    if model.collections.get(id).is_some() {
        return;
    }
    eprintln!("Nana 正看着的合集没有了：{id}");
    model.inspect.leave_collection();
    finder::rerun(model);
}
