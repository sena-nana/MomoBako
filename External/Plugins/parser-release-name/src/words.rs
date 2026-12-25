//! 名字里的一小段是什么：集数、季、特典、年份、发布标签和字幕语言。

/// 一段发布标签（`1080p`、`BDRip`、`简日双语`）说明了什么。
#[derive(Debug, Default, PartialEq)]
pub struct Tag {
    /// 只有番剧发布常写的标签：片源、位深、字幕。分辨率和常见编码谁都会写，不算。
    pub strong: bool,
    pub languages: Vec<&'static str>,
}

/// 集数，和它是不是写成「第几话」。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Episode {
    pub number: f64,
    pub talk: bool,
}

/// 正片以外的内容。
#[derive(Clone, Debug, PartialEq)]
pub struct Extra {
    /// 归到哪一季名下，和正片分开，集数才不会撞。
    pub season: &'static str,
    pub number: Option<f64>,
    /// 写进分集标题的原文。单独成集的（SP、OVA）没有。
    pub label: Option<String>,
}

/// 哪里来的视频都可能写的：分辨率、编码、片源和字幕格式。
const WEAK: &[&str] = &[
    "480p",
    "540p",
    "576p",
    "720p",
    "1080p",
    "1080i",
    "1440p",
    "2160p",
    "4k",
    "x264",
    "h264",
    "avc",
    "hevc",
    "h265",
    "x265",
    "aac",
    "ac3",
    "flac",
    "mp4",
    "mkv",
    "avi",
    "1280x720",
    "1920x1080",
    "3840x2160",
    "bd",
    "bluray",
    "bdmv",
    "bdremux",
    "web",
    "webdl",
    "webrip",
    "cr",
    "sub",
    "subs",
    "ass",
    "srt",
    "pgs",
    "jp",
    "jpn",
];
/// 基本只有番剧发布才写的。
const STRONG: &[&str] = &[
    "10bit",
    "8bit",
    "hi10p",
    "ma10p",
    "ma444",
    "bdrip",
    "dvdrip",
    "tvrip",
    "baha",
    "bahamut",
    "bilibili",
    "crunchyroll",
    "multisub",
    "srtx2",
    "assx2",
];
/// 字幕语言的写法。一个标签可以写几种，如 `GB_JP`、`CHS&JPN`。
const LANGUAGES: &[(&str, &[&str])] = &[
    ("chs", &["zh-Hans"]),
    ("gb", &["zh-Hans"]),
    ("sc", &["zh-Hans"]),
    ("cht", &["zh-Hant"]),
    ("big5", &["zh-Hant"]),
    ("tc", &["zh-Hant"]),
    ("jp", &["ja"]),
    ("jpn", &["ja"]),
    ("jpsc", &["zh-Hans", "ja"]),
    ("jptc", &["zh-Hant", "ja"]),
    ("scjp", &["zh-Hans", "ja"]),
    ("tcjp", &["zh-Hant", "ja"]),
];
/// 中文标签里的词。只写「字幕」不算，字幕组的名字里都有。
const CHINESE: &[(&str, &[&str])] = &[
    ("简繁日", &["zh-Hans", "zh-Hant", "ja"]),
    ("简日", &["zh-Hans", "ja"]),
    ("繁日", &["zh-Hant", "ja"]),
    ("简繁", &["zh-Hans", "zh-Hant"]),
    ("简体", &["zh-Hans"]),
    ("簡體", &["zh-Hans"]),
    ("繁体", &["zh-Hant"]),
    ("繁體", &["zh-Hant"]),
    ("简中", &["zh-Hans"]),
    ("繁中", &["zh-Hant"]),
    ("内嵌", &[]),
    ("內嵌", &[]),
    ("内封", &[]),
    ("內封", &[]),
    ("外挂", &[]),
    ("双语", &[]),
    ("雙語", &[]),
];
/// 单独成集、按编号排的。
const NUMBERED: &[&str] = &["sp", "ova", "oad", "ona"];
/// 其余特典，不编进集数。
const BONUS: &[&str] = &[
    "ncop", "nced", "pv", "cm", "menu", "trailer", "teaser", "preview",
];

