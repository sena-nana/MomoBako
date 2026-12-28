//! 界面里认一个素材用的键。
//!
//! 素材编号由文件夹里写着的资源库编号和路径算出来，两个资源库可以带着同一个编号（整个文件夹复制出来的），
//! 里面的素材编号就完全一样。跨过切换资源库还留着的状态、晚到的结果，都要连本机的资源库编号一起比。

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
