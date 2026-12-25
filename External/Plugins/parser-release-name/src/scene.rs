//! 影视的发布名怎么拆：`片名.English.Name.2019.1080p.BluRay.x264-GRP`、`Show.S01E02.Pilot.1080p`、
//! `片名 (2019)`、`剧名 第一季 第02集`。

use crate::words;

/// 说明了片源的标签。家里拍的视频不会写，只有它也算影视。
const SOURCES: &[&str] = &[
    "bluray", "blueray", "bdrip", "brrip", "bdremux", "remux", "webdl", "webrip", "hdtv",
    "hdtvrip", "pdtv", "dvdrip", "dvdscr", "hdrip", "hdcam", "camrip", "telesync", "tvrip",
];
/// 分辨率、编码和声音格式，什么视频都可能写。
const TECHNICAL: &[&str] = &[
    "uhd", "480p", "540p", "576p", "720p", "1080p", "1080i", "1440p", "2160p", "4320p", "4k", "8k",
    "x264", "h264", "x265", "h265", "hevc", "avc", "av1", "xvid", "divx", "10bit", "8bit", "hdr",
    "hdr10", "hdr10+", "dovi", "aac", "ac3", "eac3", "dd5", "ddp5", "ddp", "dts", "truehd",
    "atmos", "flac",
];
/// 重发和平台的记号，写在标签前面。都是大写，后面跟着标签才算，不然可能是标题里的词。
const REISSUES: &[&str] = &[
    "PROPER", "REPACK", "RERIP", "INTERNAL", "iNTERNAL", "NF", "AMZN", "DSNP", "HMAX", "ATVP",
    "HULU", "PCOK",
];
/// 中文发布写的标签，常常直接接在片名后面。
const CHINESE: &[&str] = &[
    "中英双字",
    "中英字幕",
    "中文字幕",
    "双语字幕",
    "国粤双语",
    "国英双语",
    "国语",
    "粤语",
    "双语",
    "双字",
    "中字",
    "简体",
    "繁体",
    "简中",
    "蓝光",
    "高清",
    "超清",
];
/// 样片、预告这些不是正片的词，写在名字最后。
const BONUS: &[&str] = &[
    "sample",
    "trailer",
    "teaser",
    "featurette",
    "预告",
    "预告片",
    "花絮",
    "样片",
];
/// 开头的括号里有这些词就是发布站点或小组，不是片名。
const SITES: &[&str] = &[
    "www", ".com", ".net", ".org", ".cc", "组", "組", "社", "字幕", "论坛", "电影", "影视", "影院",
    "资源",
];

/// 第几集，和它写得有多明白。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    pub season: Option<u32>,
    pub number: u32,
    /// 几集合成一个文件时的最后一集。
    pub last: Option<u32>,
    /// 只写了「E02」「EP02」「1x02」，别的视频也可能这样写。
    pub loose: bool,
}

/// 一个名字里读到的东西，没有的留空。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    pub title: Option<String>,
    pub original: Option<String>,
    pub year: Option<u32>,
    /// 年份单独写在括号里，如「片名 (2019)」。
    pub dated: bool,
    pub season: Option<u32>,
    pub mark: Option<Mark>,
    pub episode_title: Option<String>,
    pub sourced: bool,
    pub tagged: bool,
    /// 正片以外的内容。
    pub bonus: Option<String>,
    pub audio: Vec<&'static str>,
    pub subtitles: Vec<&'static str>,
}

/// 名字的一小段是什么。
#[derive(Debug, PartialEq)]
enum Piece {
    Word(String),
    Year(u32),
    DatedYear(u32),
    Season(u32),
    Episode(Mark),
    /// 「Season 2」「Episode 5」这样拼出来的，也可能是片名里的字。
    SpelledSeason(u32),
    SpelledEpisode(u32),
    Tag,
    /// 认不出的方括号：片名到此为止。
    Stop,
}

