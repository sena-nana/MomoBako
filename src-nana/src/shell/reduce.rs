//! 壳层消息的分派：每条消息在一处 `match` 里直接派给它的领域，领域之间的影响写在同一条分支里。
//!
//! 文件表面有几件事要别的领域接着做（标签归检视、新建文件夹归侧栏、外部拖放归输入），它交回一条
//! 后续消息，在 [`dispatch`] 里再派一次。归约前后的收尾在 `ShellViewModel::reduce`。

use crate::backend::services::repository::{
    AssetDetail, FilePreviewSourceResponse, PlaylistItemRemoveRequest, PlaylistPlayerContribution,
};

use super::workspace_refresh::SilentMessage;
use super::{
    FilesEffect, InspectEffect, PreviewPixels, ShellMessage, ShellPage, ShellViewModel,
    SidebarMessage, WindowAction, admin, archive_page, clients, collections, commands, completion,
    conditions, continue_list, design_page, duplicates, files, files_view, font_page, gather,
    group_list, host_events, image_view, input, inspect, inspect_view, launch_page, library_views,
    lookup, model_page, motion, operations, player, plugin_ui, read_page, search_collate, sidebar,
    status, tags, take, tree_sync, watch, waveform, workspace_refresh,
};

/// 派发一条壳层消息和它引出的后续消息。
pub(super) fn dispatch(model: &mut ShellViewModel, message: ShellMessage) {
    let mut next = Some(message);
    while let Some(message) = next {
        next = step(model, message);
    }
}

