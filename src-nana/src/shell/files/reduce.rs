//! 文件表面的消息归约：壳层入口 `reduce`、文件状态自己的分派 `FilesState::reduce`，
//! 以及 Escape 一层层关掉文件页浮层的顺序。
//!
//! 壳层入口先处理要读整个 ViewModel 的消息（外部拖放、导出的保存位置、标签菜单和新标签），再按当前
//! 仓库和面板算出 `FileContext` 交给文件状态；单击、双击和右键以后右侧详情跟去的文件也在这里换。

use super::super::archive_page;
use super::super::asset_key::AssetKey;
use super::super::collections;
use super::super::files_view;
use super::super::gather;
use super::super::input;
use super::super::inspect::InspectMessage;
use super::super::library_views::LibraryViewMessage;
use super::super::player::PlayerMessage;
use super::super::player::yield_files;
use super::super::sidebar::{GapMessage, SidebarMessage};
use super::super::status::FailureSource;
use super::super::tags::old_name;
use super::super::workspace::{WorkspaceEffect, WorkspacePanel};
use super::super::{ShellMessage, ShellViewModel};
use super::{
    FileContext, FileDialog, FileRow, FilesEffect, FilesMessage, FilesState, SelectionMode,
};
use crate::backend::services::repository::AssetDetail;

/// 文件页里 Escape 能关掉的一层。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilesLayer {
    Hardlink,
    Dialog,
}

