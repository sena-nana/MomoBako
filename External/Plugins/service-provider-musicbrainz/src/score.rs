//! 应答变候选：每条录音挑一张最像的专辑，按标题、艺术家、专辑和时长算匹配度。

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::{json, Map, Value};

use momobako_mutsuki_plugin_sdk::candidates::{put_number, put_text};

use crate::Wanted;

/// 低于这个匹配度的不给用户看。
const MIN_CONFIDENCE: f64 = 0.5;
/// 标题差得这么远时，别的再像也不是同一首。
const MIN_TITLE: f64 = 0.5;
const MAX_RESULTS: usize = 5;
/// 四项各占多少。本机没有的那一项不算，其余的按比例补满。
const TITLE_WEIGHT: f64 = 0.45;
const ARTIST_WEIGHT: f64 = 0.25;
const ALBUM_WEIGHT: f64 = 0.15;
const DURATION_WEIGHT: f64 = 0.15;
/// 时长差在 3 秒内算一样，差到 30 秒算完全不像，中间按比例。
const SAME_DURATION_MS: f64 = 3_000.0;
const OTHER_DURATION_MS: f64 = 30_000.0;

#[derive(Debug, Deserialize)]
struct SearchResult {
    recordings: Vec<Recording>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Recording {
    id: String,
    title: String,
    #[serde(default)]
    length: Option<f64>,
    #[serde(default)]
    artist_credit: Vec<Credit>,
    #[serde(default)]
    releases: Vec<Release>,
}

#[derive(Debug, Deserialize)]
struct Credit {
    name: String,
    #[serde(default)]
    joinphrase: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Release {
    title: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    artist_credit: Vec<Credit>,
    #[serde(default)]
    release_group: Option<ReleaseGroup>,
    #[serde(default)]
    media: Vec<Medium>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct ReleaseGroup {
    #[serde(default)]
    primary_type: Option<String>,
    #[serde(default)]
    secondary_types: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Medium {
    #[serde(default)]
    position: Option<u64>,
    #[serde(default)]
    track: Vec<Track>,
}

#[derive(Debug, Deserialize)]
struct Track {
    /// 黑胶写成 `A1` 这样的，不是数字的不要。
    #[serde(default)]
    number: Option<String>,
}

/// 应答里够像的录音，最像的在前。匹配度一样时照服务给的先后；看起来一样的只留一条。
pub(crate) fn candidates(body: &[u8], wanted: &Wanted) -> Result<Vec<Value>, String> {
    let result: SearchResult = serde_json::from_slice(body).map_err(|error| {
        eprintln!("MusicBrainz answer could not be parsed: {error}");
        format!("MusicBrainz 的应答读不懂：{error}")
    })?;
    let mut scored = result
        .recordings
        .iter()
        .filter_map(|recording| {
            let release = best_release(recording, wanted);
            let confidence = confidence(recording, release, wanted)?;
            Some((confidence, fields(recording, release)))
        })
        .filter(|(confidence, _)| *confidence >= MIN_CONFIDENCE)
        .collect::<Vec<_>>();
    scored.sort_by(|left, right| right.0.total_cmp(&left.0));
    let mut seen = HashSet::new();
    Ok(scored
        .into_iter()
        .filter(|(_, fields)| {
            let look = ["title", "artist", "album", "trackNumber"]
                .map(|key| fields.get(key).map(Value::to_string));
            seen.insert(look)
        })
        .take(MAX_RESULTS)
        .map(|(confidence, fields)| {
            let confidence = (confidence * 100.0).round() / 100.0;
            json!({ "confidence": confidence, "fields": fields })
        })
        .collect())
}

/// 四项加权平均。标题差太远时不要。
fn confidence(recording: &Recording, release: Option<&Release>, wanted: &Wanted) -> Option<f64> {
    let title = similarity(&wanted.query.title, &recording.title);
    if title < MIN_TITLE {
        return None;
    }
    let mut parts = vec![(TITLE_WEIGHT, title)];
    if !wanted.query.artist.trim().is_empty() {
        let artist = credit(&recording.artist_credit);
        parts.push((ARTIST_WEIGHT, similarity(&wanted.query.artist, &artist)));
    }
    if !wanted.query.album.trim().is_empty() {
        let album = release.map_or(0.0, |release| {
            similarity(&wanted.query.album, &release.title)
        });
        parts.push((ALBUM_WEIGHT, album));
    }
    // 服务没有时长的录音很多，不因此扣分。
    if let (Some(local), Some(remote)) = (
        wanted.local.duration_ms.filter(|length| *length > 0.0),
        recording.length,
    ) {
        let off = ((local - remote).abs() - SAME_DURATION_MS).max(0.0);
        let same = 1.0 - off / (OTHER_DURATION_MS - SAME_DURATION_MS);
        parts.push((DURATION_WEIGHT, same.max(0.0)));
    }
    let total = parts.iter().map(|(weight, _)| weight).sum::<f64>();
    let sum = parts
        .iter()
        .map(|(weight, part)| weight * part)
        .sum::<f64>();
    Some(sum / total)
}

/// 一条录音常在好几张专辑里。先看哪张名字最像要找的，再看是不是正式发行的专辑（不是合辑），最后挑最早的。
fn best_release<'a>(recording: &'a Recording, wanted: &Wanted) -> Option<&'a Release> {
    let rank = |release: &Release| {
        let named = similarity(&wanted.query.album, &release.title);
        let official = release.status.as_deref() == Some("Official");
        let album = release.release_group.as_ref().is_some_and(|group| {
            group.primary_type.as_deref() == Some("Album") && group.secondary_types.is_empty()
        });
        // 没有日期的排在有日期的后面。
        let date = release
            .date
            .clone()
            .filter(|date| !date.is_empty())
            .unwrap_or_else(|| "9999".into());
        (
            (named * 100.0) as u64,
            official,
            album,
            std::cmp::Reverse(date),
        )
    };
    // `max_by_key` 遇到一样的取最后一个，倒过来就是服务排在前面的那个。
    recording
        .releases
        .iter()
        .rev()
        .max_by_key(|release| rank(release))
}

fn fields(recording: &Recording, release: Option<&Release>) -> Map<String, Value> {
    let mut fields = Map::new();
    put_text(&mut fields, "title", &recording.title);
    put_text(&mut fields, "artist", &credit(&recording.artist_credit));
    if let Some(release) = release {
        put_text(&mut fields, "album", &release.title);
        put_text(&mut fields, "albumArtist", &credit(&release.artist_credit));
        let date = release.date.as_deref().unwrap_or_default();
        put_number(
            &mut fields,
            "year",
            date.get(..4).and_then(|year| year.parse().ok()),
        );
        put_text(&mut fields, "releaseDate", date);
        // 搜索只带这条录音所在的那张碟和那条音轨。
        if let Some(medium) = release.media.first() {
            let number = medium.track.first().and_then(|track| track.number.as_ref());
            put_number(
                &mut fields,
                "trackNumber",
                number.and_then(|number| number.trim().parse().ok()),
            );
            put_number(&mut fields, "discNumber", medium.position);
        }
    }
    put_text(&mut fields, "musicBrainzId", &recording.id);
    fields
}

/// 署名连成一行，用服务给的连接词。
fn credit(credits: &[Credit]) -> String {
    credits
        .iter()
        .map(|credit| {
            format!(
                "{}{}",
                credit.name,
                credit.joinphrase.as_deref().unwrap_or("")
            )
        })
        .collect()
}

/// 两段文字有多像，0 到 1：去掉大小写、空白和标点以后一样是 1，否则比相邻两个字的重合程度（Dice 系数）。
fn similarity(left: &str, right: &str) -> f64 {
    let (left, right) = (plain(left), plain(right));
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }
    if left == right {
        return 1.0;
    }
    let mut pairs = HashMap::new();
    for pair in left.windows(2) {
        *pairs.entry(pair).or_insert(0_usize) += 1;
    }
    let shared = right
        .windows(2)
        .filter(|pair| match pairs.get_mut(*pair) {
            Some(count) if *count > 0 => {
                *count -= 1;
                true
            }
            _ => false,
        })
        .count();
    let total = left.len() + right.len() - 2;
    if total == 0 {
        0.0
    } else {
        2.0 * shared as f64 / total as f64
    }
}

fn plain(text: &str) -> Vec<char> {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similarity_ignores_case_and_punctuation() {
        assert_eq!(similarity("Night-Flight!", "night flight"), 1.0);
        assert_eq!(similarity("夜", "昼"), 0.0);
        assert_eq!(similarity("", "昼"), 0.0);
        let close = similarity("夜航船", "夜航");
        assert!(close > 0.5 && close < 1.0, "{close}");
    }
}
