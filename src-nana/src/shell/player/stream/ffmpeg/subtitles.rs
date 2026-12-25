//! 有哪些字幕、显示哪一条，和把它变成滤镜能读的文件。
//!
//! 内封的文字字幕和字体先从视频里取出来：直接让滤镜读视频，每次跳转它都要把整个文件重读一遍。
//! 取一次也要读完整个文件，大文件要几秒，所以在旁边跑，好了再换上（`ffmpeg.rs`）。

use std::fs;
use std::path::{Path, PathBuf};

use encoding_rs::{BIG5, Encoding, GBK};

use crate::backend::services::media_probe::MediaProbe;

use super::process::{Process, Workspace};

/// 能当同名字幕的文件。
const FILES: &[&str] = &["ass", "ssa", "srt", "vtt"];
/// 字幕文件最大这么多，再大不是字幕。
const MAX_FILE: u64 = 32 * 1024 * 1024;
/// ffmpeg 能换成 ASS 的文字字幕。
const TEXT: &[&str] = &["ass", "ssa", "subrip", "srt", "webvtt", "mov_text", "text"];
/// 图形字幕，原样叠在画面上。
const PICTURES: &[&str] = &["hdmv_pgs_subtitle", "dvd_subtitle", "dvb_subtitle"];

/// 要画的字幕。
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Burn {
    /// 临时文件夹里的字幕文件，和有没有附带的字体。
    Text { file: String, fonts: bool },
    /// 视频里的第几条图形字幕。
    Picture(usize),
}

/// 字幕在哪里。
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Place {
    Text(usize),
    Picture(usize),
    File(PathBuf),
}

/// 一条能显示的字幕。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Subtitle {
    pub place: Place,
    /// 视频里写的语言代码，旁边的文件没有。
    pub language: String,
    /// 轨道名，或者文件名里视频名之后的部分。
    pub words: String,
    default: bool,
    pub forced: bool,
}

/// 字幕是哪种中文。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Chinese {
    Simplified,
    Traditional,
    /// 写了中文，没说简繁。
    Unsaid,
}

/// 列出视频里的和旁边同名的字幕。
pub(super) fn list(path: &Path, probe: &MediaProbe) -> Vec<Subtitle> {
    let inside = probe.subtitles.iter().filter_map(|track| {
        let codec = track.codec.as_str();
        let place = if TEXT.contains(&codec) {
            Place::Text(track.index)
        } else if PICTURES.contains(&codec) {
            Place::Picture(track.index)
        } else {
            return None;
        };
        Some(Subtitle {
            place,
            language: track.language.clone(),
            words: track.title.clone(),
            default: track.default,
            forced: track.forced,
        })
    });
    inside.chain(beside(path)).collect()
}

/// 视频旁边的字幕：`某番 01.ass`、`某番 01.sc.ass`。
fn beside(path: &Path) -> Vec<Subtitle> {
    let (Some(folder), Some(stem)) = (
        path.parent(),
        path.file_stem().and_then(|name| name.to_str()),
    ) else {
        return Vec::new();
    };
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => {
            eprintln!("Nana 找不了 {} 旁边的字幕：{error}", path.display());
            return Vec::new();
        }
    };
    let mut found: Vec<Subtitle> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let rest = name.to_str()?.strip_prefix(stem)?;
            let (words, extension) = rest
                .strip_prefix('.')
                .and_then(|rest| rest.rsplit_once('.').or(Some(("", rest))))?;
            let known = FILES.contains(&extension.to_lowercase().as_str());
            known.then(|| Subtitle {
                place: Place::File(entry.path()),
                language: String::new(),
                words: words.to_string(),
                default: false,
                forced: false,
            })
        })
        .collect();
    // 读目录的次序各系统不同。
    found.sort_by(|left, right| left.words.cmp(&right.words));
    found
}