impl FilesState {
    pub(in crate::shell) fn reduce(&mut self, ctx: &FileContext, message: FilesMessage) {
        match message {
            FilesMessage::SetDisplayMode(mode) => {
                self.set_display_mode(ctx, mode);
            }
            FilesMessage::SetView(key) => self.choose_view(key),
            FilesMessage::SetThumbnailScale(scale) => {
                self.thumbnail_scale = scale;
                self.effects.push(FilesEffect::PersistDisplayMode);
            }
            FilesMessage::SetSort(sort) => {
                self.set_sort(ctx, sort);
            }
            FilesMessage::RetryLibraryView => {
                eprintln!("Nana 没有打开库类型视图，不用重读");
            }
            FilesMessage::ActivateRow(path) => {
                self.activate_row(ctx, &path, SelectionMode::Replace);
            }
            FilesMessage::SelectAll => self.select_all(ctx),
            FilesMessage::ClearSelection => self.clear_selection(),
            FilesMessage::RequestDelete => self.request_delete(ctx),
            FilesMessage::ToggleDetail => {
                self.detail_hidden = !self.detail_hidden;
                self.effects.push(FilesEffect::PersistDisplayMode);
            }
            // 要按列表排法找目标行，在 `reduce` 里算。
            FilesMessage::MoveSelection(_) => {}
            // 结果要连带重读检视和摘要，在 `reduce` 里处理。
            FilesMessage::Batch(_)
            | FilesMessage::SourceEdit(_)
            | FilesMessage::RenameBatch(_)
            | FilesMessage::Organize(_) => {}
            FilesMessage::OpenRow(path) => self.open_row_message(ctx, &path),
            FilesMessage::OpenEntryMenu { path, x, y } => self.open_entry_menu(ctx, &path, x, y),
            FilesMessage::CloseEntryMenu => self.close_entry_menu(),
            FilesMessage::ArmMenuConfirm(item) => self.menu_pending = Some(item),
            FilesMessage::MenuBranchChanged {
                branch,
                source,
                inside,
            } if self.entry_menu.is_some() => self.menu_branch.note(source, branch, inside),
            // 菜单关掉以后才到的进出（节点拆掉时的离开）不再记。
            FilesMessage::MenuBranchChanged { .. } => {}
            FilesMessage::ListResized(width) => self.note_list_width(width),
            FilesMessage::ExitPreview => {
                eprintln!("Nana 预览返回要由壳层按正在看的文件收起");
            }
            // 打的标签名按素材记，在 `reduce` 里交给 `tags/old_name.rs`。
            FilesMessage::SetTagDraft(_)
            | FilesMessage::ToggleTagMenu
            | FilesMessage::TagMenuToggled(_)
            | FilesMessage::SubmitTagDraft(_) => {}
            // 选中以后还要打开检视的标签菜单，播放归播放器管，都在 `reduce` 里处理。
            FilesMessage::TagEntry(_) | FilesMessage::PlayEntry(_) => {}
            FilesMessage::CopyText(text) => {
                if text.is_empty() {
                    eprintln!("Nana 没有可复制的文字");
                } else {
                    self.effects.push(FilesEffect::CopyText(text));
                }
            }
            FilesMessage::RefreshThumbnail(path) => self.refresh_thumbnail(ctx, &path),
            FilesMessage::OpenPath(path) => {
                self.select_only = None;
                self.click_load = None;
                self.request_browse(ctx, &path);
            }
            FilesMessage::LoadMore => {
                self.load_more(ctx);
            }
            FilesMessage::OpenDialog(dialog) => {
                self.open_dialog(ctx, dialog);
            }
            FilesMessage::OpenEagle(mode) => {
                self.open_eagle(ctx, &mode);
            }
            FilesMessage::ImportMenuToggled(open) => self.set_import_menu(open),
            FilesMessage::ToggleEagleImport => self.toggle_eagle_menu(),
            // 文件夹对话框归侧栏管，在 `reduce` 里转过去。
            FilesMessage::CreateFolderHere => {}
            FilesMessage::DraftChanged(value) => self.set_draft(value),
            FilesMessage::CloseDialog => {
                self.close_dialog();
            }
            FilesMessage::SubmitDialog => {
                self.submit_dialog(ctx);
            }
            FilesMessage::DeleteSelected => {
                self.delete_selected(ctx);
            }
            FilesMessage::RestoreSelected => {
                self.restore_selected(ctx);
            }
            FilesMessage::RestoreAll => {
                self.mutate_trash(ctx, "restoreAll", Vec::new(), None);
            }
            FilesMessage::EmptyTrash => {
                self.mutate_trash(ctx, "empty", Vec::new(), None);
            }
            FilesMessage::SkipHardlink => {
                self.skip_hardlink();
            }
            FilesMessage::ConfirmHardlink => {
                self.confirm_hardlink(ctx);
            }
            FilesMessage::MutationSnapshot {
                result,
                created_name,
                ..
            } => match result {
                Ok(snapshot) => self.apply_mutation_snapshot(ctx, snapshot, created_name),
                Err(error) => self.note_mutation_failed(error),
            },
            FilesMessage::ProtocolFinished {
                result,
                reload,
                hardlinks,
                folder_tree,
                ..
            } => {
                // 先记树，再改选和重读。重读会换掉在途目录，不能拿它来判断这份协议结果过不过期。
                if result.is_ok() {
                    self.note_protocol_folder_tree(ctx, folder_tree);
                } else if folder_tree.is_some() {
                    eprintln!("Nana 协议失败，不把文件夹树写入侧栏");
                }
                self.note_protocol_finished(ctx, result, reload, hardlinks);
            }
            // 结果要写进工具页，由壳层入口处理。
            FilesMessage::EagleImportSettled { .. } => {}
            FilesMessage::HardlinksLoaded { epoch, result } => self.note_hardlinks(epoch, result),
            FilesMessage::HardlinksRefreshed { epoch, result } => {
                self.note_hardlinks_silent(epoch, result)
            }
            FilesMessage::HardlinksChecked {
                epoch,
                result: Ok(prompts),
            } => self.note_hardlinks_synced(epoch, prompts),
            FilesMessage::HardlinksChecked {
                epoch,
                result: Err(error),
            } => self.note_hardlinks_check_failed(epoch, &error),
            FilesMessage::HardlinkConfirmed { result, .. } => self.note_hardlink_confirmed(result),
            FilesMessage::NoteError(error) => self.note_error(error),
            FilesMessage::ThumbnailSaved { repo_id, path, .. }
                if ctx.repo_id.as_ref() != Some(&repo_id) =>
            {
                eprintln!("Nana 丢掉别的仓库的缩略图：{repo_id} {path}");
            }
            FilesMessage::ThumbnailSaved {
                path,
                thumbnail_path,
                custom,
                ..
            } => self.note_thumbnail_saved(&path, thumbnail_path, custom),
            FilesMessage::ThumbnailEnsured {
                repo_id,
                path,
                result,
            } => self.note_thumbnail_ensured(ctx, &repo_id, &path, result),
            // 次序可能变了要重查，在 `reduce` 里处理。
            FilesMessage::ContentLoaded { .. } => {}
            // 要读仓库和面板，在 `reduce` 里转成宿主拖放消息。
            FilesMessage::HostDrop(_) => {}
        }
    }

