//! 能换的字幕和音轨，以及现在用的是哪一条。

/// 菜单里的一项。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct TrackName {
    /// 语言，如「简体中文」；认不出时是轨道自己的名字或第几条。
    pub name: String,
    /// 补充说明：外挂文件、评论音轨，或者用来分开两条同名轨道的原名。
    pub note: String,
}

/// 一个视频的字幕和音轨。解码器不能换时两张表都是空的。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Tracks {
    pub subtitles: Vec<TrackName>,
    pub sounds: Vec<TrackName>,
    /// 正在显示的字幕，不显示时为空。
    pub subtitle: Option<usize>,
    pub sound: usize,
}

/// 换成哪一条。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrackPick {
    /// 为空时不显示字幕。
    Subtitle(Option<usize>),
    Sound(usize),
}

impl Tracks {
    /// 有没有可换的：有字幕，或者音轨不止一条。
    pub(crate) fn any(&self) -> bool {
        !self.subtitles.is_empty() || self.sounds.len() > 1
    }

    /// 换一条，返回有没有变。没有这一条时不动。
    pub(crate) fn pick(&mut self, pick: TrackPick) -> bool {
        let before = (self.subtitle, self.sound);
        match pick {
            TrackPick::Subtitle(None) => self.subtitle = None,
            TrackPick::Subtitle(Some(index)) if index < self.subtitles.len() => {
                self.subtitle = Some(index);
            }
            TrackPick::Sound(index) if index < self.sounds.len() => self.sound = index,
            TrackPick::Subtitle(_) | TrackPick::Sound(_) => {}
        }
        before != (self.subtitle, self.sound)
    }

    /// 选中的字幕显示不了：改成不显示，并在那一项后面说明。
    pub(super) fn drop_subtitle(&mut self) {
        if let Some(failed) = self.subtitle.take()
            && let Some(track) = self.subtitles.get_mut(failed)
        {
            track.note = "读不出来".into();
        }
    }
}