/// 发布标签；不是标签时为空。纯十六进制的校验码也算标签。
pub fn tag(text: &str) -> Option<Tag> {
    let lower = text.trim().to_lowercase();
    if lower.len() == 8 && lower.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Some(Tag::default());
    }
    let mut found = None::<Tag>;
    for word in lower
        .replace("web-dl", "webdl")
        .replace("10-bit", "10bit")
        .replace("multi-sub", "multisub")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
    {
        let languages = LANGUAGES
            .iter()
            .find(|(name, _)| *name == word)
            .map(|(_, languages)| *languages);
        if languages.is_some() || STRONG.contains(&word) {
            let tag = found.get_or_insert_default();
            tag.strong |= !WEAK.contains(&word);
            tag.languages.extend(languages.unwrap_or_default());
        } else if WEAK.contains(&word) {
            found.get_or_insert_default();
        }
    }
    if let Some((_, languages)) = CHINESE.iter().find(|(word, _)| lower.contains(word)) {
        let tag = found.get_or_insert_default();
        tag.strong = true;
        tag.languages.extend(*languages);
    }
    found
}

/// 开头那个括号是不是标签。字幕组的名字里也会有标签词，如 `Sakurato.Sub`、「简体字幕组」，全是标签词才算。
pub fn is_leading_tag(text: &str) -> bool {
    !text.contains(['组', '組', '社'])
        && text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .all(|word| tag(word).is_some())
}

/// 标题以外、也不是字幕组的分类词，例如「★10月新番★」。
pub fn is_noise(text: &str) -> bool {
    let label = ["新番", "国漫", "连载", "合集", "全集"]
        .iter()
        .any(|word| text.contains(word));
    let finished = ["end", "fin", "完", "完结"].contains(&text.trim().to_lowercase().as_str());
    (label && text.chars().count() <= 8) || finished || range(text)
}

/// 「01-12」这样一整季的范围。
fn range(text: &str) -> bool {
    let digits = |part: &str| {
        let part = part.trim();
        (1..=3).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_digit())
    };
    let text = text.split_whitespace().next().unwrap_or_default();
    text.split_once(['-', '~'])
        .is_some_and(|(from, to)| digits(from) && digits(to))
}

/// 归类用的文件夹，名字不会是片名。
pub fn is_shelf(folder: &str) -> bool {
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
        "电影",
        "movie",
        "movies",
        "film",
        "films",
        "影视",
        "剧集",
        "电视剧",
        "连续剧",
        "tv",
        "tv shows",
        "tvshows",
        "tv series",
        "series",
        "shows",
        "美剧",
        "英剧",
        "日剧",
        "韩剧",
        "国产剧",
        "港剧",
        "台剧",
        "纪录片",
        "综艺",
        "documentary",
        "documentaries",
        "课程",
    ];
    SHELVES.contains(&folder.trim().to_lowercase().as_str())
}

/// 四位年份。
pub fn year(text: &str) -> Option<u32> {
    let text = text.trim();
    let digits = text.len() == 4 && text.bytes().all(|byte| byte.is_ascii_digit());
    let year = text.parse().ok().filter(|_| digits)?;
    (1950..2100).contains(&year).then_some(year)
}

/// 开头的「12」「12.5」，和后面剩下的。
fn leading_number(text: &str) -> Option<(f64, &str)> {
    let whole = text.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=4).contains(&whole) {
        return None;
    }
    let half = usize::from(text[whole..].starts_with(".5")) * 2;
    let (number, rest) = text.split_at(whole + half);
    Some((number.parse().ok()?, rest))
}