    /// Escape 现在能关掉文件页的哪一层：硬链接确认、文件对话框（右键菜单开着时 Escape 由
    /// 框架交给菜单）。变更进行中的对话框和处理中的硬链接确认（含确认以后等候选重读）不关，
    /// 没有可关的为 `None`。
    pub(crate) fn escape_layer(&self) -> Option<FilesLayer> {
        if self.dialog == FileDialog::Hardlink {
            (!self.hardlink_busy()).then_some(FilesLayer::Hardlink)
        } else if self.dialog != FileDialog::Closed && !self.mutating {
            Some(FilesLayer::Dialog)
        } else {
            None
        }
    }

    /// 元数据保存读回的素材：同一素材的文件行（当前目录和智能文件夹结果里的）换上读回的元数据和索引标签。
    pub(in crate::shell) fn note_saved_asset(
        &mut self,
        detail: &crate::backend::services::repository::AssetDetail,
    ) {
        let asset_id = detail.summary.asset_id.as_str();
        let edit = |row: &mut FileRow| {
            row.metadata = detail
                .metadata
                .iter()
                .map(|entry| (entry.key.clone(), entry.value.clone()))
                .collect();
            row.tags = detail.summary.tags.clone();
        };
        self.edit_assets(|id| id == asset_id, edit);
    }

    /// Escape 关掉文件页最上面的一层，顺序见 [`Self::escape_layer`]。没有可关的返回 false，交给壳层继续处理。
    pub(crate) fn dismiss_overlay(&mut self) -> bool {
        match self.escape_layer() {
            Some(FilesLayer::Hardlink) => self.skip_hardlink(),
            Some(FilesLayer::Dialog) => self.close_dialog(),
            None => false,
        }
    }
}

/// 素材详情读回来了：文件行和详情卡记下它。
pub(in crate::shell) fn note_detail(model: &mut ShellViewModel, detail: &AssetDetail) {
    model.files.note_detail_arrived(&detail.summary.path);
    model.files.note_detail_metadata(detail);
}

/// 元数据保存读回了服务器上的素材（成功或冲突都是服务器现在的样子）：文件行换上它的元数据和索引标签，
/// 详情导语、只读行和作品信息不再是保存前的旧值。
/// 正在叠的就是这份素材时，详情卡改用服务器现在的元数据，不留保存前的旧键。
pub(in crate::shell) fn note_saved(model: &mut ShellViewModel, message: &InspectMessage) {
    if let InspectMessage::MetadataSaved(Ok((_, detail))) = message {
        // 换资源库以前发出去的保存这时才回来，现在的列表里可能有编号一样的素材。
        let active = model.workspace.active_repo_id.as_ref();
        if active.is_some_and(|repo_id| *repo_id != detail.summary.repo_id) {
            return;
        }
        model.files.note_saved_asset(detail);
        model.files.refresh_detail_metadata(detail);
    }
}

/// 从卡片上播放：一组时依次放组里的，别的只放这一个。
fn play_entry(model: &ShellViewModel, path: &str) -> Option<ShellMessage> {
    let context = FileContext::from_model(model);
    let rows = super::grouping::fold(
        model.files.listed_rows(&context),
        model.files.folds_groups(),
    )
    .into_iter()
    .find(|card| card.lead.path == path)
    .map(|card| card.members.into_iter().cloned().collect::<Vec<_>>());
    let (Some(repo_id), Some(rows)) = (context.repo_id, rows) else {
        eprintln!("Nana 找不到要播放的文件：{path}");
        return None;
    };
    Some(ShellMessage::Player(PlayerMessage::PlayFiles {
        repo_id,
        rows,
    }))
}

