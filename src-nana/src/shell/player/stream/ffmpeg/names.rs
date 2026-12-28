//! 字幕和音轨在菜单里叫什么：先认语言，认不出时用轨道自己的名字；两条同名时在后面写上原名。

use crate::backend::services::media_probe::MediaTrack;
use crate::shell::field_labels::language_name;

use super::super::tracks::TrackName;
use super::subtitles::{Chinese, Place, Subtitle, chinese};

/// 轨道名里常见的语言写法，代码以外的。
const SPELLED: &[(&str, &str)] = &[
    ("english", "英语"),
    ("英", "英语"),
    ("japanese", "日语"),
    ("日", "日语"),
    ("jp", "日语"),
    ("korean", "韩语"),
    ("韩", "韩语"),
    ("french", "法语"),
    ("german", "德语"),
    ("spanish", "西班牙语"),
    ("russian", "俄语"),
];
/// 名字里有这些的是评论音轨。
const COMMENTARY: &[&str] = &["评论", "評論", "commentary", "コメンタリー", "解说", "解說"];
/// 粤语的写法。
const CANTONESE: &[&str] = &["yue", "cantonese"];

pub(super) fn subtitles(list: &[Subtitle]) -> Vec<TrackName> {
    let names = list.iter().map(|subtitle| {
        let name = subtitle_language(&subtitle.language, &subtitle.words);
        let note = if matches!(subtitle.place, Place::File(_)) {
            "外挂文件"
        } else if subtitle.forced {
            "只有招牌"
        } else {
            ""
        };
        (name, note, subtitle.words.as_str())
    });
    settle(names, "字幕")
}

pub(super) fn sounds(tracks: &[MediaTrack]) -> Vec<TrackName> {
    let names = tracks.iter().map(|track| {
        let words = track.title.to_lowercase();
        let commentary = COMMENTARY.iter().any(|mark| words.contains(mark));
        let note = if commentary { "评论音轨" } else { "" };
        let name = sound_language(&track.language, &track.title);
        (name, note, track.title.as_str())
    });
    settle(names, "音轨")
}

/// 「简体中文」「简体和日语」「英语」。
fn subtitle_language(language: &str, words: &str) -> Option<String> {
    let Some(kind) = chinese(language, words) else {
        return spoken(language, words).map(str::to_string);
    };
    // 双语字幕：名字里除了中文还写了别的。
    let lower = words.to_lowercase();
    let second = if ["jpsc", "scjp", "jptc", "tcjp"]
        .iter()
        .any(|mark| lower.contains(mark))
    {
        Some("日语")
    } else {
        named(words)
    };
    let (alone, paired) = match kind {
        Chinese::Simplified => ("简体中文", "简体"),
        Chinese::Traditional => ("繁体中文", "繁体"),
        Chinese::Unsaid => ("中文", "中文"),
    };
    Some(match second {
        Some(second) => format!("{paired}和{second}"),
        None => alone.to_string(),
    })
}

fn sound_language(language: &str, words: &str) -> Option<String> {
    let cantonese = words.contains('粤')
        || words.contains('粵')
        || tokens(language)
            .chain(tokens(words))
            .any(|token| CANTONESE.contains(&token.as_str()));
    if cantonese {
        return Some("粤语".into());
    }
    if chinese(language, words).is_some() {
        return Some("国语".into());
    }
    spoken(language, words).map(str::to_string)
}

/// 代码写明了就用代码：`en`、`de` 在别的语言的轨道名里是常用词。没写或写着英语时先看名字，
/// MKV 没写语言会报成英语。
fn spoken(language: &str, words: &str) -> Option<&'static str> {
    let stated = language_name(language);
    if stated.is_some_and(|name| name != "英语") {
        return stated;
    }
    named(words).or(stated)
}

/// 名字里写了哪种语言，中文不算（见 [`chinese`]）。
fn named(words: &str) -> Option<&'static str> {
    let lower = words.to_lowercase();
    tokens(words)
        .find_map(|token| {
            let spelled = SPELLED.iter().find(|(mark, _)| *mark == token);
            spelled
                .map(|(_, name)| *name)
                .or_else(|| language_name(&token))
                .filter(|name| !name.contains("中文"))
        })
        .or_else(|| {
            let mut spelled = SPELLED.iter().filter(|(mark, _)| !mark.is_ascii());
            spelled
                .find(|(mark, _)| lower.contains(mark))
                .map(|(_, name)| *name)
        })
}

fn tokens(words: &str) -> impl Iterator<Item = String> {
    words
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>()
        .into_iter()
}

/// 没认出语言的用原名，也没有原名的写第几条；看起来还是一样的，把原名写在后面，没有原名就写第几条。
fn settle<'a>(
    names: impl Iterator<Item = (Option<String>, &'static str, &'a str)>,
    kind: &str,
) -> Vec<TrackName> {
    let rows: Vec<(TrackName, &str)> = names
        .enumerate()
        .map(|(index, (name, note, words))| {
            let words = words.trim();
            let name = name.unwrap_or_else(|| match words {
                "" => format!("{kind} {}", index + 1),
                words => words.to_string(),
            });
            let note = note.to_string();
            (TrackName { name, note }, words)
        })
        .collect();
    let twins = |track: &TrackName| rows.iter().filter(|(other, _)| other == track).count() > 1;
    let mut settled: Vec<TrackName> = rows
        .iter()
        .map(|(track, words)| {
            let mut track = track.clone();
            if twins(&track) && !words.is_empty() && *words != track.name {
                track.note = (*words).to_string();
            }
            track
        })
        .collect();
    for index in 1..settled.len() {
        if settled[..index].contains(&settled[index]) {
            settled[index].note = format!("第 {} 条", index + 1);
        }
    }
    settled
}
