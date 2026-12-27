//! 当前仓库的位置上换成了别的资源库（换了 U 盘、文件夹整个换掉）。
//!
//! 后端按「是哪一个资源库」登记，换上来的有自己的编号，原来那个从列表里收起来。界面跟着切到现在在那里的那个，不提示。

//! 手上有没存好的改动、开着对话框或者正在改名时先不切：那些都是给原来那个资源库的，一切就没了。存不进去照平常的失败提示，
//! 等用户放下再切。

use super::super::ShellViewModel;
use super::super::view_part_overlay::OverlayKey;
use super::{WorkspaceRepository, WorkspaceState};

impl WorkspaceState {
    /// 换上重读的列表以前记下：当前仓库不在新列表里，它原来在哪。
    pub(in crate::shell) fn note_replaced(&mut self, items: &[WorkspaceRepository]) {
        let current = self.active_repository();
        let gone =
            current.filter(|current| !items.iter().any(|item| item.repo_id == current.repo_id));
        if let Some(gone) = gone {
            self.vanished_from = Some(gone.path.clone());
        }
    }

    /// 当前仓库不在列表里时，它原来的位置上现在是哪一个。
    pub(super) fn replacement(&self) -> Option<String> {
        if self.active_repository().is_some() {
            return None;
        }
        let path = self.vanished_from.as_ref()?;
        let mut items = self.repositories.iter();
        let now = items.find(|item| item.path == *path)?;
        Some(now.repo_id.clone())
    }
}

/// 现在切走会丢掉手上的东西。
pub(in crate::shell) fn holds(model: &ShellViewModel) -> bool {
    model.inspect.being_edited()
        || model.inspect.conflicted()
        || model.files.mutating
        || model.workspace.missing_busy()
        || OverlayKey::of(model).is_some_and(|key| key != OverlayKey::ImageFull)
}

/// 每次归约以后看一眼：当前仓库的位置上换成了别的，手上也空着，就切过去。
pub(in crate::shell) fn settle(model: &mut ShellViewModel) {
    let Some(now) = model.workspace.replacement() else {
        return;
    };
    if !model.workspace.content_loaded() || holds(model) {
        return;
    }
    eprintln!("Nana 当前仓库的位置上换成了别的资源库，切过去：{now}");
    model.workspace.select_repository(&now);
}

#[cfg(test)]
mod tests {
    use crate::backend::services::repository::{LibraryStamp, RepositorySummary};
    use crate::shell::data_load_tests::summary;
    use crate::shell::files::FileDialog;
    use crate::shell::host_events::HostMessage;
    use crate::shell::workspace::WorkspaceDialog;
    use crate::shell::workspace_refresh::SilentMessage;
    use crate::shell::{
        DeleteMode, InspectEffect, InspectMessage, ShellMessage, ShellViewModel, StartupStatus,
        WorkspaceEffect, WorkspaceRepository,
    };

    fn library(repo_id: &str, created_at: &str) -> RepositorySummary {
        RepositorySummary {
            path: "/盘".into(),
            library: Some(LibraryStamp {
                library_id: "写着的编号".into(),
                created_at: created_at.into(),
            }),
            ..summary(repo_id, "ready")
        }
    }

    fn ready() -> ShellViewModel {
        let mut model = ShellViewModel::default();
        let current = WorkspaceRepository::from_summary(&library("原来的", "一"));
        model.workspace.present_repository(current);
        model.workspace.take_effects();
        model
    }

    fn silent_list(model: &mut ShellViewModel) {
        let list = vec![summary("别的", "ready"), library("换上来的", "二")];
        model.reduce(ShellMessage::SilentWorkspace(SilentMessage::Repositories(
            Ok(list),
        )));
    }

    fn syncs(model: &mut ShellViewModel, wanted: &str) -> bool {
        model.workspace.take_effects().iter().any(
            |effect| matches!(effect, WorkspaceEffect::SyncRepository { repo_id, .. } if repo_id == wanted),
        )
    }

    /// 当前位置上换成了别的资源库：听到它的动静就重读列表，切到现在在那里的那个，不是列表里第一个。
    #[test]
    fn the_shell_follows_the_library_that_is_there_now() {
        let mut model = ready();
        model.reduce(ShellMessage::Host(HostMessage::StructureUpdated {
            repo_id: "换上来的".into(),
            reason: "watcher".into(),
        }));
        let effects = model.workspace.take_effects();
        assert_eq!(effects, vec![WorkspaceEffect::RefreshRepositoriesSilent]);
        silent_list(&mut model);
        assert_eq!(model.workspace.active_repo_id.as_deref(), Some("换上来的"));
        assert!(syncs(&mut model, "换上来的"));
        // 已经在列表里的别的资源库有动静，和以前一样不管。
        model.workspace.startup.finish();
        model.reduce(ShellMessage::Host(HostMessage::StructureUpdated {
            repo_id: "别的".into(),
            reason: "watcher".into(),
        }));
        assert!(model.workspace.take_effects().is_empty());
    }

