//! 把文件名和上层文件夹合起来，判断是不是番剧，写出要填的字段。

use serde_json::{json, Map, Value};

use crate::release::{read, Release};
use crate::words::{self, BONUS_SEASON};

/// 归类用的文件夹，名字不会是片名。
const SHELVES: &[&str] = &[
    "下载",
    "downloads",
    "download",
    "番剧",
    "动画",
    "anime",
    "视频",
    "video",
    "videos",
    "影片",
    "新建文件夹",
    "未分类",
    "temp",
];

/// 一个文件要填的字段。不像番剧时为空，什么都不填。
///
/// 算法：文件名自己够用就只看它；缺字幕组或标题时往上看两层文件夹，跳过「Season 2」「SPs」这种只分季和
/// 特典的。普通视频也会叫「xx - 02」，所以要有番剧才有的写法才认：
/// - 有字幕组，并且有番剧发布才写的标签；字幕组和集数都写在文件名里时，有普通的发布标签也算；
/// - 没有字幕组，但写的是「第几话」，或者集数单独在方括号里又带标签。这时要写明类型，
///   因为类型规则只看字幕组和 Bangumi 编号。
pub fn defaults(path: &str) -> Option<Map<String, Value>> {
    let mut folders: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let file = folders.pop()?;
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let mut release = read(stem, true);
    let mut bonus = release.extra.is_some();
    let mut extras_folder = false;
    let own_group = release.group.is_some();
    for folder in folders.into_iter().rev().take(2) {
        // 名字已经够用，再往上只看季。
        let complete = release.group.is_some() && release.title.is_some();
        if complete && release.season.is_some() {
            break;
        }
        if words::is_extras_folder(folder) {
            bonus = true;
            extras_folder = true;
            continue;
        }
        let above = read(folder, false);
        if above.title.is_none() && above.season.is_some() {
            release.season = release.season.or(above.season);
            continue;
        }
        if SHELVES.contains(&folder.to_lowercase().as_str()) {
            break;
        }
        if above.title == release.title {
            release.season = release.season.or(above.season);
        }
        if !complete {
            adopt(&mut release, above);
        }
        break;
    }
    let title = release.title.clone()?;
    let extra = release.extra.as_ref().is_some_and(|extra| {
        let label = extra.label.as_deref();
        label.is_none_or(words::is_anime_only)
    });
    let numbered = release.episode.is_some() || extra || extras_folder;
    let fansub =
        release.group.is_some() && ((own_group && numbered && release.tagged) || release.strong);
    let talk = release.episode.is_some_and(|episode| episode.talk);
    if !fansub && !talk && !(release.bracketed && release.tagged) {
        return None;
    }
    Some(fields(release, title, bonus, fansub))
}

/// 用文件夹补文件名里没有的。
fn adopt(release: &mut Release, above: Release) {
    release.group = release.group.take().or(above.group);
    if release.title.is_none() {
        release.title = above.title;
        release.season = release.season.or(above.season);
    }
    release.year = release.year.or(above.year);
    if release.languages.is_empty() {
        release.languages = above.languages;
    }
    release.tagged |= above.tagged;
    release.strong |= above.strong;
}

fn fields(release: Release, title: String, bonus: bool, fansub: bool) -> Map<String, Value> {
    let mut fields = Map::from_iter([("title".to_string(), json!(title))]);
    let mut put = |key: &str, value: Value| {
        fields.insert(key.to_string(), value);
    };
    let season = release.season.map(words::season_title);
    let aside = release
        .extra
        .as_ref()
        .map(|extra| extra.season)
        .or(bonus.then_some(BONUS_SEASON));
    // 特典和正片分成两组，季名写在前面。
    let season = match (season, aside) {
        (Some(season), Some(aside)) => Some(format!("{season} {aside}")),
        (season, aside) => season.or(aside.map(String::from)),
    };
    if let Some(season) = season {
        put("seasonTitle", json!(season));
    }
    let extra_number = release.extra.as_ref().and_then(|extra| extra.number);
    if let Some(number) = release
        .episode
        .map(|episode| episode.number)
        .or(extra_number)
    {
        // 整集写成整数，只有「12.5」这种总集篇带小数。
        let whole = number.fract() == 0.0;
        put(
            "episodeNumber",
            if whole {
                json!(number as u64)
            } else {
                json!(number)
            },
        );
    }
    let label = release.extra.and_then(|extra| extra.label);
    if let Some(name) = release.episode_title.or(label) {
        put("episodeTitle", json!(name));
    }
    match release.group {
        Some(group) if fansub => put("fansubGroup", json!(group)),
        _ => put("libraryKind", json!("anime")),
    }
    if let Some(year) = release.year {
        put("year", json!(year));
    }
    if !release.languages.is_empty() {
        put("subtitleLanguages", json!(release.languages));
    }
    fields
}
