//! 播放中换字幕和音轨。
//!
//! 能换的和正在用的由流式会话给出，这里留一份给界面看。选过的记到换文件夹为止：一季番剧放在同一个文件夹里，
//! 换下一集接着用同样的字幕和音轨，不用每集再选。

use super::PlayerState;
use super::stream::{TrackName, TrackPick, Tracks};

/// 在一个文件夹里选过的，没选过的那一样为空。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Taste {
    repo_id: Option<String>,
    folder: String,
    /// 选了不显示时里面是空的。
    subtitle: Option<Option<TrackName>>,
    sound: Option<TrackName>,
}

/// 和选过的那条一样的：名字和说明都相同的最好，其次名字相同。
fn alike(list: &[TrackName], wanted: &TrackName) -> Option<usize> {
    let same = list.iter().position(|track| track == wanted);
    same.or_else(|| list.iter().position(|track| track.name == wanted.name))
}

impl Taste {
    /// 照选过的，在 `tracks` 里该换哪几条。
    fn picks(&self, tracks: &Tracks) -> Vec<TrackPick> {
        let subtitle = match &self.subtitle {
            None => None,
            Some(None) => Some(TrackPick::Subtitle(None)),
            Some(Some(wanted)) => {
                alike(&tracks.subtitles, wanted).map(|index| TrackPick::Subtitle(Some(index)))
            }
        };
        let sound = self
            .sound
            .as_ref()
            .and_then(|wanted| alike(&tracks.sounds, wanted))
            .map(TrackPick::Sound);
        subtitle.into_iter().chain(sound).collect()
    }
}

impl PlayerState {
    /// 当前项能换的字幕和音轨。
    pub(crate) fn tracks(&self) -> &Tracks {
        &self.tracks
    }

    /// 从会话抄一份。选中的字幕显示不了时会话会自己改掉。
    pub(crate) fn sync_tracks(&mut self) {
        self.tracks = self
            .stream
            .as_ref()
            .map(|stream| stream.tracks())
            .unwrap_or_default();
    }

    /// 场景没有流式会话，直接摆出能换的。
    #[cfg(any(test, feature = "acceptance"))]
    pub(crate) fn show_tracks(&mut self, tracks: Tracks) {
        self.tracks = tracks;
    }

    /// 用户换了一条，马上生效并记下。
    pub(super) fn pick_track(&mut self, pick: TrackPick) {
        if !self.tracks.pick(pick) {
            return;
        }
        if let Some(stream) = &self.stream {
            stream.pick(pick);
        }
        let place = self.track_place();
        if (&self.taste.repo_id, &self.taste.folder) != (&place.repo_id, &place.folder) {
            self.taste = place;
        }
        match pick {
            TrackPick::Subtitle(index) => {
                self.taste.subtitle =
                    Some(index.and_then(|index| self.tracks.subtitles.get(index).cloned()));
            }
            TrackPick::Sound(index) => self.taste.sound = self.tracks.sounds.get(index).cloned(),
        }
    }

    /// 刚接上流式会话：同一个文件夹里选过的接着用。
    pub(super) fn adopt_tracks(&mut self) {
        self.sync_tracks();
        let place = self.track_place();
        if (&self.taste.repo_id, &self.taste.folder) != (&place.repo_id, &place.folder) {
            return;
        }
        for pick in self.taste.picks(&self.tracks) {
            if self.tracks.pick(pick)
                && let Some(stream) = &self.stream
            {
                stream.pick(pick);
            }
        }
    }

    /// 当前项在哪个文件夹，还什么都没选。
    fn track_place(&self) -> Taste {
        let path = self.current_item().map_or("", |item| item.path.as_str());
        Taste {
            repo_id: self.repo_id.clone(),
            folder: path
                .rsplit_once('/')
                .map_or("", |(folder, _)| folder)
                .to_string(),
            ..Taste::default()
        }
    }
}
