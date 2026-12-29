//! 一个文件里写着用到哪些别的文件：读一遍，把写着的相对路径化成资源库里的路径。
//!
//! 怎么读归格式管：网页、样式表和 Markdown 宿主自己画，自己读；别的格式由插件清单的 `contributes.nearbyFiles`
//! 说（[`NearbyFiles`]）。不是 UTF-8 的照样读（[`decode`]），大的分段读，写坏了的、有认不出的名字的读多少算多少，
//! 再按放在一起的猜。打不开、大得离谱的是没看全（[`Sight::Unseen`]），不能当成没用着谁。
//!
//! 文件在后台读（[`Working`]），列表最多等一会儿，没读完的先按猜的算，读完的下次用得上；有操作要独占这个库时马上停，
//! 换了资源库也停。读过的按素材和它的内容记着，占的内存有上限（[`kept`]）。

mod decode;
mod extract;
mod kept;

use std::collections::BTreeSet;
use std::io::Read as _;
use std::time::Instant;

use unicode_normalization::{is_nfc, UnicodeNormalization};

pub(super) use self::extract::{Alternative, Reference, Written};
#[cfg(test)]
pub(super) use self::kept::{bytes_of as kept_bytes, limit};
pub(super) use self::kept::{forget, Sight};
use self::kept::{hash_of, Found, Keeping, Looked, Place};
use super::analysis::CONTENT_KEY;
use super::*;
use crate::services::repository::background::{self, Working};
use crate::services::repository::plugin::{NearbyFiles, ReferenceSyntax};
use crate::services::repository::whole_folder::ancestors;

/// 一次读这么多，更大的分几段。
const PIECE: usize = 8 << 20;
/// 两段叠着这么多，断在中间的引用总有一段里是完整的。
const OVERLAP: usize = 8 << 10;
/// 比这还大的不看，算没看全。
const MOST_BYTES: u64 = 512 << 20;
/// 这种活的名字，一个库同时只有一个线程在读。
const JOB: &str = "references";
/// 等后台读时隔多久看一眼。
const LOOK: Duration = Duration::from_millis(5);

/// 一个格式的引用怎么读。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Reading {
    Page,
    Style,
    Markdown,
    /// 插件说的写法。
    Declared(Arc<ReferenceSyntax>),
    /// 读不出，只知道会用到旁边的。
    Guess,
}

/// 各个扩展名怎么读。
pub(super) struct Readings(HashMap<String, Reading>);

impl Readings {
    pub(super) fn load(state: &RepositoryState) -> Self {
        let mut readings = HashMap::new();
        for nearby in plugin_catalog(&state.root).nearby_files() {
            let NearbyFiles {
                extensions,
                references,
            } = nearby;
            for extension in extensions {
                readings.entry(extension).or_insert(Reading::Guess);
            }
            // 两个插件说的不一样时，读得出的那种优先。
            for rule in references {
                let syntax = Arc::new(rule.syntax);
                for extension in rule.extensions {
                    readings.insert(extension, Reading::Declared(syntax.clone()));
                }
            }
        }
        for (extension, reading) in [
            ("html", Reading::Page),
            ("htm", Reading::Page),
            // 矢量图里外链的图写在属性里，和网页一样读。
            ("svg", Reading::Page),
            ("css", Reading::Style),
            ("md", Reading::Markdown),
            ("markdown", Reading::Markdown),
        ] {
            readings.insert(extension.to_string(), reading);
        }
        Self(readings)
    }

    pub(super) fn of(&self, extension: &str) -> Option<&Reading> {
        self.0.get(&extension.to_ascii_lowercase())
    }
}

/// 要读的一个文件。
#[derive(Clone)]
pub(super) struct Reader {
    pub(super) asset_id: String,
    pub(super) path: String,
    pub(super) reading: Reading,
}

/// 一个文件读成了什么样。
struct Read {
    sight: Sight,
    /// 写到的全部文件名的散列，从小到大。
    names: Vec<u64>,
    /// 一时打不开，过一会儿再试。
    closed: bool,
}

impl Read {
    fn without(sight: Sight, closed: bool) -> Self {
        Self {
            sight,
            names: Vec::new(),
            closed,
        }
    }
}

/// 一段一段读到的。
#[derive(Default)]
struct Sifted {
    names: Vec<u64>,
    /// 指着找过的名字的。
    references: Vec<Reference>,
    /// 有认不出的，不知道指着谁。
    unsure: bool,
}