/// 集数后面允许跟着的版本和完结标记，去掉以后剩下的。
fn after_number(rest: &str) -> &str {
    let rest = match rest.strip_prefix(['v', 'V']) {
        Some(version) if version.starts_with(|c: char| c.is_ascii_digit()) => {
            version.trim_start_matches(|c: char| c.is_ascii_digit())
        }
        _ => rest,
    };
    let trimmed = rest.trim_start_matches([' ', '_']);
    for word in ["END", "End", "end", "FIN", "Fin", "完"] {
        if let Some(rest) = trimmed.strip_prefix(word) {
            if !rest.starts_with(|c: char| c.is_ascii_alphanumeric()) {
                return rest;
            }
        }
    }
    rest
}

/// 从一段文字的开头读集数，交回剩下的。`plain` 时允许光写数字，年份和「0501」这样的日期除外。
///
/// 认「第04话」「EP04」「E04」「#04」「04v2」「04 END」「12.5」。数字后面要断开，`1080p`、`3D` 不算。
pub fn episode(text: &str, plain: bool) -> Option<(Episode, &str)> {
    let text = text.trim_start();
    if let Some(rest) = text.strip_prefix('第') {
        let (number, rest) = leading_number(rest.trim_start())?;
        let rest = rest.trim_start();
        let unit = rest.chars().next()?;
        let talk = matches!(unit, '话' | '話');
        return (talk || matches!(unit, '集' | '回')).then(|| {
            let rest = after_number(&rest[unit.len_utf8()..]);
            (Episode { number, talk }, rest)
        });
    }
    let marked = ["EP", "Ep", "ep", "E", "#"].iter().find_map(|prefix| {
        let rest = text.strip_prefix(prefix)?;
        rest.trim_start_matches('.')
            .starts_with(|c: char| c.is_ascii_digit())
            .then(|| rest.trim_start_matches('.'))
    });
    let digits = match marked {
        Some(rest) => rest,
        None if plain => text,
        None => return None,
    };
    let (number, rest) = leading_number(digits)?;
    let whole = digits.bytes().take_while(u8::is_ascii_digit).count();
    let date = whole == 4 && digits.starts_with('0');
    if marked.is_none() && (date || year(&digits[..whole]).is_some()) {
        return None;
    }
    let rest = after_number(rest);
    let broken = !rest.starts_with(|c: char| c.is_alphanumeric() || c == '.');
    broken.then_some((
        Episode {
            number,
            talk: false,
        },
        rest,
    ))
}

/// 光写数字的分辨率，写在括号里时不当集数。
pub fn is_resolution(text: &str) -> bool {
    ["480", "720", "1080", "1440", "2160"].contains(&text.trim())
}

/// 写了「1080p」这样的分辨率。
pub fn has_resolution(name: &str) -> bool {
    let lower = name.to_lowercase();
    ["480p", "720p", "1080p", "1440p", "2160p"]
        .iter()
        .any(|size| lower.contains(size))
}

/// 从一段文字的开头读「S02E04」，交回季、集数和剩下的。
pub fn season_episode(text: &str) -> Option<(u32, Episode, &str)> {
    let rest = text.strip_prefix(['S', 's'])?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=2).contains(&digits) {
        return None;
    }
    let season = rest[..digits].parse().ok()?;
    let rest = rest[digits..].trim_start_matches([' ', '.', '_']);
    if !rest.starts_with(['E', 'e']) {
        return None;
    }
    let (episode, rest) = episode(&rest[1..], true)?;
    Some((season, episode, rest))
}

/// 特典。整段只有它和编号才算，如 `NCOP`、`SP01`、`Menu 2`。
pub fn extra(text: &str) -> Option<Extra> {
    let text = text.trim();
    let split = text
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(text.len());
    let (word, rest) = text.split_at(split);
    let word = word.to_lowercase();
    let number = rest.trim_start_matches([' ', '_', '-']);
    let tidy = number.is_empty()
        || (number.len() <= 3
            && number
                .trim_end_matches(|c: char| c.is_ascii_alphabetic())
                .bytes()
                .all(|byte| byte.is_ascii_digit()));
    if !tidy {
        return None;
    }
    if let Some(name) = NUMBERED.iter().find(|name| **name == word) {
        let season = match *name {
            "sp" => "SP",
            "ova" => "OVA",
            "oad" => "OAD",
            _ => "ONA",
        };
        return Some(Extra {
            season,
            number: number.parse().ok(),
            label: None,
        });
    }
    BONUS.contains(&word.as_str()).then(|| Extra {
        season: BONUS_SEASON,
        number: None,
        label: Some(text.to_string()),
    })
}

