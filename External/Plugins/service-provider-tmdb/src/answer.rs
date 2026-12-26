//! TMDB 应答的样子，和变成候选字段。

use momobako_mutsuki_plugin_sdk::candidates::{put_number, put_text};
use serde::Deserialize;
use serde_json::{Map, Value};

/// 海报的地址前缀：宽 780，够当封面。
const POSTER: &str = "https://image.tmdb.org/t/p/w780";
const SITE: &str = "https://www.themoviedb.org";

#[derive(Debug, Deserialize)]
pub(crate) struct Page {
    pub results: Vec<Title>,
}

/// 搜到的一部电影或剧。两种的字段名不一样，值的意思相同。
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Title {
    pub id: u64,
    #[serde(alias = "title")]
    pub name: String,
    #[serde(default, alias = "original_title")]
    pub original_name: Option<String>,
    /// 电影的上映日期，或者剧第一次播出的日期。没有时是空字串或者不写。
    #[serde(default, alias = "release_date")]
    pub first_air_date: Option<String>,
    #[serde(default)]
    pub poster_path: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Season {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub air_date: Option<String>,
    #[serde(default)]
    pub poster_path: Option<String>,
    #[serde(default)]
    pub episodes: Vec<Episode>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Episode {
    pub episode_number: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub air_date: Option<String>,
}

impl Title {
    pub(crate) fn year(&self) -> Option<i64> {
        year(self.first_air_date.as_deref())
    }

    /// 两种都有的：片名、原名、日期和海报。
    fn common(&self) -> Map<String, Value> {
        let mut fields = Map::new();
        put_text(&mut fields, "title", &self.name);
        let original = self.original_name.as_deref().unwrap_or_default();
        put_text(&mut fields, "originalTitle", original);
        put_dates(&mut fields, self.first_air_date.as_deref());
        put_poster(&mut fields, self.poster_path.as_deref());
        fields
    }

    pub(crate) fn movie(&self) -> Map<String, Value> {
        let mut fields = self.common();
        put_text(
            &mut fields,
            "sourceUrl",
            &format!("{SITE}/movie/{}", self.id),
        );
        fields
    }

    /// 剧的一集。`season` 是空的时候 TMDB 上没有这一季，只有整部剧的信息。
    pub(crate) fn episode(
        &self,
        number: i64,
        season: Option<&Season>,
        episode: Option<&Episode>,
    ) -> Map<String, Value> {
        let mut fields = self.common();
        let mut page = format!("{SITE}/tv/{}", self.id);
        if let Some(season) = season {
            page.push_str(&format!("/season/{number}"));
            put_number(&mut fields, "seasonNumber", u64::try_from(number).ok());
            // 「第 2 季」这样的没有多说什么，不拿来换掉已经有的。
            let name = season.name.as_deref().unwrap_or_default();
            if !only_a_number(name) {
                put_text(&mut fields, "seasonTitle", name);
            }
            put_dates(&mut fields, season.air_date.as_deref());
            put_poster(&mut fields, season.poster_path.as_deref());
        }
        if let Some(episode) = episode {
            page.push_str(&format!("/episode/{}", episode.episode_number));
            // 没有译名的一集会写成「第 3 集」。
            let name = episode.name.as_deref().unwrap_or_default();
            if !only_a_number(name) {
                put_text(&mut fields, "episodeTitle", name);
            }
            put_date(&mut fields, episode.air_date.as_deref());
        }
        put_text(&mut fields, "sourceUrl", &page);
        fields
    }
}

fn year(date: Option<&str>) -> Option<i64> {
    let year = date?.get(..4)?.parse().ok()?;
    (year > 0).then_some(year)
}

/// 日期和年份一起换。没有日期时留着原来的。
fn put_dates(fields: &mut Map<String, Value>, date: Option<&str>) {
    if let Some(year) = year(date) {
        put_number(fields, "year", u64::try_from(year).ok());
        put_date(fields, date);
    }
}

fn put_date(fields: &mut Map<String, Value>, date: Option<&str>) {
    put_text(fields, "releaseDate", date.unwrap_or_default());
}

fn put_poster(fields: &mut Map<String, Value>, path: Option<&str>) {
    if let Some(path) = path.filter(|path| path.starts_with('/')) {
        put_text(fields, "cover", &format!("{POSTER}{path}"));
    }
}

/// 名字是不是只写了第几季、第几集：「第 2 季」「Season 2」「第 3 集」「Episode 3」。
fn only_a_number(name: &str) -> bool {
    let name = name.trim().to_lowercase();
    let rest = ["第", "season", "episode"]
        .iter()
        .find_map(|word| name.strip_prefix(word));
    let rest = rest.map(|rest| rest.trim_end_matches(['季', '集', '话', '話']).trim());
    rest.is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_numbers_are_not_names() {
        for name in ["第 2 季", "Season 2", "第3集", "Episode 12", "第 4 話"] {
            assert!(only_a_number(name), "{name}");
        }
        for name in ["", "特别篇", "第二季：归港", "Season", "24", "第 3 码头"] {
            assert!(!only_a_number(name), "{name}");
        }
    }
}
