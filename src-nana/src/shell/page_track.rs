//! 自己带播放控制的预览页和播放器的关系：音频的作品页（`work_page.rs`）和视频页（`watch_page.rs`）共用。
//!
//! 这两种页面底下都没有播放条，页面上的控制管的是播放器里的当前项。播放器在放别的时，按播放把页面上这一项
//! 重新装上；播放器自己换到同一组的另一项时，页面跟过去（[`settle`]）。
//! 按钮、音量、进度条这些两边都用的控件在 `page_track/controls.rs`。

use super::files::FileDialog;
use super::files_view;
use super::inspect::{InspectMessage, PreviewBody};
use super::player::{NO_PLAYER, PlayerMessage};
use super::player_view::bar::BarProps;
use super::{ShellMessage, ShellViewModel, group_list, watch_page, work_page};

mod controls;

use controls::STEP_MS;
pub(super) use controls::{
    Playhead, blocked, control_style, note, playing, retryable, toggle, volume,
};

/// 正在预览的素材用自己带播放控制的页面。
pub(super) fn shown(model: &ShellViewModel) -> bool {
    work_page::shown(model) || watch_page::shown(model)
}

/// 播放器里的当前项就是这一页上的这一轨。
pub(super) fn live(model: &ShellViewModel) -> bool {
    let player = &model.player;
    player.repo_id.as_deref() == model.inspect.current_repo_id()
        && player
            .current_item()
            .zip(model.inspect.open_path())
            .is_some_and(|(item, path)| item.path == path)
}

/// 播放控制已经在屏幕上：这一页放的就是播放器里的当前项。
pub(super) fn holds_player(model: &ShellViewModel) -> bool {
    shown(model) && live(model)
}

/// 整页的身份：同一部作品换一轨时不变，页面不重建，滚动位置和焦点都留着。
/// 同组的成员还没读回来时先用列表那一行记着的组，读回来以后不用再建一遍。
pub(super) fn scope(model: &ShellViewModel) -> String {
    let group = group_list::shown_group(model).or_else(|| files_view::listed_group(model));
    let part = group.unwrap_or_else(|| model.inspect.open_path().unwrap_or_default());
    format!(
        "{}-{}",
        super::player_view::key_part(model.inspect.current_repo_id().unwrap_or_default()),
        super::player_view::key_part(part)
    )
}

/// 当前那一轨现在怎么样，写在它的行里。
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) enum TrackState {
    /// 还在读取。
    Loading,
    /// 没能播放。`retry` 时能重新准备播放源。
    Failed { reason: String, retry: bool },
    #[default]
    Ready,
}

/// 页面上这一项的播放状态。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct PageTrack {
    pub state: TrackState,
    /// 播放器里的就是这一项，进度、循环和播放按钮管得到它。
    pub live: bool,
}

impl PageTrack {
    pub(super) fn project(model: &ShellViewModel) -> Self {
        if !shown(model) {
            return Self::default();
        }
        Self {
            state: track_state(model),
            live: live(model),
        }
    }
}

fn track_state(model: &ShellViewModel) -> TrackState {
    let failed = |reason: &str| TrackState::Failed {
        reason: match reason.trim() {
            "" if watch_page::shown(model) => "视频无法播放".into(),
            "" => "音频无法播放".into(),
            reason => reason.into(),
        },
        retry: model.inspect.media_retry,
    };
    match &model.inspect.body {
        PreviewBody::Media(session) if session.status == "failed" => {
            failed(session.error.as_deref().unwrap_or_default())
        }
        PreviewBody::Media(_) if model.inspect.no_player => failed(NO_PLAYER),
        PreviewBody::Media(_) => TrackState::Ready,
        PreviewBody::Failed(reason) => failed(reason),
        _ => TrackState::Loading,
    }
}

/// 现在点一下该发什么，和页面上的播放钮一样；还在读取或者没法重试时没有。
pub(super) fn toggle_now(model: &ShellViewModel) -> Option<ShellMessage> {
    let track = PageTrack::project(model);
    match track.state {
        TrackState::Loading | TrackState::Failed { retry: false, .. } => None,
        _ if track.live => {
            let playing = model.player.session.status == "playing";
            Some(ShellMessage::Player(PlayerMessage::SetPlaying(!playing)))
        }
        _ => Some(ShellMessage::Inspect(InspectMessage::ReplayMedia)),
    }
}

/// 后退（负）或前进几个 5 秒。播放器放的不是这一项，或者不能跳时没有。
pub(super) fn skip(model: &ShellViewModel, step: i32) -> Option<ShellMessage> {
    let session = &model.player.session;
    let total = session.duration_ms.filter(|total| *total > 0)?;
    if !shown(model) || !live(model) || !BarProps::from_model(model).supports_seek {
        return None;
    }
    let at = session.current_time_ms as i64 + i64::from(step) * STEP_MS as i64;
    let at = at.clamp(0, total as i64) as u64;
    Some(ShellMessage::Player(PlayerMessage::Seek(at)))
}

/// 页面跟着播放器走到哪了。
#[derive(Clone, Debug, Default)]
pub struct PageTrackState {
    /// 播放器装好的当前项就是这一页时，它的路径。
    mirrored: Option<String>,
}

/// 归约收尾：页面上的那一轨放着放着，播放器自己换到了同一组的另一项，页面跟过去。
///
/// 只有页面原来就和播放器对着同一项时才跟；用户自己点开另一轨时，播放器还停在旧的那一项上，不能拉回去。
pub(super) fn settle(model: &mut ShellViewModel) {
    let path = shown(model)
        .then(|| model.inspect.open_path().map(str::to_string))
        .flatten();
    let Some(path) = path else {
        model.page_track.mirrored = None;
        return;
    };
    let player = &model.player;
    if player.mirrors_preview(model.inspect.current_repo_id(), Some(&path)) {
        model.page_track.mirrored = Some(path);
        return;
    }
    if model.page_track.mirrored.as_ref() != Some(&path) {
        model.page_track.mirrored = None;
        return;
    }
    if held(model) {
        return;
    }
    let next = player
        .ready_item()
        .filter(|item| item.path != path)
        .and_then(|item| group_list::member_at(model, player.repo_id.as_deref()?, &item.path));
    if let Some(asset_id) = next {
        model.page_track.mirrored = None;
        group_list::open(model, &asset_id);
    }
}

/// 现在不能自己换页：不在屏幕上，正在写或者还没存好，开着菜单或对话框，或者文件变更进行中。
/// 过后 [`settle`] 再跟，菜单和改名框管的一直是打开它们时的那个文件。
pub(super) fn held(model: &ShellViewModel) -> bool {
    let files = &model.files;
    !files_view::preview_on_screen(model)
        || model.inspect.being_edited()
        || files.entry_menu.is_some()
        || files.dialog != FileDialog::Closed
        || files.mutating
}
