//! 「存为智能文件夹」：把搜索正在用的全部条件填进智能文件夹对话框，用户起个名字再保存。

use super::super::super::ShellViewModel;
use super::super::super::collections::order;
use super::super::super::sidebar::SmartFolderDraft;

/// 打开对话框，条件和顺序一起带上，文件夹和搜索的范围一致。
/// 手动次序只在排过的那个地方有，存的是换成它以前的排序。没有条件、没有资源库或仓库不可用时不打开。
pub(in crate::shell) fn open(model: &mut ShellViewModel) {
    let repo_id = model.workspace.active_repo_id.as_deref();
    if model.navigation_locked() || repo_id.is_none() || !model.inspect.can_save_search() {
        eprintln!("Nana 当前搜索不能存为智能文件夹");
        return;
    }
    let mut query = model.inspect.search_request(repo_id).query;
    order::plain(model, &mut query.sort);
    model.sidebar.open_smart_draft(SmartFolderDraft {
        open: true,
        query,
        ..SmartFolderDraft::default()
    });
}