/// 派发一条消息，返回后续消息。
fn step(model: &mut ShellViewModel, message: ShellMessage) -> Option<ShellMessage> {
    // 等着打开的搜索命中要看目录和摘要的结果。用户在下面这几个领域里的操作由领域自己收口，不算顶掉它。
    if !matches!(
        message,
        ShellMessage::Command(_)
            | ShellMessage::Finder(_)
            | ShellMessage::Conditions(_)
            | ShellMessage::Input(_)
            | ShellMessage::Player(_)
            | ShellMessage::Sidebar(_)
            | ShellMessage::Files(_)
    ) {
        inspect::search::observe(model, &message);
    }
    match message {
        ShellMessage::Command(message) => commands::reduce(model, message),
        ShellMessage::Conditions(message) => conditions::editor::reduce(model, message),
        ShellMessage::Finder(message) => inspect::search::finder::reduce(model, message),
        ShellMessage::Input(message) => input::reduce(model, message),
        ShellMessage::WindowAction(WindowAction::Close) => input::request_close(model),
        // 宿主直接操作窗口，这里没有要改的状态。
        ShellMessage::WindowAction(_) | ShellMessage::Tray(_) => {}
        ShellMessage::Player(message) => player::reduce(model, message),
        ShellMessage::Sidebar(message) => {
            if let SidebarMessage::RepositoryAttachFinished(result) = &message {
                input::note_attach(model, result);
            }
            sidebar::reduce(model, message);
        }
        ShellMessage::Files(message) => {
            group_list::note_thumbnails(model, &message);
            return files::reduce(model, message);
        }
        ShellMessage::LibraryView(message) => return library_views::reduce(model, message),
        ShellMessage::Inspect(message) => {
            files::note_saved(model, &message);
            let saved = matches!(message, inspect::InspectMessage::MetadataSaved(Ok(_)));
            inspect::reduce(model, message);
            if saved {
                library_views::refresh(model);
            }
        }
        ShellMessage::Group(message) => group_list::reduce(model, message),
        ShellMessage::Waveform(message) => waveform::reduce(model, message),
        ShellMessage::ImageView(message) => image_view::reduce(model, message),
        ShellMessage::Motion(message) => motion::reduce(model, message),
        ShellMessage::Read(message) => read_page::reduce(model, message),
        ShellMessage::Font(message) => font_page::reduce(model, message),
        ShellMessage::Model(message) => model_page::reduce(model, message),
        ShellMessage::Design(message) => design_page::reduce(model, message),
        ShellMessage::Launch(message) => launch_page::reduce(model, message),
        ShellMessage::Archive(message) => archive_page::reduce(model, message),
        ShellMessage::Continue(message) => continue_list::reduce(model, message),
        ShellMessage::Clients(message) => clients::reduce(model, message),
        ShellMessage::Operation(message) => operations::reduce(model, message),
        ShellMessage::Tags(message) => tags::reduce(model, message),
        ShellMessage::Duplicate(message) => duplicates::reduce(model, message),
        ShellMessage::Gather(message) => gather::reduce(model, message),
        ShellMessage::Watch(message) => watch::reduce(model, message),
        ShellMessage::Collections(message) => collections::reduce(model, message),
        ShellMessage::Completion(message) => completion::reduce(model, message),
        ShellMessage::Lookup(message) => lookup::reduce(model, message),
        ShellMessage::Take(message) => take::reduce(model, message),
        ShellMessage::Host(message) => host_events::reduce(model, message),
        ShellMessage::TreeSync(message) => tree_sync::reduce(model, message),
        ShellMessage::SilentWorkspace(message) => {
            if let SilentMessage::Repositories(Ok(items)) = &message {
                model.admin.note_backends(items);
            }
            workspace_refresh::reduce(model, message);
        }

        ShellMessage::Admin(message) => admin::reduce(model, message),
        ShellMessage::PluginUi(message) => return plugin_ui::reduce(model, message),
        ShellMessage::OpenSettings => admin::open_settings_page(model, None),
        ShellMessage::PluginConfigLoaded(result) => admin::config_loaded(model, result),
        ShellMessage::LogsLoaded(result) => admin::logs_loaded(model, result),
        ShellMessage::ClearLogs => admin::clear_logs(model),
        ShellMessage::TaskProgressLoaded(progress) => model.task_progress = progress,
        ShellMessage::SettingsLoaded(result) => admin::settings_loaded(model, result),
        ShellMessage::SettingsThemeChanged(theme) => admin::set_theme(model, theme),
        ShellMessage::SettingsSaved(result) => admin::settings_saved(model, result),

        ShellMessage::WorkspaceListLoaded { generation, result } => {
            if let Ok(items) = &result {
                model.admin.note_backends(items);
            }
            model.apply_loaded_repositories(Some(generation), result);
        }
        ShellMessage::RepositorySnapshotLoaded { generation, result } => {
            model.apply_repository_snapshot(generation, result)
        }
        ShellMessage::RepositorySynced { generation, result } => {
            model.note_repository_synced(generation, result)
        }
        ShellMessage::QuietSynced { token, result } => {
            super::workspace::quiet_sync::note_finished(model, token, result)
        }
        ShellMessage::SelectWorkspaceRepository(repo_id) => {
            admin::follow_repository(model, &repo_id);
            model.select_workspace_repository(&repo_id);
        }
        // 选面板就是去首页的这个面板：设置页上点「拓展」「日志」「动作」或在标题栏搜索都离开设置页
        // （从设置页切面板或打开搜索都先回到工作区）。
        ShellMessage::SetWorkspacePanel(panel) => {
            admin::open_panel(model, panel);
            model.workspace.panel = panel;
            model.leave_settings_page();
            model.reload_operations();
            model.reload_duplicates();
        }
        ShellMessage::ToggleSidebar => model.workspace.toggle_sidebar(),
        ShellMessage::StartupRetry => {
            model.workspace.retry_startup();
        }

        ShellMessage::MissingRefresh => model.workspace.refresh_missing(),
        ShellMessage::MissingChoosePath => input::begin_relocate_dialog(model),
        ShellMessage::MissingPathChanged(value) => model.workspace.set_path_draft(value),
        ShellMessage::MissingSubmitPath => model.workspace.submit_missing_path(),
        ShellMessage::MissingRelocateFinished(result) => {
            model.workspace.note_relocate_finished(result)
        }
        ShellMessage::MissingOpenDelete => model.workspace.open_delete_dialog(),
        ShellMessage::MissingCloseDelete => model.workspace.close_delete_dialog(),
        ShellMessage::MissingConfirmDelete(mode) => {
            model.workspace.confirm_delete(mode);
        }
        // 删掉当前仓库以后换到下一个（或回到空库），壳层上的内容在归约结束时随活动仓库一起清掉。
        ShellMessage::MissingDeleteFinished(result) => model.workspace.note_delete_finished(result),
        ShellMessage::MissingOpenSourceSettings => {
            if let Some(plugin_id) = model.workspace.open_source_settings() {
                admin::open_settings_page(model, Some(&plugin_id));
            }
        }

        ShellMessage::FileBrowserLoaded(Ok(browser)) => model.apply_file_browser(browser),
        ShellMessage::FileBrowserLoaded(Err(error)) => model.note_file_browser_failed(error),
        ShellMessage::FilePageLoaded(_) if !model.files.loading_more => {
            eprintln!("Nana 忽略已经不等的下一页");
        }
        ShellMessage::FilePageLoaded(Ok(browser)) => model.apply_file_browser(browser),
        ShellMessage::FilePageLoaded(Err(error)) => model.note_file_browser_failed(error),
        ShellMessage::ThumbnailPixels(frames) => {
            model.files.note_thumbnail_sizes(&frames);
        }
        ShellMessage::VirtualThumbnailPage {
            repo_id,
            path,
            trash,
            offset,
            result,
        } => {
            model
                .files
                .note_virtual_thumbnail_page(&repo_id, &path, trash, offset, result);
        }
        ShellMessage::SelectFile { path, asset_id } => select_file(model, path, asset_id),
        ShellMessage::OpenDirectory(path) => open_directory(model, path),
        ShellMessage::AssetDetailRead { ask, result } => {
            if model.detail_asks.answer(ask) {
                asset_detail_loaded(model, result);
            } else {
                eprintln!("Nana 过期的素材详情不用，后来又要过别的：第 {ask} 次");
            }
        }
        ShellMessage::AssetDetailUnsent { ask, error } => {
            if model.detail_asks.answer(ask) {
                files::reduce(model, files::FilesMessage::NoteError(error));
            } else {
                eprintln!("Nana 过期的素材详情没能读取：第 {ask} 次，{error}");
            }
        }
        ShellMessage::AssetDetailLoaded(result) => asset_detail_loaded(model, result),
        ShellMessage::RefreshAssetLoaded(result) => model.note_refresh_asset(result),
        ShellMessage::PreviewPixelsLoaded { source, pixels } => {
            preview_pixels_loaded(model, source, pixels)
        }
        ShellMessage::EntryAccessRecorded {
            repo_id,
            path,
            result,
        } => model.note_access_recorded(&repo_id, &path, result),

        ShellMessage::PlaylistsLoaded { repo_id, result } => match result {
            Ok(playlists) => model.apply_playlist_list(&repo_id, &playlists, None),
            Err(error) => {
                eprintln!("Nana 播放集删除失败：{error}");
                playlist_failed(model, format!("播放集操作失败：{error}"));
            }
        },
        ShellMessage::PlaylistCreated { repo_id, result } => {
            model.note_playlist_created(&repo_id, result)
        }
        ShellMessage::PlaylistDetailLoaded(result) => player::detail_loaded(model, result),
        ShellMessage::PlaylistPlayersLoaded(result) => players_loaded(model, result),
        ShellMessage::NewPlaylistNameChanged(value) => model.new_playlist_name = value,
        ShellMessage::SelectPlaylistPlayer(player_type_id) => {
            model.selected_new_playlist_player_type_id = Some(player_type_id);
        }
        ShellMessage::OpenPlaylistDialog => model.open_playlist_dialog(),
        ShellMessage::ClosePlaylistDialog => model.close_playlist_dialog(),
        ShellMessage::CreatePlaylist => model.submit_playlist_dialog(),
        ShellMessage::RemovePlaylistItem {
            playlist_id,
            item_id,
        } => {
            if let Some(repo_id) = model.repository_id.clone() {
                model.player.push_effect(player::PlayerEffect::RemoveItem(
                    PlaylistItemRemoveRequest {
                        repo_id,
                        playlist_id,
                        playlist_item_id: item_id,
                    },
                ));
            }
        }
    }
    None
}