/// 从语言代码和轨道名认中文。
///
/// 名字里没有歧义的写法最可信：MKV 没写语言时 ffmpeg 按规范报成英语，这时只有名字说得清。`GB`、`SC` 这种
/// 两个字母的可能是别的意思，如「English (GB)」，语言代码写明是别的语言时不算。
pub(super) fn chinese(language: &str, words: &str) -> Option<Chinese> {
    let (language, words) = (language.to_lowercase(), words.to_lowercase());
    let all = format!("{language} {words}");
    let tokens: Vec<&str> = all
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect();
    let has = |names: &[&str]| tokens.iter().any(|token| names.contains(token));
    let says = |marks: &[&str]| marks.iter().any(|mark| words.contains(mark));
    if says(&["简", "簡"]) || has(&["chs", "hans", "jpsc", "scjp", "simplified"]) {
        return Some(Chinese::Simplified);
    }
    let traditional = ["cht", "hant", "big5", "jptc", "tcjp", "traditional"];
    if says(&["繁", "正體"]) || has(&traditional) {
        return Some(Chinese::Traditional);
    }
    let unsaid = says(&["中文", "中字", "中英", "中日"]).then_some(Chinese::Unsaid);
    let spoken = ["zh", "chi", "cmn"];
    let foreign = !["", "und"].contains(&language.as_str())
        && !spoken.iter().any(|code| language.starts_with(code));
    if foreign || has(&["en", "eng", "english"]) {
        return unsaid;
    }
    if has(&["cn", "sc", "gb"]) {
        Some(Chinese::Simplified)
    } else if has(&["tw", "hk", "tc"]) {
        Some(Chinese::Traditional)
    } else if has(&["chi", "zho", "zh", "cmn", "chinese"]) {
        Some(Chinese::Unsaid)
    } else {
        unsaid
    }
}

/// 开始放时显示哪一条。没有字幕，或者本来就是中文配音又没标默认的，不显示。
///
/// 算法：简体中文最先，然后是没说简繁的中文、繁体，再是文件标成默认的，最后才是第一条；只翻译招牌的（forced）
/// 排在最后。同一种语言时旁边的文件优先，那是用户自己放的；没写语言的旁边文件也当作中文。一样时取前面的。
///
/// `dubbed` 是默认的音轨是不是中文。返回在 `subtitles` 里排第几。
pub(super) fn choose(subtitles: &[Subtitle], dubbed: bool) -> Option<usize> {
    let score = |subtitle: &Subtitle| {
        let file = matches!(subtitle.place, Place::File(_));
        let language = match chinese(&subtitle.language, &subtitle.words) {
            Some(Chinese::Simplified) => 40,
            Some(Chinese::Unsaid) => 30,
            Some(Chinese::Traditional) => 20,
            None if file && subtitle.words.is_empty() => 30,
            None => 0,
        };
        language + i32::from(file) * 5 + i32::from(subtitle.default) * 2
            - i32::from(subtitle.forced) * 100
    };
    subtitles
        .iter()
        .enumerate()
        .filter(|(_, subtitle)| {
            !dubbed || subtitle.default || matches!(subtitle.place, Place::File(_))
        })
        .rev()
        .max_by_key(|(_, subtitle)| score(subtitle))
        .map(|(index, _)| index)
}

/// 默认的音轨是中文。
pub(super) fn dubbed(probe: &MediaProbe) -> bool {
    let track = probe.audio.iter().find(|track| track.default);
    let track = track.or(probe.audio.first());
    track.is_some_and(|track| chinese(&track.language, &track.title).is_some())
}

/// 正在从视频里取字幕和字体。
pub(super) struct Extraction {
    process: Process,
    burn: Burn,
    /// 取的是第几条。
    pub track: usize,
}

impl Extraction {
    /// 取完时给出要画的字幕。
    pub(super) fn finished(&mut self) -> Option<Result<Burn, String>> {
        let result = self.process.finished()?;
        Some(result.map(|()| self.burn.clone()))
    }
}

