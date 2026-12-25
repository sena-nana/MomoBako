//! 影视：把文件名和上层文件夹合起来，判断是不是电影或剧集，写出要填的字段。

use serde_json::{json, Map, Value};

use crate::scene::{number, read, Mark, Scene};
use crate::words;

/// 特别篇归在第 0 季，和片库软件的习惯一样。
const SPECIALS: u32 = 0;

/// 上层文件夹是什么。
enum Folder {
    /// 只分季：「Season 1」「第一季」「Specials」。
    Season(u32),
    /// 放预告、花絮的。
    Bonus,
    /// 归类用的，再往上也不会有片名。
    Shelf,
    /// 可能是片名。
    Work(Box<Scene>),
}

fn folder(name: &str) -> Folder {
    let lower = name.trim().to_lowercase();
    if words::is_shelf(name) {
        return Folder::Shelf;
    }
    if ["specials", "特别篇", "番外"].contains(&lower.as_str()) {
        return Folder::Season(SPECIALS);
    }
    let bonus = [
        "sample",
        "samples",
        "trailers",
        "trailer",
        "featurettes",
        "behind the scenes",
        "deleted scenes",
        "interviews",
        "预告",
        "花絮",
    ];
    if words::is_extras_folder(name) || bonus.contains(&lower.as_str()) {
        return Folder::Bonus;
    }
    let scene = read(name, false);
    let short = lower.strip_prefix('s').and_then(|rest| number(rest, 2));
    match scene.season.or(short) {
        Some(season) if scene.title.is_none() || short.is_some() => Folder::Season(season),
        _ => Folder::Work(Box::new(scene)),
    }
}

/// 一个文件要填的字段。不像影视时为空，什么都不填。
///
/// 算法：先读文件名，再往上看三层文件夹，补上片名、年份和季。算不算影视：
/// - 写明是第几集的（`S01E02`、「第02集」）是剧集；只写「E02」的，要另有标签、年份或分季的文件夹；
/// - 名字里只有编号的，要放在分季的文件夹或带片源标签的文件夹里；
/// - 其余的要有括号里的年份、年份加标签，或者片源标签，才当成电影。
///
/// 剧集总是写上季，没写的算第一季：成组的规则靠它把剧集和电影分开。
pub fn defaults(path: &str) -> Option<Map<String, Value>> {
    let mut folders: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let file = folders.pop()?;
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let (mut season, mut work, mut aside) = (None, None, false);
    for name in folders.into_iter().rev().take(3) {
        match folder(name) {
            Folder::Season(found) => season = season.or(Some(found)),
            Folder::Bonus => aside = true,
            Folder::Shelf => break,
            Folder::Work(found) => {
                work = Some(*found);
                break;
            }
        }
    }
    let work = work.unwrap_or_default();
    let in_season = season.is_some() || work.season.is_some();
    // 在分季的文件夹里，「Episode 5 (2020)」是集数，不是片名。
    let mut scene = read(stem, !in_season);
    if aside {
        scene.bonus.get_or_insert_with(|| stem.to_string());
    }
    if scene.mark.is_none() && scene.bonus.is_none() && (in_season || work.sourced) {
        bare_number(&mut scene, &work, in_season);
    }
    if scene.mark.is_some_and(|mark| mark.loose)
        && !(scene.tagged || scene.year.is_some() || in_season || work.sourced)
    {
        return None;
    }
    let same = scene.title.is_some() && scene.title == work.title;
    if scene.bonus.is_some() && (!film(&scene) || aside && scene.year.is_none()) && film(&work) {
        // 花絮有自己的名字，算在文件夹写的那部片子下面，自己的名字整个留作这一段的标题。
        let lower = |title: &Option<String>| title.as_ref().map(|title| title.to_lowercase());
        if lower(&scene.title) != lower(&work.title) {
            scene.bonus = Some(stem.to_string());
        }
        scene.title = work.title.clone();
        scene.original = work.original.clone();
        scene.year = scene.year.or(work.year);
    } else if scene.title.is_none() && scene.mark.is_some() {
        scene.title = work.title.clone();
        scene.original = work.original.clone();
        scene.year = scene.year.or(work.year);
    } else if same {
        scene.dated |= work.dated && scene.year.is_none();
        scene.year = scene.year.or(work.year);
        scene.original = scene.original.take().or(work.original.clone());
    }
    let series = scene.mark.is_some() && scene.bonus.is_none();
    if !series && !film(&scene) && !(scene.bonus.is_some() && film(&work)) {
        return None;
    }
    let title = scene.title.clone()?;
    let season = scene.season.or(season).or(work.season);
    Some(fields(scene, title, season))
}