fn select_file(model: &mut ShellViewModel, path: String, asset_id: Option<String>) {
    model.page = ShellPage::SelectedFile;
    model.player.disarm_preview_audio();
    model.inspect.begin_selection(&path);
    inspect_view::seed_preview_facts(model, &path);
    if !files_view::previewing(model) {
        inspect_view::seed_detail_card_editor(model, &path);
    }
    if let (Some(repo_id), Some(asset_id)) = (model.repository_id.clone(), asset_id) {
        model
            .inspect
            .push_effect(InspectEffect::LoadAsset { repo_id, asset_id });
    }
}

fn open_directory(model: &mut ShellViewModel, path: String) {
    model.page = ShellPage::FileList;
    model.player.disarm_preview_audio();
    model.inspect.clear();
    model.detail_asks.void();
    if let Some(repo_id) = model.repository_id.clone() {
        model.files.push_effect(FilesEffect::Browse {
            repo_id,
            path,
            trash: false,
            offset: 0,
            limit: 200,
            append: false,
        });
    }
}

/// 选中文件的素材详情读回来了。
fn asset_detail_loaded(model: &mut ShellViewModel, result: Result<AssetDetail, String>) {
    let detail = match result {
        Ok(detail) => detail,
        Err(error) => {
            model.status.fail(
                status::FailureSource::Asset,
                format!("无法读取文件元数据：{error}"),
            );
            model.page = ShellPage::Error;
            model.inspect.note_detail_error(&error);
            return;
        }
    };
    files::note_detail(model, &detail);
    model.page = ShellPage::SelectedFile;
    // 单击只在右侧详情里看：不读预览内容，不准备播放源，也不记访问。
    let preview = model.files.preview_open(Some(detail.summary.path.as_str()));
    // 书的页另外取（`read_page.rs`），不按压缩包读目录。
    // 字体和 3D 模型也由自己的页打开（`font_page.rs`、`model_page.rs`）。
    let own = read_page::is_book_detail(model, &detail)
        || font_page::shown(model)
        || model_page::shown(model)
        || launch_page::shown(model);
    let content = preview && !own;
    model.inspect.note_selected_detail(&detail, content);
    // 预览页头的四行读预览中的条目，不读当前素材详情。
    // 详情可以写下缩略图和元数据，类型、大小、硬链接和修改时间仍按列表或播放集条目填回去。
    let path = detail.summary.path.clone();
    inspect_view::seed_preview_facts(model, &path);
    if !preview {
        inspect_view::seed_detail_card_editor(model, &path);
    }
    if let Some(session) = model.inspect.media_session().cloned() {
        model.player.adopt_session(session);
    }
}