/// 看着库类型视图时，排序、方向键和「回到当前文件夹」由视图接走。没接走时为 `None`。
fn by_library_view(
    model: &mut ShellViewModel,
    message: &FilesMessage,
) -> Option<Option<ShellMessage>> {
    let taken = match message {
        FilesMessage::SetSort(sort) => {
            let taken = collections::order::choose(model, sort)
                || model.set_found_sort(sort)
                || model.library_views.set_sort(sort.clone());
            return taken.then_some(None);
        }
        FilesMessage::RetryLibraryView => LibraryViewMessage::Retry,
        FilesMessage::OpenPath(path)
            if model.library_views.opened().is_some() && *path == model.files.current_path =>
        {
            LibraryViewMessage::CloseGroup
        }
        FilesMessage::SelectAll if model.library_views.shows_groups() => {
            LibraryViewMessage::SelectAllGroups
        }
        FilesMessage::ClearSelection if model.library_views.shows_groups() => {
            LibraryViewMessage::ClearGroups
        }
        FilesMessage::OpenEntryMenu { path, x, y } if model.library_views.shows_groups() => {
            if !model.library_views.is_chosen(path) {
                let only = [path.clone()];
                model.library_views.choose_boxed(&only, false);
            }
            model.files.place_entry_menu(path, *x, *y);
            return Some(None);
        }
        FilesMessage::MoveSelection(step) if model.library_views.shows_groups() => {
            let Some(group_id) = files_view::next_group(model, step.direction) else {
                return Some(None);
            };
            model.files.reveal_seq += 1;
            LibraryViewMessage::MoveToGroup {
                group_id,
                extend: step.extend,
            }
        }
        _ => return None,
    };
    Some(Some(ShellMessage::LibraryView(taken)))
}

/// 变更失败的原因。
fn change_error(message: FilesMessage) -> Option<String> {
    match message {
        FilesMessage::MutationSnapshot { result, .. } => result.err(),
        FilesMessage::ProtocolFinished { result, .. } => result.err(),
        _ => None,
    }
}

/// 切走又切回来以后才有结果的变更：不改选也不换目录，解锁后重读正在看的目录、文件夹树和摘要。
fn finish_left_change(model: &mut ShellViewModel, repo_id: &str, error: Option<String>) {
    let ctx = FileContext::from_model(model);
    let files = &mut model.files;
    files.mutating = false;
    if let Some(error) = error {
        eprintln!("Nana 切走资源库以前的文件变更失败：{error}");
        files.note_error(error);
        return;
    }
    if ctx.is_virtual() {
        files.note_rows_stale();
    } else {
        let path = files.current_path.clone();
        files.request_browse(&ctx, &path);
    }
    model.sidebar.reload_folder_tree(repo_id);
    queue_snapshot_after_file_change(model, false);
}

/// 单项变更、协议任务和 Eagle 导入的结果：是哪个资源库的，成没成。别的消息是 `None`。
fn finished_change(message: &FilesMessage) -> Option<(&str, bool)> {
    match message {
        FilesMessage::MutationSnapshot {
            repo_id, result, ..
        } => Some((repo_id, result.is_ok())),
        FilesMessage::ProtocolFinished {
            repo_id, result, ..
        } => Some((repo_id, result.is_ok())),
        FilesMessage::EagleImportSettled { repo_id, result } => Some((repo_id, result.is_ok())),
        _ => None,
    }
}

