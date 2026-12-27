//! 播放消息归约。
//!
//! 播放集列表由壳层的 `apply_playlist_list` 同时交给侧栏和这里。过期详情在这里先跳过，避免播放条切到别的仓库。
//! 播放集成员变了（右键加入、移出，按路径加入）以后，让侧栏重读播放集列表和成员索引；
//! 页面上点开的那张受影响时跟着刷新。

use super::super::files::repository_is_writable;
use super::super::status::FailureSource;
use super::super::{ShellPage, ShellViewModel};
use super::{PlayerEffect, PlayerMessage};
use crate::backend::services::repository::PlaylistDetail;

/// 归约一条播放消息，随后让预览页的视频画面跟上播放头。
pub(crate) fn reduce(model: &mut ShellViewModel, message: PlayerMessage) {
    reduce_player(model, message);
    super::super::inspect::sync_preview_frame(model);
}

/// 点开（或侧栏「播放」）的播放集详情读回来了。别的仓库的结果不写。
///
/// 不改页面身份：主区走哪条路由由面板决定。
pub(crate) fn detail_loaded(model: &mut ShellViewModel, result: Result<PlaylistDetail, String>) {
    let detail = match result {
        Ok(detail) => detail,
        Err(error) => return detail_failed(model, &error),
    };
    if stale(model, &detail) {
        return;
    }
    if model
        .sidebar
        .take_pending_play(&detail.playlist.playlist_id)
    {
        // 侧栏「播放」只改播放条。不是正在看的那张时，页面上点开的不换。
        model.player.play_sidebar(&detail, &mut model.inspect);
    } else {
        model.player.note_detail(&detail);
    }
    model.player.publish(&mut model.inspect);
}

fn detail_failed(model: &mut ShellViewModel, error: &str) {
    eprintln!("Nana 播放集详情读取或条目修改失败：{error}");
    model
        .status
        .fail(FailureSource::Playlist, format!("播放集操作失败：{error}"));
}

/// 详情属于别的仓库：换仓库以前发出的请求。
fn stale(model: &ShellViewModel, detail: &PlaylistDetail) -> bool {
    let stale = model
        .sidebar
        .bound_repo_id()
        .is_some_and(|repo_id| repo_id != detail.playlist.repo_id);
    if stale {
        eprintln!("Nana 忽略过期的播放集详情：{}", detail.playlist.playlist_id);
    }
    stale
}

/// 播放集页移除或排序的结果。
///
/// 先换上交回的详情，再重读播放集列表（侧栏项数）和成员索引。不另读这一张的详情，条目用这次交回的。
/// 别的仓库的结果不写、不重读。失败和点开详情失败一样写进状态区。
fn items_changed(model: &mut ShellViewModel, result: Result<PlaylistDetail, String>) {
    let detail = match result {
        Ok(detail) => detail,
        Err(error) => return detail_failed(model, &error),
    };
    if stale(model, &detail) {
        return;
    }
    model.player.note_detail(&detail);
    model.player.publish(&mut model.inspect);
    model.sidebar.reload_playlists(None);
}

/// 按路径加入（目录、虚拟条目）的结果。成功以后重读播放集列表和成员索引；页面上点开的正是加入的那张时，和读回
/// 详情一样换上它（条目、项数、排序用的编号）；不是它时不动页面上点开的那张，也不把页面换成加入的那张。
fn paths_added(model: &mut ShellViewModel, result: Result<PlaylistDetail, String>) {
    let Some(detail) = model.player.note_paths_added(result) else {
        return;
    };
    model.sidebar.reload_playlists(None);
    if model.player.lists(&detail.playlist.playlist_id) {
        detail_loaded(model, Ok(detail));
    }
}