/// 视频里已经取出来的，换回来时不用再读一遍整个文件。
#[derive(Debug, Default)]
pub(super) struct Extracted {
    /// 取好的是哪几条字幕。
    pub tracks: Vec<usize>,
}

/// 把选中的字幕变成能画的。旁边的文件和图形字幕马上能用，内封的文字字幕没取过的要等取出来。
pub(super) fn prepare(
    path: &Path,
    probe: &MediaProbe,
    subtitle: &Subtitle,
    extracted: &Extracted,
    workspace: &Workspace,
) -> Result<(Option<Burn>, Option<Extraction>), String> {
    let traditional = chinese(&subtitle.language, &subtitle.words) == Some(Chinese::Traditional);
    match &subtitle.place {
        Place::Picture(track) => Ok((Some(Burn::Picture(*track)), None)),
        Place::File(file) => {
            let extension = file.extension().and_then(|name| name.to_str());
            let name = format!("side.{}", extension.unwrap_or("ass").to_lowercase());
            let size = fs::metadata(file)
                .map_err(|error| format!("读不了字幕文件 {}：{error}", file.display()))?
                .len();
            if size > MAX_FILE {
                return Err(format!("{} 太大，不像字幕", file.display()));
            }
            let bytes = fs::read(file)
                .map_err(|error| format!("读不了字幕文件 {}：{error}", file.display()))?;
            fs::write(workspace.file(&name), decode(&bytes, traditional))
                .map_err(|error| format!("写不了字幕的临时文件：{error}"))?;
            let burn = Burn::Text {
                file: name,
                fonts: false,
            };
            Ok((Some(burn), None))
        }
        &Place::Text(track) => {
            let name = format!("inside-{track}.ass");
            let burn = Burn::Text {
                file: name.clone(),
                fonts: !probe.fonts.is_empty(),
            };
            if extracted.tracks.contains(&track) {
                return Ok((Some(burn), None));
            }
            let log = "subtitle.log";
            let mut command = workspace.ffmpeg(log)?;
            // 字体各条共用，取过一次就都有了。
            let fonts = probe.fonts.iter().filter(|_| extracted.tracks.is_empty());
            for (index, font) in fonts.enumerate() {
                // 文件里写的名字不可信，可能带上级目录，用自己的编号。
                let extension = match font.name.rsplit_once('.') {
                    Some((_, end)) if end.eq_ignore_ascii_case("otf") => "otf",
                    Some((_, end)) if end.eq_ignore_ascii_case("ttc") => "ttc",
                    _ => "ttf",
                };
                command
                    .arg(format!("-dump_attachment:{}", font.stream))
                    .arg(format!("fonts/{index}.{extension}"));
            }
            let codec = probe
                .subtitles
                .iter()
                .find(|known| known.index == track)
                .map_or("", |known| known.codec.as_str());
            // 本来就是 ASS 的照搬，免得转一遍丢了样式。
            let encoder = if codec == "ass" { "copy" } else { "ass" };
            command
                .arg("-i")
                .arg(path)
                .args(["-map", &format!("0:s:{track}"), "-c:s", encoder])
                .args(["-f", "ass", &name]);
            let process = Process::start(command, workspace.file(log))?;
            Ok((
                None,
                Some(Extraction {
                    process,
                    burn,
                    track,
                }),
            ))
        }
    }
}

/// 换成 UTF-8：有标记的按标记，本来就是的照用，其余按简体或繁体的老编码。
pub(super) fn decode(bytes: &[u8], traditional: bool) -> String {
    if Encoding::for_bom(bytes).is_none() && std::str::from_utf8(bytes).is_err() {
        let old = if traditional { BIG5 } else { GBK };
        return old.decode(bytes).0.into_owned();
    }
    encoding_rs::UTF_8.decode(bytes).0.into_owned()
}