/// 文件消息的归约。要别的领域接着做的事（标签、文件夹对话框、拖放）交回一条壳层消息，由调用方再派一次。
pub(in crate::shell) fn reduce(
    model: &mut ShellViewModel,
    message: FilesMessage,
) -> Option<ShellMessage> {
    if let Some((repo_id, succeeded)) = finished_change(&message) {
        let repo_id = repo_id.to_string();
        yield_files::settled(model, &repo_id, succeeded, None);
        let left = model.files.end_left_running(&repo_id);
        if model.workspace.active_repo_id.as_deref() != Some(repo_id.as_str()) {
            eprintln!("Nana 文件变更的结果回来时已经换了资源库，不采用：{repo_id}");
            // 工具页的「正在导入」不分资源库，照样收尾。
            if let FilesMessage::EagleImportSettled { result, .. } = message {
                super::super::admin::note_eagle_import_settled(model, result.is_ok());
                model.admin.eagle_import = result.ok();
            }
            return None;
        }
        // Eagle 导入的结果是单独的卡片，和选择、目录无关，照常处理。
        if left && !matches!(message, FilesMessage::EagleImportSettled { .. }) {
            finish_left_change(model, &repo_id, change_error(message));
            return None;
        }
    }
    if let FilesMessage::HardlinkConfirmed { repo_id, result } = message {
        super::hardlink::finish_confirm(model, &repo_id, result);
        return None;
    }
    if let FilesMessage::Batch(message) = message {
        super::batch::reduce(model, message);
        return None;
    }
    if let FilesMessage::SourceEdit(message) = message {
        super::source_edit::reduce(model, message);
        return None;
    }
    if let FilesMessage::ContentLoaded { repo_id, result } = message {
        let left = model.workspace.active_repo_id.as_deref() != Some(repo_id.as_str());
        let result = match left {
            true => Err("已经换了资源库".to_string()),
            false => result,
        };
        let news = model.files.note_content(result);
        if news.requery {
            model.sidebar.requery_quietly();
        }
        if let Some(failure) = news.failure {
            model.status.fail(FailureSource::Files, failure);
        }
        super::organize::note_read(model);
        // 正在看的那一行可能这时才有内容。没保存的改动不动。
        if let Some(path) = model.inspect.open_path().map(str::to_string) {
            super::super::inspect_view::seed_preview_facts(model, &path);
            super::super::inspect_view::seed_detail_card_editor(model, &path);
        }
        return None;
    }
    if let Some(taken) = by_library_view(model, &message) {
        return taken;
    }
    if let FilesMessage::RenameBatch(message) = message {
        super::rename_batch::reduce(model, message);
        return None;
    }
    if let FilesMessage::Organize(message) = message {
        super::organize::reduce(model, message);
        return None;
    }
    if let FilesMessage::EagleImportSettled { result, .. } = message {
        super::super::admin::note_eagle_import_settled(model, result.is_ok());
        model.admin.eagle_import = result.as_ref().ok().cloned();
        let reload = result.is_ok();
        let protocol = match result {
            Ok(_) => Ok(()),
            Err(error) => Err(error),
        };
        model.files.note_protocol_finished(
            &FileContext::from_model(model),
            protocol,
            reload,
            false,
        );
        if reload {
            // Eagle 导入成功后同样重读摘要。
            queue_snapshot_after_file_change(model, false);
        }
        return None;
    }
    // 拖放的意图按此刻的仓库条件（有没有仓库、可写、在文件面板）收成宿主拖放消息，交给输入归约。
    if let FilesMessage::HostDrop(event) = &message {
        let flags = input::file_drop_flags(model);
        return Some(input::file_drop_message(&flags, event));
    }
    match &message {
        FilesMessage::ToggleTagMenu => {
            let next = if model.inspect.tag_menu_open() {
                InspectMessage::CloseTagMenu
            } else {
                InspectMessage::OpenTagMenu
            };
            return Some(ShellMessage::Inspect(next));
        }
        FilesMessage::TagMenuToggled(open) => {
            if *open == model.inspect.tag_menu_open() {
                return None;
            }
            let next = if *open {
                InspectMessage::OpenTagMenu
            } else {
                InspectMessage::CloseTagMenu
            };
            return Some(ShellMessage::Inspect(next));
        }
        FilesMessage::PlayEntry(path) => return play_entry(model, path),
        FilesMessage::SetTagDraft(value) => {
            old_name::set_asset_draft(model, value.clone());
            return None;
        }
        FilesMessage::SubmitTagDraft(value) => {
            match model.inspect.current_asset() {
                Some(asset) => old_name::ask(model, old_name::Place::Asset(asset), value.clone()),
                None => eprintln!("Nana 没有正在看的素材，不加标签：{value}"),
            }
            return None;
        }
        FilesMessage::CreateFolderHere => {
            let context = FileContext::from_model(model);
            if !model.files.can_create(&context) {
                eprintln!("Nana 当前视图不能新建文件夹");
                return None;
            }
            let parent = model.files.current_path.clone();
            return Some(ShellMessage::Sidebar(SidebarMessage::Gap(
                GapMessage::OpenFolderCreate(parent),
            )));
        }
        FilesMessage::ExitPreview => {
            leave_preview(model);
            return None;
        }
        // 压缩包当文件夹打开。
        FilesMessage::OpenRow(path) if archive_page::enter(model, path) => return None,
        FilesMessage::SubmitDialog
            if matches!(
                model.files.dialog,
                FileDialog::Import | FileDialog::ImportArchive
            ) =>
        {
            gather::submit_dialog(model);
            return None;
        }
        FilesMessage::SubmitDialog if model.files.dialog == FileDialog::TakeTo => {
            archive_page::set_place(model);
            return None;
        }
        _ => {}
    }
    let context = FileContext::from_model(model);
    if queue_live_import(model, &context, &message) {
        return None;
    }
    let show_on_files = matches!(
        message,
        FilesMessage::OpenDialog(
            FileDialog::Import | FileDialog::ImportArchive | FileDialog::ImportEagle
        ) | FilesMessage::OpenEagle(_)
    );
    // 成功才重读。回收站面板上的快照是还原、全部还原或清空，还要重读仓库列表。
    let refresh_snapshot = match &message {
        FilesMessage::MutationSnapshot { result: Ok(_), .. } => {
            Some(model.workspace.panel == WorkspacePanel::Trash)
        }
        FilesMessage::ProtocolFinished { result: Ok(()), .. } => Some(false),
        _ => None,
    };
    let preview_path = match message {
        FilesMessage::ActivateRow(path) => {
            model
                .files
                .activate_row(&context, &path, model.input.modifiers.selection_mode())
        }
        FilesMessage::TagEntry(path) => {
            let follow = model
                .files
                .activate_row(&context, &path, SelectionMode::Replace);
            let asset_id = follow.as_ref().and_then(|path| {
                let rows = model.files.listed_rows(&context);
                let row = rows.into_iter().find(|row| &row.path == path)?;
                row.asset_id.clone()
            });
            model.files.detail_hidden = false;
            match context.repo_id.as_ref().zip(asset_id) {
                Some((repo_id, asset_id)) => {
                    let asset = AssetKey::new(repo_id, asset_id);
                    model.inspect.open_tag_menu_for(asset);
                }
                None => eprintln!("Nana 这个条目不能加标签：{path}"),
            }
            follow
        }
        FilesMessage::MoveSelection(step) => super::navigate::target(model, step.direction)
            .and_then(|path| {
                let mode = if step.extend {
                    SelectionMode::Range
                } else {
                    SelectionMode::Replace
                };
                let follow = model.files.activate_row(&context, &path, mode);
                model.files.reveal_seq += 1;
                follow
            }),
        FilesMessage::OpenRow(ref path) | FilesMessage::OpenEntryMenu { ref path, .. } => {
            let path = path.clone();
            // 文件变更进行中打不开：检视也不换过去，不然会一直停在读取中。
            let refused = matches!(message, FilesMessage::OpenRow(_)) && model.files.mutating;
            model.files.reduce(&context, message);
            (!refused).then_some(path)
        }
        message => {
            model.files.reduce(&context, message);
            None
        }
    };
    // 移动、复制和收集做完会改选文件；这时画着封面的话那些文件看不见，不留着让别的命令动到。
    if model.library_views.shows_groups() && !model.files.selected_paths().is_empty() {
        model.files.clear_selection();
    }
    // 采用了的快照若带着文件夹树，写进侧栏。读目录的快照在 `apply_file_browser` 里写。
    if let Some((repo_id, tree)) = model.files.take_adopted_tree() {
        model
            .sidebar
            .apply_tree(&repo_id, Ok(crate::shell::SidebarTree::from_nodes(&tree)));
    }
    // 选中里有文件夹的移走和多选删除，再另读一次侧栏树。失败不在这里编树。
    if let Some(repo_id) = model.files.take_folder_tree_reread() {
        model.sidebar.reload_folder_tree(&repo_id);
    }
    if let Some(also_list) = refresh_snapshot {
        queue_snapshot_after_file_change(model, also_list);
    }
    if let Some(mode) = model.files.take_eagle_menu_mode() {
        model.input.queue_eagle_menu_import(mode);
    }
    if let Some(path) = preview_path {
        follow_selection(model, &context, &path);
    }
    if show_on_files && model.files.dialog != FileDialog::Closed {
        model.workspace.panel = WorkspacePanel::Files;
    }
    None
}

