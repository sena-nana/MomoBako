//! 作品文件夹里装的是什么：每个文件的身份，和整个文件夹算不算音声作品。

use std::fs;
use std::path::Path;

/// 播放页会读的歌词扩展名，先后和宿主一样。
pub const LYRICS: &[&str] = &["lrc", "vtt", "srt"];

const TRACKS: &[&str] = &[
    "mp3", "ogg", "opus", "wav", "aac", "flac", "m4a", "mka", "aiff", "aif", "wma", "ape", "wv",
    "webm", "mp4", "mkv", "mov", "avi", "m4v", "wmv",
];
const COMPANIONS: &[&str] = &["txt", "pdf", "jpg", "jpeg", "png", "webp"];
/// 有这些就是游戏，不是音声。
const PROGRAMS: &[&str] = &["exe", "apk", "rgss3a", "rpgmvp", "xp3", "swf"];

/// 最多往下看几层文件夹、几个文件。放得下多碟和「mp3 / wav」分开放的作品，又不会在大文件夹里走太久。
const MAX_DEPTH: usize = 4;
const MAX_ENTRIES: usize = 2_000;

/// 一个文件在作品里是什么。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Track,
    Lyric,
    /// 封面、插图和说明书。
    Companion,
}

impl Role {
    /// 按扩展名分，不属于作品的为空。
    pub fn of(extension: &str) -> Option<Self> {
        let extension = extension.to_ascii_lowercase();
        let extension = extension.as_str();
        if TRACKS.contains(&extension) {
            Some(Self::Track)
        } else if LYRICS.contains(&extension) || extension == "ass" {
            Some(Self::Lyric)
        } else if COMPANIONS.contains(&extension) {
            Some(Self::Companion)
        } else {
            None
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Track => "audio",
            Self::Lyric => "lyric",
            Self::Companion => "companion",
        }
    }
}

/// 有能放的、又没有游戏程序的才是音声作品。
///
/// 一层一层往下看：游戏程序一般放在最上面，看到就不用再走。文件夹读不出来时当成不是，下次同步再认。
pub fn is_audio_work(root: &Path) -> bool {
    let mut level = vec![root.to_path_buf()];
    let (mut playable, mut seen) = (false, 0);
    for _ in 0..MAX_DEPTH {
        let mut below = Vec::new();
        for folder in level {
            let entries = match fs::read_dir(&folder) {
                Ok(entries) => entries,
                Err(error) => {
                    eprintln!("ASMR 作品文件夹读不出来：{}：{error}", folder.display());
                    continue;
                }
            };
            for entry in entries.flatten() {
                seen += 1;
                if seen > MAX_ENTRIES {
                    return playable;
                }
                let path = entry.path();
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    below.push(path);
                    continue;
                }
                let extension = path.extension().and_then(|extension| extension.to_str());
                let extension = extension.unwrap_or_default().to_ascii_lowercase();
                if PROGRAMS.contains(&extension.as_str()) {
                    return false;
                }
                playable |= Role::of(&extension) == Some(Role::Track);
            }
        }
        level = below;
    }
    playable
}