/// 单看这个名字就是影视。
fn film(scene: &Scene) -> bool {
    scene.dated || scene.sourced || (scene.year.is_some() && scene.tagged)
}

/// 「01.mp4」「01 - 潮位表.mp4」「剧名 01.mp4」：编号没有别的记号，靠所在的文件夹才知道是集数。
fn bare_number(scene: &mut Scene, work: &Scene, in_season: bool) {
    let Some(title) = scene.title.clone() else {
        return;
    };
    // 片名本身以数字开头，如「300 (2006)/300.mkv」；自己写了年份的是一套电影里的一部。
    // 片源标签剧集也写，只有不在分季的文件夹里、又不光是编号时才算电影。
    let bare = number(&title, 3).is_some();
    let own = if in_season {
        scene.year.is_some() && !bare
    } else {
        scene.year.is_some() || scene.sourced && !bare
    };
    if Some(&title) == work.title.as_ref() || own {
        return;
    }
    let digits = title.bytes().take_while(u8::is_ascii_digit).count();
    let (first, rest) = title.split_at(digits);
    let broken = rest.is_empty() || rest.starts_with([' ', '-', '.', '、', '_']);
    if let Some(found) = number(first, 3).filter(|_| broken) {
        scene.mark = Some(loose(found));
        let rest = words::trim(rest.trim_start_matches('、'));
        scene.episode_title = (!rest.is_empty()).then(|| rest.to_string());
        scene.title = None;
        return;
    }
    let before = title.trim_end_matches(|letter: char| letter.is_ascii_digit());
    if let Some(found) = number(&title[before.len()..], 3) {
        let before = words::trim(before);
        if Some(before) == work.title.as_deref() {
            scene.mark = Some(loose(found));
            scene.title = Some(before.to_string());
        }
    }
}

fn loose(number: u32) -> Mark {
    Mark {
        season: None,
        number,
        last: None,
        loose: true,
    }
}

fn fields(scene: Scene, title: String, season: Option<u32>) -> Map<String, Value> {
    let mut fields = Map::from_iter([("title".to_string(), json!(title))]);
    let mut put = |key: &str, value: Value| {
        fields.insert(key.to_string(), value);
    };
    if let Some(original) = scene.original {
        put("originalTitle", json!(original));
    }
    if let Some(year) = scene.year {
        put("year", json!(year));
    }
    if let Some(bonus) = scene.bonus {
        put("episodeTitle", json!(bonus));
    } else if let Some(mark) = scene.mark {
        let season = season.unwrap_or(1);
        put("seasonNumber", json!(season));
        let name = match season {
            SPECIALS => "特别篇".to_string(),
            season => words::season_title(season),
        };
        put("seasonTitle", json!(name));
        put("episodeNumber", json!(mark.number));
        if let Some(name) = scene.episode_title {
            put("episodeTitle", json!(name));
        }
    }
    if !scene.audio.is_empty() {
        put("audioLanguages", json!(scene.audio));
    }
    if !scene.subtitles.is_empty() {
        put("subtitleLanguages", json!(scene.subtitles));
    }
    fields
}