/// 拆一个名字。`film` 为真时可能是电影：没有放在分季文件夹里的文件；文件夹和分季放好的为假。
///
/// 算法：先按括号、空白和点号切成小段，逐段认出是集数、季、标签还是普通的字；再定年份：括号里的优先，
/// 否则取第一个集数或标签之前最靠后的那个，所以「2012.2009.1080p」是 2009 年的《2012》。
/// 年份、季、集数和标签里最先出现的那个以前是片名，集数和后面的标签之间是这一集的标题。
pub fn read(name: &str, film: bool) -> Scene {
    let (name, bonus) = split_bonus(name);
    let mut scene = Scene {
        bonus,
        ..Scene::default()
    };
    let (label, body) = leading_bracket(name);
    let mut pieces = settle_spelled(scene.pieces(&spaced(body)), film);
    if let Some(label) = label {
        // 「[电影天堂][1080p]片名」：前面括号里的标签也算数。
        scene.tags_in(label);
    }
    let first_mark = pieces
        .iter()
        .position(|piece| matches!(piece, Piece::Episode(_) | Piece::Season(_) | Piece::Tag));
    let dated = pieces
        .iter()
        .position(|piece| matches!(piece, Piece::DatedYear(_)));
    let plain = pieces[..first_mark.unwrap_or(pieces.len())]
        .iter()
        .rposition(|piece| matches!(piece, Piece::Year(_)))
        // 整个片名就是一个年份，如「1917」。
        .filter(|at| *at > 0);
    // 「S01E08.Low.Tide.2023.1080p」：片名里没有年份，集数后面、紧挨着标签的那个是。
    let marked = pieces
        .iter()
        .position(|piece| matches!(piece, Piece::Episode(_) | Piece::Season(_)));
    let after = marked.and_then(|from| {
        let tagged = pieces[from..]
            .windows(2)
            .position(|pair| matches!(pair, [Piece::Year(_), Piece::Tag]));
        tagged.map(|at| from + at)
    });
    let year_at = dated.or(plain).or(after);
    scene.dated = dated.is_some();
    for (at, piece) in pieces.iter_mut().enumerate() {
        match piece {
            Piece::Year(year) | Piece::DatedYear(year) if Some(at) == year_at => {
                scene.year = Some(*year);
            }
            // 其余的年份是片名或分集标题里的字。
            Piece::Year(year) => *piece = Piece::Word(year.to_string()),
            _ => {}
        }
    }
    let end = pieces
        .iter()
        .position(|piece| !matches!(piece, Piece::Word(_)))
        .unwrap_or(pieces.len());
    let words = |pieces: &[Piece]| -> Vec<String> {
        let words = pieces.iter().map_while(|piece| match piece {
            Piece::Word(word) => Some(word.clone()),
            _ => None,
        });
        words.collect()
    };
    scene.name(words(&pieces[..end]), label);
    for (at, piece) in pieces.iter().enumerate() {
        match piece {
            Piece::Season(season) => scene.season = scene.season.or(Some(*season)),
            Piece::Episode(mark) if scene.mark.is_none() => {
                scene.season = mark.season.or(scene.season);
                scene.mark = Some(*mark);
                let last = mark
                    .last
                    .map(|last| format!("{:02}-{last:02}", mark.number));
                scene.episode_title = tidy(&words(&pieces[at + 1..])).or(last);
            }
            _ => {}
        }
    }
    // 季也写明了，就不是随手写的「E02」。
    if pieces.iter().any(|piece| matches!(piece, Piece::Season(_))) {
        if let Some(mark) = &mut scene.mark {
            mark.loose = false;
        }
    }
    scene
}

/// 定下「Season 2」「Episode 5」是季和集，还是片名里的字。
///
/// 文件名里没有别的集数、后面又写了年份的是电影：「Open Season 2 (2008)」，
/// 「Harbor Episode 1 The Storm 1999」。文件夹「Harbor Season 2 (2020)」仍是第二季。
fn settle_spelled(pieces: Vec<Piece>, film: bool) -> Vec<Piece> {
    let marked = pieces
        .iter()
        .any(|piece| matches!(piece, Piece::Episode(_) | Piece::Season(_)));
    let both = pieces
        .iter()
        .any(|piece| matches!(piece, Piece::SpelledSeason(_)))
        && pieces
            .iter()
            .any(|piece| matches!(piece, Piece::SpelledEpisode(_)));
    let last_year = pieces
        .iter()
        .rposition(|piece| matches!(piece, Piece::Year(_) | Piece::DatedYear(_)));
    let mut settled = Vec::with_capacity(pieces.len());
    let film = |at: usize| film && !marked && !both && last_year.is_some_and(|year| year > at);
    for (at, piece) in pieces.into_iter().enumerate() {
        match piece {
            Piece::SpelledSeason(number) if film(at) => {
                settled.push(Piece::Word(format!("Season {number}")));
            }
            Piece::SpelledEpisode(number) if film(at) => {
                settled.push(Piece::Word(format!("Episode {number}")));
            }
            Piece::SpelledSeason(number) => settled.push(Piece::Season(number)),
            Piece::SpelledEpisode(number) => settled.push(Piece::Episode(Mark {
                season: None,
                number,
                last: None,
                loose: true,
            })),
            piece => settled.push(piece),
        }
    }
    settled
}

