//! 把一个发布名拆成字幕组、标题、季、集数和标签。
//!
//! 认两种常见写法：`[字幕组] 标题 - 04 [1080p][简日双语]` 和全用括号的 `[字幕组][标题][04][1080p]`。

use crate::words::{self, Episode, Extra};

/// 一个名字里读到的东西，没有的留空。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Release {
    pub group: Option<String>,
    pub title: Option<String>,
    pub season: Option<u32>,
    pub episode: Option<Episode>,
    /// 集数单独写在方括号里，普通视频几乎不这样写。
    pub bracketed: bool,
    pub episode_title: Option<String>,
    pub extra: Option<Extra>,
    pub year: Option<u32>,
    pub languages: Vec<&'static str>,
    /// 有发布标签，和其中有没有番剧发布才写的。
    pub tagged: bool,
    pub strong: bool,
}

/// 名字的一段。
enum Part<'a> {
    /// 括号里的，和它是不是圆括号。
    Bracket(&'a str, bool),
    Text(&'a str),
}

/// 按括号拆开。圆括号里不是标签、年份或集数的，多半是标题的一部分，如「(TV)」，由调用方放回去。
fn parts(name: &str) -> Vec<Part<'_>> {
    const PAIRS: [(char, char); 4] = [('[', ']'), ('【', '】'), ('(', ')'), ('（', '）')];
    let mut parts = Vec::new();
    let mut rest = name;
    while let Some((at, open)) = rest.char_indices().find(|(at, c)| {
        PAIRS
            .iter()
            .any(|(open, close)| c == open && rest[at + c.len_utf8()..].contains(*close))
    }) {
        let close = PAIRS.iter().find(|(known, _)| *known == open).map(|p| p.1);
        let inside = &rest[at + open.len_utf8()..];
        let Some((end, close)) = close.and_then(|close| Some((inside.find(close)?, close))) else {
            break;
        };
        if !rest[..at].trim().is_empty() {
            parts.push(Part::Text(&rest[..at]));
        }
        parts.push(Part::Bracket(&inside[..end], matches!(open, '(' | '（')));
        rest = &inside[end + close.len_utf8()..];
    }
    if !rest.trim().is_empty() {
        parts.push(Part::Text(rest));
    }
    parts
}

/// 拆一个名字。`episodes` 为假时按文件夹读：里面的数字是标题，不是集数。
///
/// 算法：先给每个括号归类，认不出的留作字幕组或标题。最前面那个认不出的是字幕组；标题取括号外的文字，
/// 没有就取下一个认不出的括号。只剩一个认不出的括号、又没有别的标题时，它是标题，没有字幕组。
pub fn read(name: &str, episodes: bool) -> Release {
    let mut release = Release::default();
    let mut unknown: Vec<(usize, &str)> = Vec::new();
    let mut text = String::new();
    // 名字里写了「1080p」，单独的「[720]」就是集数，不是分辨率。
    let sized = words::has_resolution(name);
    // 上一个当成集数的括号。
    let mut numbered = None;
    for (index, part) in parts(name).into_iter().enumerate() {
        match part {
            Part::Bracket(inside, round) => {
                let squared = episodes && !round;
                // 字幕组的名字里带着标签词。
                if index == 0 && !round && words::tag(inside).is_some() {
                    if !words::is_leading_tag(inside) {
                        unknown.push((index, inside));
                        continue;
                    }
                }
                // 「[组][86][03]」：还没有标题又来一个数字，前一个就是标题。
                let number = squared && is_number(inside, sized);
                if let Some(earlier) = numbered.filter(|_| number) {
                    if text.trim().is_empty() && unknown.len() < 2 {
                        unknown.push(earlier);
                        release.episode = None;
                    }
                }
                if number {
                    numbered = Some((index, inside));
                }
                let numbers = episodes.then_some(Numbers { round, sized });
                if !release.classify(inside, numbers) {
                    if round {
                        text.push_str(&format!("({inside})"));
                    } else {
                        unknown.push((index, inside));
                    }
                }
            }
            // 「★10月新番★」夹在括号中间，不是标题。
            Part::Text(plain) if words::is_noise(plain) => {}
            Part::Text(plain) => {
                if release.episode.is_none() || text.is_empty() {
                    text.push_str(plain);
                }
            }
        }
    }
    let text = text.replace('_', " ");
    let title = release.read_text(&text, episodes);
    let mut unknown = unknown
        .into_iter()
        .map(|(index, inside)| (index, words::trim(inside)))
        .filter(|(_, inside)| !inside.is_empty() && !words::is_noise(inside));
    let first = unknown.next();
    let second = unknown.next().map(|(_, inside)| inside.to_string());
    let (group, title) = match (first, title.or(second)) {
        (Some((0, group)), Some(title)) => (Some(group.to_string()), Some(title)),
        (Some((_, _)), Some(title)) => (None, Some(title)),
        (Some((_, title)), None) => (None, Some(title.to_string())),
        (None, title) => (None, title),
    };
    release.group = group;
    if let Some(title) = title {
        let title = title.replace('_', " ");
        let (title, season) = words::split_season(&title);
        release.season = release.season.or(season);
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        release.title = (!title.is_empty()).then_some(title);
    }
    release
}