/// 只有番剧才有的特典：没有字幕的片头片尾和光盘菜单。预告、广告什么视频都有。
pub fn is_anime_only(label: &str) -> bool {
    let label = label.to_lowercase();
    ["ncop", "nced", "menu"]
        .iter()
        .any(|word| label.starts_with(word))
}

/// 特典归到的季名。
pub const BONUS_SEASON: &str = "特典";

/// 放特典的文件夹。
pub fn is_extras_folder(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    [
        "sps",
        "sp",
        "extra",
        "extras",
        "menus",
        "ncop&nced",
        "特典",
        "映像特典",
    ]
    .contains(&lower.as_str())
}

/// 从标题末尾拆出季：「第二季」「第2期」「Season 2」「2nd Season」「S2」。
pub fn split_season(title: &str) -> (&str, Option<u32>) {
    let title = title.trim();
    if let Some(at) = title.rfind('第') {
        let rest = &title[at + '第'.len_utf8()..];
        if let Some(number) = rest.strip_suffix(['季', '期']) {
            if let Some(number) = season_number(number.trim()) {
                return (trim(&title[..at]), Some(number));
            }
        }
    }
    let lower = title.to_ascii_lowercase();
    if let Some(at) = lower.rfind("season") {
        let (before, after) = (lower[..at].trim_end(), lower[at + 6..].trim());
        if after.is_empty() {
            // 「2nd Season」
            let word = before.rsplit(' ').next().unwrap_or_default();
            let digits = word.trim_end_matches(|c: char| c.is_ascii_alphabetic());
            if digits.len() < word.len() {
                if let Some(number) = season_number(digits) {
                    return (trim(&title[..before.len() - word.len()]), Some(number));
                }
            }
        } else if let Some(number) = season_number(after) {
            return (trim(&title[..at]), Some(number));
        }
    }
    let word = title.rsplit(' ').next().unwrap_or_default();
    if let Some(number) = word.strip_prefix(['S', 's']).and_then(season_number) {
        return (trim(&title[..title.len() - word.len()]), Some(number));
    }
    (title, None)
}

/// 一到三十的季号，阿拉伯数字或中文数字。
fn season_number(text: &str) -> Option<u32> {
    let digits = text.len() <= 2 && text.bytes().all(|byte| byte.is_ascii_digit());
    let number = if digits {
        text.parse().ok()?
    } else {
        chinese_number(text)?
    };
    (1..=30).contains(&number).then_some(number)
}

/// 一到九十九的中文数字：「八」「十二」「二十」「二十三」。
pub fn chinese_number(text: &str) -> Option<u32> {
    let one = |text: &str| {
        let mut letters = text.chars();
        let letter = letters.next().filter(|_| letters.next().is_none())?;
        let at = "一二三四五六七八九"
            .chars()
            .position(|digit| digit == letter)?;
        Some(at as u32 + 1)
    };
    let Some((tens, low)) = text.split_once('十') else {
        return one(text);
    };
    let tens = if tens.is_empty() { 1 } else { one(tens)? };
    let low = if low.is_empty() { 0 } else { one(low)? };
    Some(tens * 10 + low)
}

/// 季的统一写法，十以内用中文数字，这样「S2」和「第二季」是同一季。
pub fn season_title(number: u32) -> String {
    let digits: Vec<char> = "一二三四五六七八九十".chars().collect();
    match digits.get(number.wrapping_sub(1) as usize) {
        Some(digit) => format!("第{digit}季"),
        None => format!("第 {number} 季"),
    }
}

/// 去掉两头的空白和连接符。
pub fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || "-–—_~～.★".contains(c))
}
