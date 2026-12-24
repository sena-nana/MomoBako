//! 音频的预览页：一整页是一部作品，正在放的那一轨就是播放器。
//!
//! 左边从上到下是封面、作品名和动作（`work_page/head.rs`），曲目（`work_page/tracks.rs`），再往下是正在放的
//! 这个文件自己的评分、备注、标签和信息；右边是歌词，没有歌词就没有这一列。进度、循环和音量在当前那一轨里，
//! 页面底下没有播放条。插件自己画预览的素材不用这一页。
//!
//! 播放器自己换到同一部作品的另一轨时，页面跟过去（[`settle`]）。

use serde_json::Value;

use super::field_labels::field_text;
use super::files::FileDialog;
use super::files_view;
use super::inspect::PreviewBody;
use super::inspect::support::is_audio_extension;
use super::inspect_metadata_view::current_card_metadata;
use super::inspect_view::audio_stage::{AudioMeta, audio_caption, cover_file, preview_entry};
use super::player::NO_PLAYER;
use super::plugin_ui::UiPlace;
use super::{ShellViewModel, group_list};

mod head;
mod tracks;
mod view;
mod wave;

pub(super) use tracks::{CURRENT, ROW};
pub(super) use view::{PageParts, SCROLL, WorkSignals, page};

/// 页面的排法，跟着窗口宽走。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Spread {
    /// 歌词在右边，大封面。
    Wide,
    /// 歌词在右边，封面小一号。
    Medium,
    /// 歌词排到曲目下面，整页一起滚。
    Stacked,
    /// 窄窗口：同上，封面和页边再小一号。
    Narrow,
}

impl Spread {
    pub(super) fn of(viewport: f32) -> Self {
        match viewport {
            width if width >= 1280.0 => Self::Wide,
            width if width > 1120.0 => Self::Medium,
            width if width > super::inspect_view::STACK_BREAKPOINT => Self::Stacked,
            _ => Self::Narrow,
        }
    }

    /// 歌词单独占右边一列。
    fn beside(self) -> bool {
        matches!(self, Self::Wide | Self::Medium)
    }
}

/// 正在预览的音频用这一页。
pub(super) fn shown(model: &ShellViewModel) -> bool {
    files_view::previewing(model)
        && model.plugin_ui.surface(&UiPlace::Preview).is_none()
        && model
            .inspect
            .open_path()
            .and_then(|path| path.rsplit_once('.'))
            .is_some_and(|(_, extension)| is_audio_extension(extension))
}

/// 播放器里的当前项就是这一页上的这一轨。
fn live(model: &ShellViewModel) -> bool {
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
enum TrackState {
    /// 还在读取。
    Loading,
    /// 没能播放。`retry` 时能重新准备播放源。
    Failed { reason: String, retry: bool },
    #[default]
    Ready,
}

/// 作品页除了曲目、歌词和播放状态以外的投影。
#[derive(Clone, Debug, Default, PartialEq)]
struct WorkView {
    title: String,
    /// 社团或专辑艺人，和发售的年月。
    byline: String,
    /// 声优、演唱者这些人。
    people: String,
    /// 本地封面文件。
    cover: Option<String>,
    state: TrackState,
    /// 播放器里的就是这一轨，进度、循环和播放按钮管得到它。
    live: bool,
}

impl WorkView {
    fn project(model: &ShellViewModel) -> Self {
        if !shown(model) {
            return Self::default();
        }
        let metadata = current_card_metadata(model);
        let meta = AudioMeta::Map(&metadata);
        let path = model.inspect.open_path().unwrap_or_default();
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
        let caption = audio_caption(name, extension, meta);
        let (title, owner) = match group_list::shown_heading(model) {
            Some((title, owner)) => (title, owner),
            None => (caption.title, caption.album.clone()),
        };
        let people = people(&metadata, &owner);
        let month = metadata
            .get("releaseDate")
            .or_else(|| metadata.get("year"))
            .map(year_month)
            .unwrap_or_default();
        Self {
            title,
            byline: [owner, month]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join("，"),
            people,
            cover: preview_entry(model)
                .cover
                .or_else(|| cover_file(model.inspect.facts.thumbnail_path.as_deref(), meta))
                .map(str::to_string),
            state: track_state(model),
            live: live(model),
        }
    }
}

/// 出声的人：艺人，没有时是声优。和前面写过的社团一样时不重复。
fn people(metadata: &std::collections::BTreeMap<String, Value>, owner: &str) -> String {
    ["artists", "artist", "voiceActors"]
        .into_iter()
        .filter_map(|key| metadata.get(key).map(|value| field_text(key, value)))
        .find(|text| !text.is_empty() && text != owner)
        .unwrap_or_default()
}

/// 发售日期写成「2026 年 10 月」；只有年份时写「2026 年」，认不出来时不写。
fn year_month(value: &Value) -> String {
    let text = match value {
        Value::String(text) => text.trim().to_string(),
        Value::Number(number) => number.to_string(),
        _ => return String::new(),
    };
    let mut parts = text.split(['-', '/', '.']);
    let number = |part: Option<&str>| part.and_then(|part| part.trim().parse::<u32>().ok());
    match (number(parts.next()), number(parts.next())) {
        (Some(year), Some(month)) if year >= 1000 && (1..=12).contains(&month) => {
            format!("{year} 年 {month} 月")
        }
        (Some(year), None) if (1000..10_000).contains(&year) => format!("{year} 年"),
        _ => String::new(),
    }
}

fn track_state(model: &ShellViewModel) -> TrackState {
    let failed = |reason: &str| TrackState::Failed {
        reason: match reason.trim() {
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

/// 页面跟着播放器走到哪了。
#[derive(Clone, Debug, Default)]
pub struct WorkPageState {
    /// 播放器装好的当前项就是这一页时，它的路径。
    mirrored: Option<String>,
}

/// 归约收尾：页面上的那一轨放着放着，播放器自己换到了同一部作品的另一轨，页面跟过去。
///
/// 只有页面原来就和播放器对着同一项时才跟；用户自己点开另一轨时，播放器还停在旧的那一项上，不能拉回去。
pub(super) fn settle(model: &mut ShellViewModel) {
    let path = shown(model)
        .then(|| model.inspect.open_path().map(str::to_string))
        .flatten();
    let Some(path) = path else {
        model.work_page.mirrored = None;
        return;
    };
    let player = &model.player;
    if player.mirrors_preview(model.inspect.current_repo_id(), Some(&path)) {
        model.work_page.mirrored = Some(path);
        return;
    }
    if model.work_page.mirrored.as_ref() != Some(&path) {
        model.work_page.mirrored = None;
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
        model.work_page.mirrored = None;
        group_list::open(model, &asset_id);
    }
}

/// 现在不能自己换页：不在屏幕上，正在写或者还没存好，开着菜单或对话框，或者文件变更进行中。
/// 过后 [`settle`] 再跟，菜单和改名框管的一直是打开它们时的那个文件。
fn held(model: &ShellViewModel) -> bool {
    let files = &model.files;
    !files_view::preview_on_screen(model)
        || model.inspect.being_edited()
        || files.entry_menu.is_some()
        || files.dialog != FileDialog::Closed
        || files.mutating
}

#[cfg(test)]
mod tests;