/// 分出名字最后的「trailer」「预告」，前面要还有别的字。
fn split_bonus(name: &str) -> (&str, Option<String>) {
    let at = name.rfind([' ', '.', '-', '_']).map_or(0, |at| at + 1);
    let (head, last) = name.split_at(at);
    let known = at > 1 && BONUS.contains(&last.to_lowercase().as_str());
    if known {
        (&head[..at - 1], Some(last.to_string()))
    } else {
        (name, None)
    }
}

/// 开头的方括号和后面的部分；括号后面没有别的字时不拆，它就是名字。
fn leading_bracket(name: &str) -> (Option<&str>, &str) {
    let name = name.trim();
    for (open, close) in [('[', ']'), ('【', '】')] {
        let Some((inside, rest)) = name
            .strip_prefix(open)
            .and_then(|rest| rest.split_once(close))
        else {
            continue;
        };
        if rest.chars().any(char::is_alphanumeric) {
            return (Some(inside.trim()), rest);
        }
    }
    (None, name)
}

/// 点号和下划线换成空格。
///
/// 整个名字用点号隔开时全换；有空格的名字里，点号后面跟空格的（`Mr. Robot`）和短小数（`2.0`）留着。
fn spaced(name: &str) -> String {
    let name = replace_ignoring_case(name, "h.264", "h264");
    let name = replace_ignoring_case(&name, "h.265", "h265");
    let name = replace_ignoring_case(&name, "web-dl", "webdl");
    let name = replace_ignoring_case(&name, "blu-ray", "bluray");
    let dotted = !name.contains(' ');
    let letters: Vec<char> = name.chars().collect();
    let mut text = String::with_capacity(name.len());
    for (at, letter) in letters.iter().enumerate() {
        let next = letters.get(at + 1);
        let digits_after = letters[at + 1..]
            .iter()
            .take_while(|letter| letter.is_ascii_digit())
            .count();
        let decimal = at > 0 && letters[at - 1].is_ascii_digit() && (1..=2).contains(&digits_after);
        match letter {
            '_' | '《' | '》' => text.push(' '),
            '.' if dotted => text.push(' '),
            '.' if next.is_some_and(|next| !next.is_whitespace()) && !decimal => text.push(' '),
            _ => text.push(*letter),
        }
    }
    split_chinese_marks(&text)
}

fn replace_ignoring_case(text: &str, from: &str, to: &str) -> String {
    // 只改 ASCII 的大小写，字节位置不变。
    match text.to_ascii_lowercase().find(from) {
        Some(at) => format!("{}{to}{}", &text[..at], &text[at + from.len()..]),
        None => text.to_string(),
    }
}