impl From<Sifted> for Read {
    fn from(mut sifted: Sifted) -> Self {
        sifted.references.sort_unstable();
        sifted.references.dedup();
        Self {
            sight: Sight::Seen(Found {
                references: sifted.references.into(),
                unsure: sifted.unsure,
            }),
            names: sifted.names,
            closed: false,
        }
    }
}

/// 一批文件读到的，次序和要的一样。
pub(super) struct AllRead {
    pub(super) sights: Vec<Sight>,
    /// 都轮到过了。没有时还在后台读，过一会儿再问就更全。
    pub(super) complete: bool,
}

/// 把这些文件都读一遍，挑出指着 `names`（[`path_key`] 的写法）的，最多等 `wait`。`readers` 里排在前面的先读。
pub(super) fn read_all(
    repo: &RepositoryRecord,
    connection: &Connection,
    readers: &[Reader],
    names: &HashSet<String>,
    wait: Duration,
) -> Result<AllRead, rusqlite::Error> {
    let files = files(repo, connection, readers)?;
    let marks: Vec<u64> = readers
        .iter()
        .map(|reader| {
            let content = files.get(&reader.asset_id).map(|(content, _)| content);
            hash_of(&(&reader.asset_id, content, &reader.reading))
        })
        .collect();
    let place = Place::open(&repo.summary.repo_id, names);
    let deadline = Instant::now() + wait;
    let mut complete = false;
    let mut started = false;
    loop {
        // 等着的时候换了资源库，不用再读。
        let Some(left) = place.missing(&marks) else {
            break;
        };
        if left.is_empty() {
            complete = true;
            break;
        }
        if Instant::now() >= deadline && started {
            break;
        }
        let Some(database) = connection.path().filter(|path| !path.is_empty()) else {
            break;
        };
        let database = Path::new(database);
        if let Some(working) = Working::claim(database, JOB) {
            started = true;
            let jobs: Vec<_> = left
                .into_iter()
                .map(|at| {
                    let file = files
                        .get(&readers[at].asset_id)
                        .map(|(_, file)| file.clone());
                    (marks[at], readers[at].clone(), file)
                })
                .collect();
            let place = place.clone();
            working.spawn(move |working| read_in_background(working, &place, jobs));
        } else if background::is_running(database, JOB) {
            started = true;
        } else {
            // 有操作要独占这个库，不占着文件。
            break;
        }
        while background::is_running(database, JOB) && Instant::now() < deadline {
            thread::sleep(LOOK);
        }
    }
    Ok(AllRead {
        sights: place.sights(&marks),
        complete,
    })
}

/// 一个一个读，读一个记一个，叫停就停。没看全的、名字记不下的，最后各记一条日志。
fn read_in_background(working: &Working, place: &Place, jobs: Vec<(u64, Reader, Option<PathBuf>)>) {
    let (mut unread, mut squeezed) = (HashMap::new(), 0_usize);
    let stopped = || working.stopped();
    for (mark, reader, file) in jobs {
        let gone = || Err(Unread::Gone("不在库里了".to_string()));
        let read = file.map_or_else(gone, |file| read(&file, &reader, &place.looked, &stopped));
        let note = |why, error| {
            let (count, _) = unread.entry(why).or_insert((0_usize, (reader.path, error)));
            *count += 1;
        };
        let read = match read {
            Ok(read) => read,
            Err(Unread::Stopped) => break,
            Err(Unread::Never) => Read::without(Sight::Guess, false),
            Err(Unread::Gone(error)) => {
                note("gone", error);
                Read::without(Sight::Guess, true)
            }
            Err(Unread::Closed(error)) => {
                note("closed", error);
                Read::without(Sight::Unseen, true)
            }
            Err(Unread::TooLarge) => {
                note("tooLarge", "文件太大".to_string());
                Read::without(Sight::Unseen, false)
            }
        };
        match place.keep(mark, read) {
            Keeping::Whole => {}
            Keeping::Squeezed => squeezed += 1,
            Keeping::Gone => break,
        }
    }
    for (why, (count, (path, error))) in unread {
        crate::app_log!(
            "warn",
            "repository.duplicates",
            "referencesUnseen",
            "有些文件没看全用到了哪些别的文件。",
            serde_json::json!({ "why": why, "count": count, "path": path, "error": error })
        );
    }
    if squeezed > 0 {
        crate::app_log!(
            "info",
            "repository.duplicates",
            "referenceNamesDropped",
            "记不下所有文件写到的名字，只留了指着重复件的引用，要找的换了会重读。",
            serde_json::json!({ "count": squeezed })
        );
    }
}

