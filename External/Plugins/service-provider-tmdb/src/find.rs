//! 找一个文件的候选：先搜片名，再给剧集要那一季的集目录。

use serde_json::{json, Value};

use crate::{
    answer::{Page, Season, Title},
    request::{Service, Trouble},
    score::{confidence, MIN_CONFIDENCE},
    Wanted,
};

/// 最多给用户几个结果。
const MAX_RESULTS: usize = 5;
/// 只给最像的几部剧要集目录，免得查一个文件发一串请求。
const MAX_SEASONS: usize = 3;
/// TMDB 上没有这一季、没有这一集时，匹配度打几折。
const NO_SEASON: f64 = 0.8;
const NO_EPISODE: f64 = 0.9;
/// 名字最多用这么多个字，元数据再长也不会撑爆网址。
const MAX_CHARS: usize = 200;

/// 够像的结果，最像的在前。
///
/// 依次搜标题和原名，电影先带年份再不带，搜到够像的就停：带年份能把同名的老片排除在外，
/// 不带年份能找回年份写错的。
pub(crate) fn candidates(wanted: &Wanted, service: &Service) -> Result<Vec<Value>, Trouble> {
    let season = wanted.season();
    let path = if season.is_some() {
        "/search/tv"
    } else {
        "/search/movie"
    };
    let year = wanted.year().filter(|_| season.is_none());
    let year = year.map(|year| year.to_string());
    let mut found = Vec::new();
    'search: for name in names(wanted) {
        for year in [year.as_deref(), None] {
            let mut query = vec![("query", name.as_str()), ("include_adult", "false")];
            query.extend(year.map(|year| ("year", year)));
            let page = service.get::<Page>(path, &query)?;
            found = ranked(page.map(|page| page.results).unwrap_or_default(), wanted);
            if !found.is_empty() {
                break 'search;
            }
            if year.is_none() {
                break;
            }
        }
    }
    let mut scored = Vec::new();
    for (at, (confidence, title)) in found.into_iter().take(MAX_RESULTS).enumerate() {
        scored.push(match season {
            None => (confidence, title.movie()),
            Some(number) if at < MAX_SEASONS => {
                let path = format!("/tv/{}/season/{number}", title.id);
                let season = service.get::<Season>(&path, &[])?;
                let episodes = season.iter().flat_map(|season| &season.episodes);
                let episode = wanted.episode().and_then(|wanted| {
                    let mut episodes = episodes;
                    episodes.find(|episode| episode.episode_number == wanted)
                });
                let part = match (&season, episode, wanted.local.episode_number) {
                    (None, _, _) => NO_SEASON,
                    (Some(_), None, Some(_)) => NO_EPISODE,
                    _ => 1.0,
                };
                let fields = title.episode(number, season.as_ref(), episode);
                (confidence * part, fields)
            }
            // 没有去问它有没有这一季，也按没有算，免得排到问过的前面。
            Some(number) => (confidence * NO_SEASON, title.episode(number, None, None)),
        });
    }
    sort(&mut scored);
    Ok(scored
        .into_iter()
        .map(|(confidence, fields)| {
            let confidence = (confidence * 100.0).round() / 100.0;
            json!({ "confidence": confidence, "fields": fields })
        })
        .collect())
}

/// 要搜的名字：标题，再是不一样的原名。没有字母和数字的不搜。
fn names(wanted: &Wanted) -> Vec<String> {
    let mut names = Vec::new();
    for name in [&wanted.query.title, &wanted.query.original_title] {
        let name = name.trim().chars().take(MAX_CHARS).collect::<String>();
        if name.chars().any(char::is_alphanumeric) && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

fn ranked(titles: Vec<Title>, wanted: &Wanted) -> Vec<(f64, Title)> {
    let mut found = titles
        .into_iter()
        .enumerate()
        .filter_map(|(at, title)| Some((confidence(&title, at == 0, wanted)?, title)))
        .filter(|(confidence, _)| *confidence >= MIN_CONFIDENCE)
        .collect::<Vec<_>>();
    sort(&mut found);
    found
}

/// 最像的在前，一样像的照原来的先后。
fn sort<T>(scored: &mut [(f64, T)]) {
    scored.sort_by(|left, right| right.0.total_cmp(&left.0));
}