/// 单击、双击或右键选中了 `path`：右侧详情和预览换到它。文件夹没有详情，不换。
pub(in crate::shell) fn follow_selection(
    model: &mut ShellViewModel,
    context: &FileContext,
    path: &str,
) {
    let listed = model.files.listed_rows(context);
    let file = listed
        .into_iter()
        .find(|row| row.path == path && row.kind != "directory");
    let Some(row) = file.cloned() else {
        return;
    };
    if model.inspect.target_path.as_deref() != Some(path) {
        model.inspect.begin_selection(path);
        if !files_view::previewing(model) {
            super::super::inspect_view::seed_detail_card_editor(model, path);
        }
    }
    // 即使重复选中当前条目也要同步列表元数据，避免旧预览色板泄漏到新的取样色板。
    // 预览页可能已经开着；详情还没回来时，右侧事实先用这一条列表上的事实。
    super::super::inspect_view::seed_preview_facts(model, path);
    archive_page::show_entry(model, &row);
}

/// 文件变更成功以后静默重读仓库摘要。
///
/// 侧栏「回收站」和分类计数都读这份摘要。`also_list` 时再静默重读仓库列表：还原、全部还原和清空
/// 会带 `repositorySummary`，删除、复制、移动、导入、新建和重命名不带。失败不读。没有活动仓库或
/// 工作区还没读好时只记日志。
pub(in crate::shell) fn queue_snapshot_after_file_change(
    model: &mut ShellViewModel,
    also_list: bool,
) {
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        eprintln!("Nana 文件变更完成时没有活动仓库，不重读摘要");
        return;
    };
    if !model.workspace.content_loaded() {
        eprintln!("Nana 工作区还没读好，文件变更不重读摘要：{repo_id}");
        return;
    }
    model
        .workspace
        .effects
        .push(WorkspaceEffect::LoadSnapshotSilent { repo_id });
    if also_list {
        model
            .workspace
            .effects
            .push(WorkspaceEffect::RefreshRepositoriesSilent);
    }
}