/// 每份现在是什么内容、文件在哪。
fn files(
    repo: &RepositoryRecord,
    connection: &Connection,
    readers: &[Reader],
) -> Result<HashMap<String, (String, PathBuf)>, rusqlite::Error> {
    let root = Path::new(&repo.summary.path);
    let ids: Vec<_> = readers.iter().map(|reader| &reader.asset_id).collect();
    connection
        .prepare(&format!(
            "SELECT asset_id, {CONTENT_KEY}, local_absolute_path, path FROM assets
             WHERE asset_id IN (SELECT value FROM json_each(?1))"
        ))?
        .query_map([serde_json::json!(ids).to_string()], |row| {
            let local = row.get::<_, Option<String>>(2)?.map(PathBuf::from);
            let file = match local {
                Some(local) => local,
                None => root.join(row.get::<_, String>(3)?),
            };
            Ok((row.get(0)?, (row.get(1)?, file)))
        })?
        .collect()
}

/// 为什么没读到。
enum Unread {
    /// 这种格式就没法读。
    Never,
    /// 文件不在了，或者那里不是一个文件。没有它，也就没有谁用着别的。
    Gone(String),
    /// 打不开、读到一半出错。
    Closed(String),
    TooLarge,
    /// 叫停了，没读完的不记。
    Stopped,
}

/// 读一个文件里的引用。大的一段一段读，写法照猜得到的都算（[`extract::quoted`]），宁可多挑。
fn read(
    file: &Path,
    reader: &Reader,
    looked: &Looked,
    stopped: &dyn Fn() -> bool,
) -> Result<Read, Unread> {
    if reader.reading == Reading::Guess {
        return Err(Unread::Never);
    }
    let failed = |error: std::io::Error| match error.kind() {
        std::io::ErrorKind::NotFound => Unread::Gone(error.to_string()),
        _ => Unread::Closed(error.to_string()),
    };
    let info = fs::metadata(file).map_err(failed)?;
    if !info.is_file() {
        return Err(Unread::Gone("不是普通文件".to_string()));
    }
    if info.len() > MOST_BYTES {
        return Err(Unread::TooLarge);
    }
    let mut opened = fs::File::open(file).map_err(failed)?;
    let (mut script, mut sifted) = (None, Sifted::default());
    let mut held = Vec::new();
    loop {
        if stopped() {
            return Err(Unread::Stopped);
        }
        let room = (PIECE - held.len()) as u64;
        let piece = (&mut opened).take(room).read_to_end(&mut held);
        piece.map_err(failed)?;
        let last = held.len() < PIECE;
        let whole = last && script.is_none();
        let script = script.get_or_insert_with(|| {
            let script = decode::Script::of(&held);
            held.drain(..script.mark());
            script
        });
        if !whole && script.is_one_piece() {
            return Err(Unread::TooLarge);
        }
        let end = if last {
            held.len()
        } else {
            gap_before(&held, held.len())
        };
        let (texts, doubtful) = script.readings(&held[..end]);
        sifted.unsure |= doubtful;
        for text in &texts {
            sift(text, &reader.reading, whole, looked, &mut sifted);
        }
        drop(texts);
        if last {
            return Ok(sifted.into());
        }
        let next = gap_before(&held, end - OVERLAP);
        held.drain(..next);
    }
}

/// `at` 前面不远、断开了不会切碎一个字的地方。没有时就在 `at`。
fn gap_before(bytes: &[u8], at: usize) -> usize {
    let near = at.saturating_sub(OVERLAP);
    let gap = |byte: &u8| {
        matches!(
            byte,
            b' ' | b'\n' | b'\r' | b'\t' | b'"' | b'\'' | b'<' | b'>'
        )
    };
    let gap = bytes[near..at].iter().rposition(gap);
    gap.map_or(at, |gap| near + gap + 1)
}

