//! 控制条上的字幕和音轨：右组最前面写着现在的字幕，点开的单子上面选字幕，下面选音轨（画法见 `media_page/menu.rs`）。
//!
//! 没有字幕、音轨也只有一条时不出现。

use nana_ui::runtime::view::{AnyView, Signal};

use super::stage::StageView;
use crate::shell::media_page::menu::{self, Choice, Section};
use crate::shell::player::{PlayerMessage, TrackName, TrackPick, Tracks};
use crate::shell::{ShellMessage, ShellViewModel};

/// 有什么可换的，和单子开在哪里。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct TracksView {
    /// 没有可换的时为空。
    tracks: Option<Tracks>,
    open: bool,
    /// 单子开在全屏还是页面上。两边的画面可能同时在，只开看得见的那一张。
    full: bool,
}

impl TracksView {
    pub(super) fn project(model: &ShellViewModel) -> Self {
        Self {
            tracks: super::switchable(model).then(|| model.player.tracks().clone()),
            open: model.image_view.menu_open(),
            full: model.image_view.is_full(),
        }
    }

    /// 按钮上的字：现在的字幕；没有字幕只有音轨可换时写音轨。
    fn words(&self) -> String {
        let Some(tracks) = &self.tracks else {
            return String::new();
        };
        let name = |list: &[TrackName], index: usize| {
            list.get(index)
                .map_or_else(String::new, |track| track.name.clone())
        };
        if tracks.subtitles.is_empty() {
            return name(&tracks.sounds, tracks.sound);
        }
        tracks.subtitle.map_or_else(
            || "不显示字幕".into(),
            |index| name(&tracks.subtitles, index),
        )
    }

    fn picked(&self, pick: TrackPick) -> bool {
        self.tracks.as_ref().is_some_and(|tracks| match pick {
            TrackPick::Subtitle(index) => tracks.subtitle == index,
            TrackPick::Sound(index) => tracks.sound == index,
        })
    }
}

/// 按钮和它的单子。`full` 是画在全屏里的那一份。
pub(super) fn menu(stage: Signal<StageView>, full: bool) -> AnyView {
    menu::menu(
        "watch-tracks",
        "字幕和音轨",
        move || stage.with(|stage| stage.tracks.words()),
        move || {
            stage.with(|stage| {
                let view = &stage.tracks;
                let open = view.open && view.full == full;
                view.tracks.as_ref().filter(|_| open).map(sections)
            })
        },
        move |key| stage.with(|stage| pick_of(key).is_some_and(|pick| stage.tracks.picked(pick))),
        |key| pick_of(key).map(|pick| ShellMessage::Player(PlayerMessage::PickTrack(pick))),
    )
}

const SUBTITLE: &str = "watch-subtitle-";
const SOUND: &str = "watch-sound-";
const NONE: &str = "none";

/// 两段单子，没有字幕时只有音轨。
fn sections(tracks: &Tracks) -> Vec<Section> {
    let rows = |prefix: &str, list: &[TrackName]| {
        list.iter()
            .enumerate()
            .map(|(index, track)| Choice {
                key: format!("{prefix}{index}"),
                name: track.name.clone(),
                note: track.note.clone(),
            })
            .collect::<Vec<_>>()
    };
    let mut subtitles = rows(SUBTITLE, &tracks.subtitles);
    if !subtitles.is_empty() {
        subtitles.push(Choice {
            key: format!("{SUBTITLE}{NONE}"),
            name: "不显示".into(),
            note: String::new(),
        });
    }
    let parts = [("字幕", subtitles), ("音轨", rows(SOUND, &tracks.sounds))];
    parts
        .into_iter()
        .filter(|(_, rows)| !rows.is_empty())
        .map(|(title, rows)| Section { title, rows })
        .collect()
}

/// 行的键说的是哪一条轨道。
fn pick_of(key: &str) -> Option<TrackPick> {
    if let Some(index) = key.strip_prefix(SOUND) {
        return index.parse().ok().map(TrackPick::Sound);
    }
    match key.strip_prefix(SUBTITLE)? {
        NONE => Some(TrackPick::Subtitle(None)),
        index => index
            .parse()
            .ok()
            .map(|index| TrackPick::Subtitle(Some(index))),
    }
}