/// 图片解码完了。已经换到别的文件时不换上。
fn preview_pixels_loaded(
    model: &mut ShellViewModel,
    source: FilePreviewSourceResponse,
    pixels: Result<PreviewPixels, String>,
) {
    // 预览源准备好时后端已经写下访问时间（`prepare_preview_file_source`），这里当场改「最近使用」。
    if !source.token.is_empty() {
        model.note_entry_access(
            &source.repo_id,
            &source.path,
            &admin::support::now_iso8601(),
        );
    }
    // 换资源库以前要的：两个资源库里可能有路径一样的图片。
    let active = model.workspace.active_repo_id.as_ref();
    if active.is_some_and(|repo_id| *repo_id != source.repo_id) {
        eprintln!("Nana 忽略别的仓库的图片预览：{}", source.path);
        return;
    }
    let error = pixels.as_ref().err().cloned();
    if !model
        .inspect
        .note_pixels(&source.path, pixels.is_ok(), error.as_deref())
    {
        return;
    }
    model.page = ShellPage::SelectedFile;
    model.inspect.preview_token = Some(source.token);
    model.inspect.preview_pixels = pixels.ok();
}

/// 播放器类型读回来了。按名称的 zh-CN 顺序排，新建播放集默认选第一项。
fn players_loaded(
    model: &mut ShellViewModel,
    result: Result<Vec<PlaylistPlayerContribution>, String>,
) {
    match result {
        Ok(mut players) => {
            model.player.note_players(players.clone());
            players.sort_by(|left, right| {
                search_collate::compare_zh(&left.label, &right.label)
                    .then_with(|| left.player_type_id.cmp(&right.player_type_id))
            });
            model.playlist_players = players;
            if model.selected_new_playlist_player_type_id.is_none() {
                model.selected_new_playlist_player_type_id = model
                    .playlist_players
                    .first()
                    .map(|player| player.player_type_id.clone());
            }
        }
        Err(error) => playlist_failed(model, format!("无法读取播放器类型：{error}")),
    }
    model.workspace.note_players_loaded();
}

fn playlist_failed(model: &mut ShellViewModel, message: String) {
    model.status.fail(status::FailureSource::Playlist, message);
}