/// 从一段文字里挑出引用：名字都记下，完整的只留指着找过的名字的。`whole` 是整个文件都在这一段里。
fn sift(text: &str, reading: &Reading, whole: bool, looked: &Looked, sifted: &mut Sifted) {
    let mut found = match reading {
        Reading::Page => extract::page(text),
        Reading::Style => extract::style(text),
        Reading::Markdown => extract::markdown(text),
        // 断开的 JSON 解不开，下面照引号挑。
        Reading::Declared(syntax) if whole || matches!(**syntax, ReferenceSyntax::LineWords(_)) => {
            extract::declared(text, syntax).unwrap_or_else(|_| {
                sifted.unsure = true;
                extract::quoted(text)
            })
        }
        Reading::Declared(_) | Reading::Guess => Vec::new(),
    };
    if !whole {
        found.extend(extract::quoted(text));
    }
    let garbled = |text: &str| text.contains(char::REPLACEMENT_CHARACTER);
    for one in found.iter().flatten() {
        sifted.names.extend(one.names.iter().map(hash_of));
        sifted.unsure |= garbled(one.written.text()) || one.names.iter().any(|name| garbled(name));
    }
    sifted.names.sort_unstable();
    sifted.names.dedup();
    for mut reference in found {
        reference.retain(|one| one.names.iter().any(|name| looked.has(name)));
        if !reference.is_empty() {
            sifted.references.push(reference);
        }
    }
}

/// 比路径用的写法：不分大小写，同一个字的两种编码当成一样。区分大小写的系统上最多多问用户一句。
pub(super) fn path_key(path: &str) -> String {
    match is_nfc(path) {
        true => path.to_lowercase(),
        false => path.nfc().collect::<String>().to_lowercase(),
    }
}

/// 最后一段。
fn last(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or_default()
}

/// 一种写法指着资源库里哪几个（`exists` 说在不在，都是 [`path_key`] 的写法）。
///
/// 不止一个时说不准是哪个；一个都没有的可能是作者电脑上的完整路径，或者文件挪过地方。
pub(super) fn targets(folder: &str, written: &Written, exists: &Library) -> BTreeSet<String> {
    let folder = &path_key(folder);
    let mut found = BTreeSet::new();
    let mut add = |path: Option<String>| found.extend(path.filter(|path| exists.has(path)));
    for text in written.spellings() {
        let text = path_key(&text).replace('\\', "/");
        let upwards = || {
            ancestors(folder)
                .chain([""])
                .filter(move |above| above != folder)
        };
        let upwards = || std::iter::once(folder.as_str()).chain(upwards());
        match written {
            _ if is_full(&text) => {}
            // 从网站、资料库的最外层写起，不知道最外层是哪个文件夹，逐层往上试。
            _ if text.starts_with('/') => {
                upwards().for_each(|above| add(resolve(above, text.trim_start_matches('/'))));
            }
            Written::Note(_) if !text.starts_with('.') => {
                upwards().for_each(|above| add(resolve(above, &text)));
            }
            _ => add(resolve(folder, &text)),
        }
    }
    // 笔记软件里只写了后面几段的，整个库里找。
    if let (true, Written::Note(_)) = (found.is_empty(), written) {
        for text in written.spellings() {
            found.extend(exists.ending_with(&path_key(&text)));
        }
    }
    found
}

/// 完整路径、网络盘和带协议的：只有最后的名字有用。
fn is_full(text: &str) -> bool {
    let drive = text.as_bytes().get(1) == Some(&b':');
    drive || text.starts_with("//") || text.starts_with("file:")
}

/// 资源库里有哪些文件。只留名字和重复的那几份一样的，别的用不上。
#[derive(Default)]
pub(super) struct Library {
    /// 名字到路径，都是 [`path_key`] 的写法。
    named: HashMap<String, Vec<String>>,
}

impl Library {
    /// `names` 是重复的那几份叫什么。
    pub(super) fn of<'a>(names: &HashSet<String>, paths: impl Iterator<Item = &'a str>) -> Self {
        let mut named = HashMap::<_, Vec<_>>::new();
        for path in paths {
            let name = path_key(last(path));
            if names.contains(&name) {
                named.entry(name).or_default().push(path_key(path));
            }
        }
        Self { named }
    }

    pub(super) fn called(&self, name: &str) -> &[String] {
        self.named.get(name).map_or(&[], Vec::as_slice)
    }

    fn has(&self, path: &str) -> bool {
        self.called(last(path)).iter().any(|known| known == path)
    }

    fn ending_with<'a>(&'a self, text: &'a str) -> impl Iterator<Item = String> + 'a {
        let known = self.called(last(text)).iter();
        let known = known.filter(move |path| {
            let front = path.strip_suffix(text);
            front.is_some_and(|front| front.is_empty() || front.ends_with('/'))
        });
        known.cloned()
    }
}

/// 接到 `folder` 后面，`.` 和 `..` 化掉。绕出资源库的没有。
fn resolve(folder: &str, text: &str) -> Option<String> {
    let mut parts: Vec<_> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in text.trim().split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/")).filter(|path| !path.is_empty())
}

#[cfg(test)]
mod tests;