    /// 用户自己点刷新时一样。
    #[test]
    fn a_full_refresh_follows_too() {
        let mut model = ready();
        model.workspace.request_repository_refresh();
        let generation = model.workspace.list_generation;
        model.reduce(ShellMessage::WorkspaceListLoaded {
            generation,
            result: Ok(vec![summary("别的", "ready"), library("换上来的", "二")]),
        });
        assert_eq!(model.workspace.active_repo_id.as_deref(), Some("换上来的"));
    }

    /// 删除带着打开对话框时的那个资源库，中间列表重读过也不变；没删成的写明原因、重读列表，关了对话框再切过去。
    #[test]
    fn deleting_names_the_library_the_dialog_was_opened_for() {
        let mut model = ready();
        let confirmed = library("原来的", "一").library;
        model.workspace.open_delete_dialog();
        // 同一条登记、文件夹里却是另一个的列表不该改掉对话框里的。
        model.workspace.repositories[0].library = library("原来的", "三").library;
        assert!(model.workspace.confirm_delete(DeleteMode::DeleteFolder));
        assert_eq!(
            model.workspace.take_effects(),
            vec![WorkspaceEffect::DeleteRepository {
                repo_id: "原来的".into(),
                library: confirmed,
                mode: DeleteMode::DeleteFolder,
            }]
        );
        model.reduce(ShellMessage::MissingDeleteFinished(Err("认不出".into())));
        assert_eq!(
            model.workspace.take_effects(),
            vec![WorkspaceEffect::RefreshRepositoriesSilent]
        );
        silent_list(&mut model);
        assert_eq!(model.workspace.active_repo_id.as_deref(), Some("原来的"));
        assert_eq!(model.workspace.startup.status, StartupStatus::Ready);
        assert!(matches!(
            model.workspace.dialogs.last(),
            Some(WorkspaceDialog::Delete(dialog)) if dialog.error == "认不出"
        ));
        assert!(!model.workspace.confirm_delete(DeleteMode::DeleteFolder));
        model.reduce(ShellMessage::MissingCloseDelete);
        assert_eq!(model.workspace.active_repo_id.as_deref(), Some("换上来的"));
        assert!(syncs(&mut model, "换上来的"));
    }
    /// 没存好的改动、没处理的冲突、开着的改名框都是给原来那个资源库的：先不切，草稿留着，存也只往原来那个存。
    #[test]
    fn unsaved_work_stays_until_the_user_is_done() {
        for full_refresh in [false, true] {
            let mut model = ready();
            let mut detail = crate::shell::preview_fixture::detail("a.png", &Default::default(), 1);
            detail.summary.repo_id = "原来的".into();
            model.inspect.note_detail(&detail);
            model.reduce(ShellMessage::Inspect(InspectMessage::SetComment(
                "草稿".into(),
            )));
            if full_refresh {
                model.workspace.request_repository_refresh();
                let generation = model.workspace.list_generation;
                model.reduce(ShellMessage::WorkspaceListLoaded {
                    generation,
                    result: Ok(vec![summary("别的", "ready"), library("换上来的", "二")]),
                });
            } else {
                silent_list(&mut model);
            }
            let stays = |model: &ShellViewModel| {
                assert_eq!(model.workspace.active_repo_id.as_deref(), Some("原来的"));
                assert!(model.inspect.dirty());
            };
            stays(&model);
            model.reduce(ShellMessage::Inspect(InspectMessage::SaveMetadata));
            let effects = model.inspect.take_effects();
            assert!(effects.iter().any(|effect| matches!(
                effect,
                InspectEffect::SaveMetadata { repo_id, .. } if repo_id == "原来的"
            )));
            stays(&model);
            let failed = InspectMessage::MetadataSaved(Err("那里现在是另一个资源库".into()));
            model.reduce(ShellMessage::Inspect(failed));
            stays(&model);
            // 用户自己放下了，再切。
            model.reduce(ShellMessage::Inspect(InspectMessage::SetComment(
                String::new(),
            )));
            assert_eq!(model.workspace.active_repo_id.as_deref(), Some("换上来的"));
        }

        let mut model = ready();
        model.files.dialog = FileDialog::Rename;
        silent_list(&mut model);
        assert_eq!(model.workspace.active_repo_id.as_deref(), Some("原来的"));
        model.files.dialog = FileDialog::Closed;
        silent_list(&mut model);
        assert_eq!(model.workspace.active_repo_id.as_deref(), Some("换上来的"));
    }
}
