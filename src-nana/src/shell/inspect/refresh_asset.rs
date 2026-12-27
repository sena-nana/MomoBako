//! 同一个仓库刷新以后重读素材详情。
//!
//! 同一仓库原地刷新时，摘要一到，当前素材还在这份摘要里就重读它，否则改记第一个。
//! 先清掉详情卡上叠着的元数据，再请求 `getAssetDetail`。
//! 选中的路径、预览页和播放都不换。编辑器有未保存的改动时不覆盖草稿，只并进别处改的。

use crate::backend::services::repository::{AssetDetail, RepositorySnapshot};

use super::super::ShellViewModel;
use super::super::status::FailureSource;
use super::{InspectEffect, InspectState};

impl ShellViewModel {
    /// 摘要到了就排一次重读。没有可记的素材时只清掉叠层。
    pub(in crate::shell) fn reload_asset_after_refresh(&mut self, snapshot: &RepositorySnapshot) {
        let previous = self.inspect.current_asset_id().map(str::to_string);
        let chosen = previous
            .as_deref()
            .filter(|id| snapshot.assets.iter().any(|asset| asset.asset_id == *id))
            .map(str::to_string)
            .or_else(|| snapshot.assets.first().map(|asset| asset.asset_id.clone()))
            .filter(|id| !id.trim().is_empty());
        self.files.clear_detail_metadata();
        let Some(asset_id) = chosen else {
            eprintln!("Nana 刷新后的摘要里没有素材，不重读详情");
            return;
        };
        if previous.as_deref() != Some(asset_id.as_str()) {
            eprintln!("Nana 刷新后当前素材不在摘要里，改记第一个：{asset_id}");
        }
        let repo_id = snapshot.repository.repo_id.clone();
        self.inspect.queue_refresh_asset(repo_id, asset_id);
    }

    /// 重读的结果。别的仓库丢掉。失败只记日志，不写进全局错误，免得文件列整页变红。
    pub(in crate::shell) fn note_refresh_asset(&mut self, result: Result<AssetDetail, String>) {
        let detail = match result {
            Ok(detail) => detail,
            Err(error) => {
                eprintln!("Nana 刷新后重读素材详情失败：{error}");
                let repo_id = self.workspace.active_repo_id.clone();
                if let Some(reason) = self.inspect.retry_batch_reload(repo_id.as_deref()) {
                    eprintln!("Nana 写整组后两次都没读回素材详情，编辑器先停住");
                    self.status.fail(FailureSource::Asset, reason);
                }
                return;
            }
        };
        self.inspect.settle_batch_write(&detail);
        if self.workspace.active_repo_id.as_deref() != Some(detail.summary.repo_id.as_str()) {
            eprintln!(
                "Nana 忽略别的仓库的刷新素材详情：{}",
                detail.summary.repo_id
            );
            return;
        }
        self.files.note_detail_metadata(&detail);
        if self.inspect.current_asset_id() == Some(detail.summary.asset_id.as_str()) {
            self.inspect.progress = detail.progress.clone();
        }
        self.inspect
            .note_refreshed_detail(&detail, selected_asset_id(&self.files));
    }
}

impl InspectState {
    /// 排一次刷新重读。和单击的 `LoadAsset` 分开，回来不改选中路径。
    pub(in crate::shell) fn queue_refresh_asset(&mut self, repo_id: String, asset_id: String) {
        self.effects
            .push(InspectEffect::ReloadAsset { repo_id, asset_id });
    }

    /// 读回的就是当前选中或打开的文件、而且没有未保存改动时，编辑器换成服务器上的值。
    /// 草稿还脏着时只把别处改的并进来、换上新的版本号，存的时候才不会撞上。不是这一条的编辑器不动。
    /// 路径和预览都不改。
    pub(in crate::shell) fn note_refreshed_detail(
        &mut self,
        detail: &AssetDetail,
        selected_asset_id: Option<&str>,
    ) {
        let asset_id = detail.summary.asset_id.as_str();
        // 从同组列表或播放集打开的文件不一定在当前列表里，编辑器自己记着的也算。
        if selected_asset_id != Some(asset_id) && self.asset_id.as_deref() != Some(asset_id) {
            eprintln!("Nana 刷新读回的素材不是当前选中的文件，编辑器不换：{asset_id}");
            return;
        }
        if self.dirty() {
            eprintln!("Nana 刷新读回的素材详情不覆盖还没保存的编辑：{asset_id}");
            // 正在保存的等保存的结果，已经报了冲突的等用户选，比手上旧的不用。
            let settled = !self.saving && self.conflict.is_empty();
            let newer = detail.summary.version > self.expected_version;
            if settled && newer && self.asset_id.as_deref() == Some(asset_id) {
                self.merge_server(detail);
            }
            return;
        }
        let draft = super::MetadataDraft::from_detail(detail);
        self.asset_id = Some(asset_id.to_string());
        self.repo_id = Some(detail.summary.repo_id.clone());
        self.expected_version = detail.summary.version;
        self.progress = detail.progress.clone();
        self.history.note(detail);
        self.virtual_asset = detail.summary.is_virtual;
        self.local_absolute_path = detail.summary.local_absolute_path.clone();
        self.baseline = draft.clone();
        self.draft = draft;
    }
}

/// 当前选中那一行的素材 id。目录、分类和智能文件夹结果都认。
pub(in crate::shell) fn selected_asset_id(files: &super::super::files::FilesState) -> Option<&str> {
    let path = files.primary.as_deref()?;
    files
        .rows
        .iter()
        .chain(files.virtual_rows.iter())
        .chain(files.category_rows.iter())
        .find(|row| row.path == path)
        .and_then(|row| row.asset_id.as_deref())
        .filter(|id| !id.is_empty())
}
