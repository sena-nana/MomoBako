//! 界面里认一个素材、认选中的几项用的键。
//!
//! 素材编号由文件夹里写着的资源库编号和路径算出来，两个资源库可以带着同一个编号（整个文件夹复制出来的），
//! 里面的素材编号就完全一样。跨过切换资源库还留着的状态、晚到的结果，都要连本机的资源库编号一起比。

use super::ShellViewModel;
use crate::backend::services::repository::AssetSummary;

/// 哪个资源库的哪个素材。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct AssetKey {
    pub(crate) repo_id: String,
    pub(crate) asset_id: String,
}

impl AssetKey {
    pub(crate) fn new(repo_id: impl Into<String>, asset_id: impl Into<String>) -> Self {
        Self {
            repo_id: repo_id.into(),
            asset_id: asset_id.into(),
        }
    }

    pub(crate) fn of(summary: &AssetSummary) -> Self {
        Self::new(&summary.repo_id, &summary.asset_id)
    }
}

/// 哪个资源库里选中的哪几项。先后不算：同样几项怎么选出来的都是同一个。
///
/// 给选中的几项打到一半的字、改到一半的来源网址按它记，换了选择就不是它，选回来还是。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct SelectionKey {
    pub(crate) repo_id: String,
    /// 排好序的。
    paths: Vec<String>,
}

impl SelectionKey {
    fn new(repo_id: &str, selected: &[String]) -> Self {
        let mut paths = selected.to_vec();
        paths.sort_unstable();
        Self {
            repo_id: repo_id.to_string(),
            paths,
        }
    }

    /// 现在选中的；没有打开资源库，或者一项也没选时没有。
    pub(crate) fn current(model: &ShellViewModel) -> Option<Self> {
        let repo_id = model.workspace.active_repo_id.as_deref()?;
        let selected = model.files.selected_paths();
        (!selected.is_empty()).then(|| Self::new(repo_id, selected))
    }

    /// 现在选中的正好是这几项。每次同步都问，所以不另外排一遍。
    pub(crate) fn is_current(&self, model: &ShellViewModel) -> bool {
        let selected = model.files.selected_paths();
        model.workspace.active_repo_id.as_ref() == Some(&self.repo_id)
            && selected.len() == self.paths.len()
            && selected
                .iter()
                .all(|path| self.paths.binary_search(path).is_ok())
    }
}