/// 「剧名第一季第02集标题」里的季和集前后加上空格。
fn split_chinese_marks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('第') {
        let after = &rest[at + '第'.len_utf8()..];
        let mark = after
            .char_indices()
            .take(5)
            .find(|(_, letter)| matches!(letter, '季' | '集' | '回'))
            .filter(|(end, _)| chinese_number(after[..*end].trim()).is_some());
        out.push_str(&rest[..at]);
        match mark {
            Some((end, unit)) => {
                let number = after[..end].trim();
                out.push_str(&format!(" 第{number}{unit} "));
                rest = &after[end + unit.len_utf8()..];
            }
            None => {
                out.push('第');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// 阿拉伯数字，或九十九以内的中文数字。
fn chinese_number(text: &str) -> Option<u32> {
    number(text, 4).or_else(|| words::chinese_number(text))
}

/// 最多 `most` 位的整数。
pub fn number(text: &str, most: usize) -> Option<u32> {
    let digits = (1..=most).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit());
    text.parse().ok().filter(|_| digits)
}

/// 不晚于明年的年份。「Blade Runner 2049」里的是片名。
fn year(text: &str) -> Option<u32> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(2100, |since| 1970 + since.as_secs() / 31_556_952);
    let found = number(text, 4).filter(|year| *year >= 1900)?;
    (u64::from(found) <= now + 1).then_some(found)
}

/// `S01E02`、`S01E01E02`、`S01E01-E02`、`1x02`、`EP02`、`E02`，和多出来的那一集。
fn episode_mark(word: &str) -> Option<Mark> {
    let upper = word.to_ascii_uppercase();
    let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
    // 集数后面只能是另一集、版本号，或者 `-小组`。
    let closed = |rest: &str| {
        rest.is_empty()
            || rest.starts_with('-')
            || rest
                .strip_prefix(['E', 'V'])
                .is_some_and(|rest| digits(rest) > 0)
    };
    // `E02`、`-E02`、`-02`：合在一起的最后一集。
    let last = |rest: &str, first: u32| {
        let more = rest.rsplit('E').next().unwrap_or_default();
        let more = more.strip_prefix('-').unwrap_or(more);
        number(more, 3).filter(|last| *last > first)
    };
    let episode = |text: &str| {
        let text = text.strip_prefix('E')?;
        let text = text.strip_prefix('P').unwrap_or(text);
        let count = digits(text);
        let found = number(&text[..count], 4)?;
        closed(&text[count..]).then(|| (found, last(&text[count..], found)))
    };
    if let Some(rest) = upper.strip_prefix('S') {
        let count = digits(rest);
        // 四位的季是按年份编的，如 `S2019E03`。
        if let Some(season) = number(&rest[..count], 4) {
            let (found, last) = episode(rest[count..].trim_start_matches(['-', ' ']))?;
            return Some(Mark {
                season: Some(season),
                number: found,
                last,
                loose: false,
            });
        }
    }
    if let Some((season, rest)) = upper.split_once('X') {
        let count = digits(rest);
        let pair = number(season, 2).zip(number(&rest[..count], 2).filter(|_| count == 2));
        // 画面比例也这样写。
        let ratio = matches!(pair, Some((9, 16) | (16, 10)));
        if let Some((season, number)) = pair.filter(|_| !ratio && closed(&rest[count..])) {
            return Some(Mark {
                season: Some(season),
                number,
                last: None,
                loose: true,
            });
        }
    }
    episode(&upper).map(|(number, last)| Mark {
        season: None,
        number,
        last,
        loose: true,
    })
}

/// 「S01」「第一季」。
fn season_mark(word: &str) -> Option<u32> {
    let chinese = word
        .strip_prefix('第')
        .and_then(|rest| chinese_number(rest.strip_suffix('季')?));
    chinese.or_else(|| {
        let rest = word.strip_prefix(['S', 's'])?;
        // 「S01-S05」整套的不算哪一季。
        number(rest, 2).filter(|_| rest.len() == 2)
    })
}

/// 去掉 `-小组`，换成小写。
fn head(word: &str) -> String {
    let lower = word.to_lowercase();
    lower.split('-').next().unwrap_or_default().to_string()
}

/// 重发和平台的记号，再往后是标签。
fn is_reissue(word: &str, rest: &[&str]) -> bool {
    let mut rest = rest.iter().skip_while(|next| REISSUES.contains(*next));
    let after = rest.next();
    REISSUES.contains(&word)
        && after.is_some_and(|next| {
            is_source(next, rest.next().copied()) || TECHNICAL.contains(&&*head(next))
        })
}

/// 说明片源的标签。单独的「web」是常用词，后面跟着编码才是。
fn is_source(word: &str, next: Option<&str>) -> bool {
    let codec = |next: &str| ["h264", "x264", "h265", "x265", "hevc"].contains(&&*head(next));
    let word = head(word);
    SOURCES.contains(&word.as_str()) || word == "web" && next.is_some_and(codec)
}

/// 去掉两头的空白和连接符，拼成一句。
fn tidy(words: &[String]) -> Option<String> {
    let text = words.join(" ");
    let text = words::trim(&text);
    (!text.is_empty()).then(|| text.to_string())
}

fn is_chinese(letter: char) -> bool {
    matches!(letter, '\u{3400}'..='\u{9fff}' | '\u{3040}'..='\u{30ff}')
}

impl Scene {
    /// 切成小段。
    fn pieces(&mut self, text: &str) -> Vec<Piece> {
        let mut pieces = Vec::new();
        let mut rest = text;
        while let Some(at) = rest.find(['[', '【', '(', '（', '{']) {
            let open = rest[at..].chars().next().unwrap_or('[');
            let close = match open {
                '[' => ']',
                '【' => '】',
                '(' => ')',
                '（' => '）',
                _ => '}',
            };
            let after = &rest[at + open.len_utf8()..];
            let Some((inside, next)) = after.split_once(close) else {
                break;
            };
            self.words(&rest[..at], &mut pieces);
            self.bracket(inside.trim(), matches!(open, '(' | '（'), &mut pieces);
            rest = next;
        }
        self.words(rest, &mut pieces);
        pieces
    }

    /// 一个括号。圆括号里认不出的是片名的一部分，如「(导演剪辑版)」。
    fn bracket(&mut self, inside: &str, round: bool, pieces: &mut Vec<Piece>) {
        if let Some(year) = year(inside) {
            pieces.push(Piece::DatedYear(year));
            return;
        }
        let mut found = Vec::new();
        self.words(inside, &mut found);
        let known = found
            .iter()
            .any(|piece| !matches!(piece, Piece::Word(_) | Piece::Year(_)));
        if known {
            // 标签括号里剩下的字不是片名。
            found.retain(|piece| !matches!(piece, Piece::Word(_)));
            pieces.append(&mut found);
        } else if round && !inside.is_empty() {
            pieces.push(Piece::Word(format!("({inside})")));
        } else {
            pieces.push(Piece::Stop);
        }
    }

    /// 括号外的一段文字。
    fn words(&mut self, text: &str, pieces: &mut Vec<Piece>) {
        let all: Vec<&str> = text.split_whitespace().collect();
        let mut at = 0;
        while at < all.len() {
            let (word, next) = (all[at], all.get(at + 1).copied());
            at += 1;
            let lower = word.to_lowercase();
            // 「Season 2」「Episode 5」「S01 E02」占两段。
            let numbered = next.and_then(|next| number(next, 3));
            let joined = next.and_then(|next| {
                let season = season_mark(word)?;
                let mark = episode_mark(next).filter(|mark| mark.season.is_none())?;
                Some(Mark {
                    season: Some(season),
                    loose: false,
                    ..mark
                })
            });
            if let Some(mark) = joined {
                pieces.push(Piece::Episode(mark));
                at += 1;
            } else if let Some(number) = numbered.filter(|_| lower == "season") {
                pieces.push(Piece::SpelledSeason(number));
                at += 1;
            } else if let Some(number) = numbered.filter(|_| lower == "episode") {
                pieces.push(Piece::SpelledEpisode(number));
                at += 1;
            } else if let Some(mark) = episode_mark(word).or_else(|| {
                let inside = word.strip_prefix('第')?.strip_suffix(['集', '回'])?;
                Some(Mark {
                    season: None,
                    number: chinese_number(inside)?,
                    last: None,
                    loose: false,
                })
            }) {
                pieces.push(Piece::Episode(mark));
            } else if let Some(season) = season_mark(word) {
                pieces.push(Piece::Season(season));
            } else if self.tag(word, next) || is_reissue(word, &all[at..]) {
                pieces.push(Piece::Tag);
            } else if let Some(before) = self.chinese_tags(word) {
                if !before.is_empty() {
                    pieces.push(Piece::Word(before.to_string()));
                }
                pieces.push(Piece::Tag);
            } else if let Some(year) = year(word) {
                pieces.push(Piece::Year(year));
            } else {
                pieces.push(Piece::Word(word.to_string()));
            }
        }
    }

    /// 是不是标签。`x264-GRP` 后面跟着小组名。
    fn tag(&mut self, word: &str, next: Option<&str>) -> bool {
        let source = is_source(word, next);
        let technical = TECHNICAL.contains(&&*head(word));
        self.sourced |= source;
        self.tagged |= source || technical;
        source || technical
    }

    /// 接在词尾的中文标签，交回前面剩下的。「某片BD国语中字」剩「某片」。
    fn chinese_tags<'a>(&mut self, word: &'a str) -> Option<&'a str> {
        let mut left = word;
        while let Some(tag) = CHINESE.iter().find(|tag| left.ends_with(**tag)) {
            left = left[..left.len() - tag.len()].trim_end_matches(['&', '+', '-', '/']);
        }
        if left.len() == word.len() {
            return None;
        }
        let tags = &word[left.len()..];
        // 「高清」「双语」「国语」谁都会写，写了中字或两种配音的才像影视。
        self.sourced |= ["中字", "双字", "中文字幕", "中英字幕", "国粤", "国英"]
            .iter()
            .any(|word| tags.contains(word));
        self.tagged = true;
        let mut say = |words: &[&str], code: &'static str, subtitle: bool| {
            let list = if subtitle {
                &mut self.subtitles
            } else {
                &mut self.audio
            };
            if words.iter().any(|word| tags.contains(word)) && !list.contains(&code) {
                list.push(code);
            }
        };
        say(&["国语", "国粤", "国英"], "zh", false);
        say(&["粤语", "国粤"], "yue", false);
        say(&["国英"], "en", false);
        say(&["中字", "中英双字", "中文字幕", "中英字幕"], "zh", true);
        say(&["简体", "简中"], "zh-Hans", true);
        say(&["繁体"], "zh-Hant", true);
        say(&["中英双字", "中英字幕"], "en", true);
        for size in ["1080p", "720p", "BD", "HD"] {
            if let Some(before) = left.strip_suffix(size) {
                self.sourced |= size == "BD";
                left = before;
            }
        }
        Some(left)
    }

    fn tags_in(&mut self, label: &str) {
        self.words(&spaced(label), &mut Vec::new());
    }

    /// 从片名那几个字里分出中文名和原名。
    fn name(&mut self, words: Vec<String>, label: Option<&str>) {
        let words = initials(words);
        let chinese = |word: &String| word.chars().any(is_chinese);
        // 中文名后面紧跟的数字还是中文名：「流浪地球 2 The Wandering Earth II」。
        let short = |word: &String| number(word, 2).is_some();
        let latin = words
            .iter()
            .position(|word| !chinese(word) && !short(word))
            .unwrap_or(words.len());
        let (front, back) = words.split_at(latin);
        let letters = |words: &[String]| {
            let all = words.iter().flat_map(|word| word.chars());
            all.filter(char::is_ascii_alphabetic).count()
        };
        // 太短的是片名的一部分，如「某片 SAC」。
        let foreign = !back.iter().any(chinese) && letters(back) >= 4;
        if front.iter().any(chinese) && foreign {
            self.title = tidy(front);
            self.original = tidy(back);
            return;
        }
        // 「[盗梦空间]Inception.2010」：中文名写在前面的括号里。
        let label = label.filter(|label| {
            let lower = label.to_lowercase();
            label.chars().any(is_chinese) && !SITES.iter().any(|site| lower.contains(site))
        });
        if let Some(label) = label.filter(|_| foreign && !words.iter().any(chinese)) {
            self.title = Some(label.to_string());
            self.original = tidy(&words);
            return;
        }
        self.title = tidy(&words);
    }
}

/// 点号换成空格以后，`S.W.A.T` 这样连着三个以上的单个字母还原成缩写。
fn initials(words: Vec<String>) -> Vec<String> {
    let single = |word: &String| word.len() == 1 && word.as_bytes()[0].is_ascii_uppercase();
    let mut out = Vec::with_capacity(words.len());
    let mut rest = words.as_slice();
    while !rest.is_empty() {
        let run = rest.iter().take_while(|word| single(word)).count();
        let take = run.max(1);
        if run >= 3 {
            out.push(rest[..run].join("."));
        } else {
            out.extend_from_slice(&rest[..take]);
        }
        rest = &rest[take..];
    }
    out
}