fn reduce_player(model: &mut ShellViewModel, message: PlayerMessage) {
    let writable = model
        .workspace
        .active_repository()
        .is_some_and(|repository| {
            repository_is_writable(&repository.status, &repository.capabilities)
        });
    let repo_id = model.workspace.active_repo_id.clone();
    match message {
        PlayerMessage::SetCandidates(candidates) => model.player.candidates = candidates,
        PlayerMessage::SetPreference {
            capability_id,
            plugin_id,
        } => model.player.set_preference(capability_id, plugin_id),
        PlayerMessage::PlayListed { item_id } => {
            let picked = item_id.is_some();
            model.player.play_listed(item_id, &mut model.inspect);
            if picked {
                resume_picked(model);
            }
        }
        PlayerMessage::PlayItem { item_id } => {
            model.player.play_item(&item_id, true);
            resume_picked(model);
            model.player.publish(&mut model.inspect);
        }
        PlayerMessage::PlayFiles { repo_id, rows } => {
            if let Err(error) = model.player.play_files(&repo_id, &rows, &mut model.inspect) {
                model.player.failures.push(error);
            }
        }
        PlayerMessage::PlayNext { natural_end } => {
            model.player.play_next(natural_end, &mut model.inspect)
        }
        PlayerMessage::PlayPrevious => model.player.play_previous(&mut model.inspect),
        PlayerMessage::CycleMode => model.player.cycle_mode(),
        PlayerMessage::SetPlaying(playing) => {
            let was_playing = model.player.session.status == "playing";
            let clip = super::super::playback_progress::playing_clip(&model.player);
            model.player.set_playing(playing, &mut model.inspect);
            if was_playing && !playing {
                super::super::playback_progress::on_pause(model, clip);
            }
        }
        PlayerMessage::Seek(position) => {
            model.player.resumed = None;
            model.player.seek(position, &mut model.inspect);
        }
        PlayerMessage::SetVolume(volume) => model.player.set_volume(volume, &mut model.inspect),
        PlayerMessage::SetImageDuration(value) => model.player.set_image_duration(value),
        PlayerMessage::SetObjectFit { cover } => {
            model.player.settings.object_fit_cover = cover;
            model.player.effects.push(PlayerEffect::PersistSettings);
        }
        PlayerMessage::PickTrack(pick) => model.player.pick_track(pick),
        PlayerMessage::ToggleQueue => model.player.queue_open = !model.player.queue_open,
        PlayerMessage::QueueToggled(open) => model.player.queue_open = open,
        PlayerMessage::Stop {
            repo_id,
            clear_stored,
        } => model
            .player
            .stop_for(repo_id, clear_stored, &mut model.inspect),
        PlayerMessage::ToggleMembership {
            playlist_id,
            kind,
            extension,
            asset_id,
            is_virtual,
            path,
        } => {
            model.player.toggle_membership(
                &playlist_id,
                &kind,
                &extension,
                &asset_id,
                is_virtual,
                &path,
                writable,
                repo_id.as_deref(),
            );
        }
        PlayerMessage::MembershipsLoaded { repo_id, result } => {
            model.player.note_memberships(
                &repo_id,
                result,
                model.workspace.active_repo_id.as_deref(),
            );
        }
        PlayerMessage::MembershipSaved { repo_id, result } => {
            // 换资源库以前发出去的：两个资源库的素材和播放集编号可能一样，不能写进现在这份。没写成的照样报。
            let left = model.workspace.active_repo_id.as_deref() != Some(repo_id.as_str());
            if left && result.is_ok() {
                eprintln!("Nana 播放集成员的结果回来时已经换了资源库：{repo_id}");
                return;
            }
            let saved = result.is_ok();
            let changed = model.player.note_membership_saved(result);
            if saved {
                // 点开的那张加入或移出了条目时连它的详情一起重读，页面条目和项数跟着变，不只换页眉的摘要。
                let listed = model
                    .player
                    .listed
                    .as_ref()
                    .map(|detail| detail.playlist.playlist_id.clone());
                model
                    .sidebar
                    .reload_playlists(listed.filter(|id| changed.contains(id)));
            }
        }
        PlayerMessage::PathsAdded(result) => paths_added(model, result),
        PlayerMessage::ItemsChanged(result) => items_changed(model, result),
        PlayerMessage::Reorder { source, before } => {
            let listed = model.player.listed.as_ref();
            let playlist_id = listed.map(|detail| detail.playlist.playlist_id.clone());
            let item_ids = listed
                .into_iter()
                .flat_map(|detail| &detail.items)
                .map(|item| item.playlist_item_id.clone())
                .collect::<Vec<_>>();
            model.player.reorder(
                &source,
                before.as_deref(),
                playlist_id.as_deref(),
                &item_ids,
                writable,
                repo_id.as_deref(),
            );
        }
        PlayerMessage::OpenPreview { item_id } => {
            // 立刻换上预览页，不等素材详情回来。单击选中的同一条也要打开，不能把随后的详情当成「只在右侧看」。
            if model.player.open_preview(
                item_id.as_deref(),
                &mut model.workspace.panel,
                &mut model.workspace.library_category,
                &mut model.inspect,
            ) {
                // 前一个素材的详情还在路上时不能顶掉这一条；这一条自己的读取随后才派出去。
                model.detail_asks.void();
                let path = model.inspect.target_path.clone().unwrap_or_default();
                model.files.reveal_explicit_preview(&path);
                model.page = ShellPage::SelectedFile;
                // 播放集打开预览不等详情。列表里有这条用列表，否则只用播放集上的扩展名。
                super::super::inspect_view::seed_preview_facts(model, &path);
            }
        }
        PlayerMessage::ItemLoaded {
            item_id,
            generation,
            still,
            result,
            prep,
        } => {
            let loaded = result.is_ok();
            let local = model
                .player
                .queue
                .iter()
                .find(|item| item.id == item_id && !item.is_virtual)
                .map(|item| item.path.clone());
            let applied = super::clip::finish_load(
                &mut model.player,
                &item_id,
                generation,
                still,
                result,
                prep.retryable,
            );
            // 访问记录：在线条目的播放源准备好时后端已经写下，当场改「最近使用」；本地文件直接读的字节，
            // 装上了才补一次访问记录。
            if let Some(access) = &prep.accessed {
                model.note_entry_access(&access.repo_id, &access.path, &access.at);
            } else if let (true, true, Some(path)) = (applied, loaded, local) {
                let repo_id = model.player.repo_id.clone().unwrap_or_default();
                model.request_entry_access(&repo_id, &path);
            }
            model.player.publish(&mut model.inspect);
        }
        PlayerMessage::RestoreDetail(Ok(detail)) => {
            model.player.note_detail(&detail);
            model.player.publish(&mut model.inspect);
        }
        PlayerMessage::RestoreDetail(Err(error)) => {
            eprintln!("Nana 恢复播放会话时读取播放列表失败：{error}");
            if let Some(repo_id) = model
                .player
                .repo_id
                .clone()
                .or(model.workspace.active_repo_id.clone())
            {
                model.player.clear_stored(&repo_id);
            }
            model.player.restore_playlist_id = None;
        }
    }
}

/// 用户点名要放的条目看到一半：装好以后从上次的位置接着放。自动接到的下一条、上一首和下一首都从头放。
fn resume_picked(model: &mut ShellViewModel) {
    let clip = super::super::playback_progress::playing_clip(&model.player);
    let position =
        super::super::playback_progress::resume_position(model, &clip.repo_id, &clip.asset_id);
    if let (Some(position), Some(item_id)) = (position, model.player.current_id.clone())
        && model.player.session.status == "loading"
    {
        model.player.resumed = Some((item_id.clone(), position));
        model.player.resume = Some((item_id, position));
    }
}