/// 在括号里找集数的条件。
#[derive(Clone, Copy)]
struct Numbers {
    /// 圆括号里光写数字的是重名的副本，如「标题 (1)」，只认写明是第几话的。
    round: bool,
    /// 名字里另外写了分辨率。
    sized: bool,
}

/// 括号里只有一个集数。
fn is_number(inside: &str, sized: bool) -> bool {
    (sized || !words::is_resolution(inside))
        && words::episode(inside, true).is_some_and(|(_, rest)| words::trim(rest).is_empty())
}

impl Release {
    /// 给一个括号归类，认不出时返回假。
    fn classify(&mut self, inside: &str, numbers: Option<Numbers>) -> bool {
        if let Some(numbers) = numbers.filter(|_| self.extra.is_none()) {
            if let Some((season, episode, "")) = words::season_episode(inside.trim()) {
                self.season = Some(season);
                self.episode = Some(episode);
                return true;
            }
            let marked =
                words::episode(inside, false).is_some_and(|(_, rest)| words::trim(rest).is_empty());
            let plain = !numbers.round && is_number(inside, numbers.sized);
            if (marked || plain) && self.episode.is_none() {
                self.episode = words::episode(inside, true).map(|(episode, _)| episode);
                self.bracketed = !numbers.round;
                return true;
            }
            if let Some(extra) = words::extra(inside) {
                self.extra = Some(extra);
                return true;
            }
        }
        if let Some(year) = words::year(inside) {
            self.year = Some(year);
            return true;
        }
        if words::is_resolution(inside) {
            self.tagged = true;
            return true;
        }
        if let Some(tag) = words::tag(inside) {
            self.tagged = true;
            self.strong |= tag.strong;
            for language in tag.languages {
                if !self.languages.contains(&language) {
                    self.languages.push(language);
                }
            }
            return true;
        }
        false
    }

    /// 从括号外的文字里取集数，前面的是标题，后面的是这一集的标题。
    fn read_text(&mut self, text: &str, episodes: bool) -> Option<String> {
        let some = |text: &str| {
            let text = words::trim(text);
            (!text.is_empty()).then(|| text.to_string())
        };
        if !episodes {
            return some(text);
        }
        let found = find_episode(text, self.episode.is_none());
        if let Some((at, season, episode, rest)) = found {
            self.season = season.or(self.season);
            self.episode = self.episode.or(Some(episode));
            // 「01-02」两集合成一个文件：按第一集排，标题写明是哪几集。
            let joined = rest
                .strip_prefix(['-', '~'])
                .filter(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
            self.episode_title = match joined {
                Some(last) => some(&format!("{:02}-{last}", episode.number)),
                None => some(rest),
            };
            return some(&text[..at]);
        }
        // 「标题 NCOP」「标题 - OVA2」：特典写在最后一个词。
        let title = words::trim(text);
        let at = title.rfind(' ').map_or(0, |at| at + 1);
        if let Some(extra) = words::extra(&title[at..]).filter(|_| self.extra.is_none()) {
            self.extra = Some(extra);
            return some(&title[..at]);
        }
        // 「[组] 标题 04 [1080p]」：最后一个词是两位数，又没有别的集数。
        let last = &title[at..];
        if self.episode.is_none() && self.tagged && at > 0 && last.len() == 2 {
            if let Some((episode, "")) = words::episode(last, true) {
                self.episode = Some(episode);
                return some(&title[..at]);
            }
        }
        some(title)
    }
}

/// 文字里的集数：从哪里开始、季、集数和后面的文字。`plain` 时也认「- 04」这样光写数字的。
fn find_episode(text: &str, plain: bool) -> Option<(usize, Option<u32>, Episode, &str)> {
    let starts = |at: usize| {
        text[..at]
            .chars()
            .next_back()
            .is_none_or(|before| !before.is_ascii_alphanumeric())
    };
    for (at, _) in text.char_indices().filter(|(at, _)| starts(*at)) {
        if let Some((season, episode, rest)) = words::season_episode(&text[at..]) {
            return Some((at, Some(season), episode, rest));
        }
        if let Some((episode, rest)) = words::episode(&text[at..], false) {
            return Some((at, None, episode, rest));
        }
    }
    if !plain {
        return None;
    }
    let dashes = text.char_indices().rev().filter(|(at, c)| {
        matches!(c, '-' | '–') && text[..*at].ends_with(|c: char| c.is_whitespace())
    });
    let mut after_dash: Vec<_> = dashes
        .filter_map(|(at, dash)| {
            let (episode, rest) = words::episode(&text[at + dash.len_utf8()..], true)?;
            Some((at, None, episode, rest))
        })
        .collect();
    // 从右往左数的。后面什么都没有的那个最像集数，如「Harbor - 3 Sisters - 05」；都有时取最左边的。
    let alone = after_dash
        .iter()
        .position(|found| words::trim(found.3).is_empty());
    let after_dash = match alone {
        Some(at) => Some(after_dash.swap_remove(at)),
        None => after_dash.pop(),
    };
    // 整个名字就是集数，如「04.mkv」「04 - 潮位表.mkv」。
    after_dash.or_else(|| {
        let (episode, rest) = words::episode(text, true)?;
        let whole = rest.trim().is_empty() || rest.trim_start().starts_with(['-', '–']);
        whole.then_some((0, None, episode, rest))
    })
}