/// 实况的文件夹和 ZIP 导入走系统选择器。离屏场景（`acceptance_scene`）打不开系统对话框，
/// 仍打开页内的空路径框。当前不能导入时只记日志，不打开任何框，也不提交。
fn queue_live_import(
    model: &mut ShellViewModel,
    ctx: &FileContext,
    message: &FilesMessage,
) -> bool {
    if model.acceptance_scene {
        return false;
    }
    let folder = match message {
        FilesMessage::OpenDialog(FileDialog::Import) => true,
        FilesMessage::OpenDialog(FileDialog::ImportArchive) => false,
        _ => return false,
    };
    if !model.files.can_collect(ctx) {
        eprintln!("Nana 当前视图不能导入");
        return true;
    }
    if folder {
        model.input.queue_import_folder_dialog();
    } else {
        model.input.queue_import_archive_dialog();
    }
    // 只有文件导入工具页点的这一下，成功后才在这一页写完成提示。
    super::super::admin::arm_tool_file_import(model, folder);
    true
}

/// 离开预览页回到列表。只清掉预览路径：有声音的继续放，只有画面的停在当前位置。
pub(in crate::shell) fn leave_preview(model: &mut ShellViewModel) {
    let target = model.inspect.target_path.clone();
    // 详情还在路上时，回来只写右侧详情，不再把预览打开。
    let pending = model.detail_asks.pending();
    model.files.close_preview(target.as_deref(), pending);
    // 播放条打开的预览只选了这一个文件，回到列表时补齐它那一组。
    let context = FileContext::from_model(model);
    model.files.complete_groups(&context);
    model.player.disarm_preview_audio();
}
