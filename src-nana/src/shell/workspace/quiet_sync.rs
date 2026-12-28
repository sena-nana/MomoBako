//! 打开资源库以后在后台补的那次同步。
//!
//! 完整同步过的资源库（`WorkspaceRepository::synced`）打开时直接读上次的内容，首屏出来以后才同步。同步期间状态区
//! 写「正在同步仓库状态」，别的照常用。做完了只有真有变化才静默重读，走的和监听报来的结构更新是同一条路
//! （`host_events.rs`），选中、滚动位置、打开着的预览、对话框和草稿都不动；失败写进状态区，也静默重读一次：前面几段可能
//! 已经写进去了；资源库列表一起重读，可能是盘拔掉了，或者位置上换成了别的资源库。
//!
//! 换到别的资源库时取消；同一个资源库又从头同步时不取消，后端把两次并成一次，由新的那次接手，这里的结果作废。

use super::super::status::FailureSource;
use super::super::{ShellViewModel, host_events};
use super::{WorkspaceEffect, WorkspaceState};

/// 在跑的一次后台同步。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuietSync {
    pub repo_id: String,
    /// 第几次，用来认结果，也是取消时用的号。
    pub token: u64,
}

impl WorkspaceState {
    /// 首屏出来了，要补同步的话现在开始。
    pub(super) fn begin_quiet_sync(&mut self) {
        if !std::mem::take(&mut self.sync_owed) {
            return;
        }
        let Some(repo_id) = self.active_repo_id.clone() else {
            return;
        };
        self.quiet_syncs += 1;
        let token = self.quiet_syncs;
        self.quiet_sync = Some(QuietSync {
            repo_id: repo_id.clone(),
            token,
        });
        self.effects
            .push(WorkspaceEffect::SyncQuietly { repo_id, token });
    }

    /// 这个资源库又要从头打开或者从头同步：不再等后台那次的结果。
    pub(super) fn forget_quiet_sync(&mut self) {
        self.sync_owed = false;
        self.quiet_sync = None;
    }

    /// 换走了：后台那次停下。
    pub(super) fn stop_quiet_sync(&mut self) {
        self.sync_owed = false;
        if let Some(sync) = self.quiet_sync.take() {
            self.effects
                .push(WorkspaceEffect::StopQuietSync { token: sync.token });
        }
    }

    /// 后台同步的结果到了，是现在等着的那一次才交回它的资源库。
    fn take_quiet_sync(&mut self, token: u64) -> Option<String> {
        let sync = self.quiet_sync.take_if(|sync| sync.token == token);
        if sync.is_none() {
            eprintln!("Nana 忽略过期的后台同步结果：第 {token} 次");
        }
        sync.map(|sync| sync.repo_id)
    }
}

/// 后台同步做完了。`result` 是内容有没有变。
pub(in crate::shell) fn note_finished(
    model: &mut ShellViewModel,
    token: u64,
    result: Result<bool, String>,
) {
    let Some(repo_id) = model.workspace.take_quiet_sync(token) else {
        return;
    };
    match result {
        Ok(true) => host_events::refresh_structure(model, &repo_id, "opened"),
        Ok(false) => eprintln!("Nana 后台同步完成，内容没有变：{repo_id}"),
        Err(error) => {
            eprintln!("Nana 后台同步资源库失败：{error}");
            model.status.fail(
                FailureSource::Repository,
                format!("同步资源库失败：{error}"),
            );
            // 同步分段写，失败以前写进去的已经算数，照有变化重读一次；读不出来的只记日志。
            host_events::refresh_structure(model, &repo_id, "sync-failed");
            let effects = &mut model.workspace.effects;
            if !effects.contains(&WorkspaceEffect::RefreshRepositoriesSilent) {
                effects.push(WorkspaceEffect::RefreshRepositoriesSilent);
            }
        }
    }
}

#[cfg(test)]
mod tests;
