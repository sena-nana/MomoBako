//! 一个文件里写着用到哪些别的文件：读一遍，把写着的相对路径化成资源库里的路径。
//!
//! 怎么读归格式管：网页、样式表和 Markdown 宿主自己画，自己读；别的格式由插件清单的 `contributes.nearbyFiles`
//! 说（[`NearbyFiles`]）。读不出的（二进制、写坏了、太大）交回空，由 `part_of` 看放在一起的有谁；不是 UTF-8 的照样读
//! （[`decode`]），有认不出的名字时两样都算。
//!
//! 文件在后台读（[`Working`]），列表最多等一会儿，没读完的先按读不出算，读完的下次用得上；有操作要独占这个库时马上停，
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
pub(super) use self::kept::bytes_of as kept_bytes;
pub(super) use self::kept::{forget, Found};
use self::kept::{hash_of, Place, Wanted};
use super::analysis::CONTENT_KEY;
use super::*;
use crate::services::repository::background::{self, Working};
use crate::services::repository::plugin::{NearbyFiles, ReferenceSyntax};
use crate::services::repository::whole_folder::ancestors;

/// 一个文件最多读这么大，更大的（几百兆的 OBJ、把贴图塞在里面的 glTF）按读不出算。
const MOST_BYTES: u64 = 8 << 20;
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

/// 一个文件里读到的全部。
struct Read {
    references: Vec<Reference>,
    /// 有认不出的名字，不知道指着谁。
    unsure: bool,
}

/// 一批文件读到的，次序和要的一样。
pub(super) struct AllRead {
    /// 读不出的、还没读的是空的。只留了指着要找的那些的。
    pub(super) found: Vec<Option<Found>>,
    /// 都读过了。没有时还在后台读，过一会儿再问就更全。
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
    let wanted = Arc::new(Wanted::of(names));
    let place = Place::open(&repo.summary.repo_id);
    let deadline = Instant::now() + wait;
    let mut complete = false;
    let mut started = false;
    loop {
        // 等着的时候换了资源库，不用再读。
        let Some(left) = place.missing(&marks, &wanted) else {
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
            let (place, wanted) = (place.clone(), wanted.clone());
            working.spawn(move |working| read_in_background(working, &place, &wanted, jobs));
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
        found: place.found(&marks, &wanted),
        complete,
    })
}

/// 一个一个读，读一个记一个，叫停就停。读不出的最后一起记一条日志。
fn read_in_background(
    working: &Working,
    place: &Place,
    wanted: &Wanted,
    jobs: Vec<(u64, Reader, Option<PathBuf>)>,
) {
    let (mut unreadable, mut example) = (0_usize, None);
    for (mark, reader, file) in jobs {
        if working.stopped() {
            break;
        }
        let read = match &file {
            Some(file) => read(file, &reader),
            None => Err(Unread::Closed("不在库里了".to_string())),
        };
        if let Err(Unread::Broken(error) | Unread::Closed(error)) = &read {
            unreadable += 1;
            example.get_or_insert_with(|| (reader.path, error.clone()));
        }
        let read = match read {
            Ok(read) => Ok(Some(read)),
            Err(Unread::Closed(error)) => Err(error),
            Err(Unread::Broken(_) | Unread::Never) => Ok(None),
        };
        if !place.keep(mark, &read, wanted) {
            break;
        }
    }
    if let Some((path, error)) = example {
        crate::app_log!(
            "info",
            "repository.duplicates",
            "referencesUnreadable",
            "有些文件读不出用到了哪些别的文件，按放在一起的算。",
            serde_json::json!({ "count": unreadable, "path": path, "error": error })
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

/// 为什么读不出。
enum Unread {
    /// 这种格式就没法读。
    Never,
    /// 写坏了、太大、是二进制，内容不变就还是读不出。
    Broken(String),
    /// 一时打不开。
    Closed(String),
}

/// 读一个文件里的引用。
fn read(file: &Path, reader: &Reader) -> Result<Read, Unread> {
    if reader.reading == Reading::Guess {
        return Err(Unread::Never);
    }
    let bytes = bytes_of(file).map_err(Unread::Closed)?;
    if bytes.len() as u64 > MOST_BYTES {
        return Err(Unread::Broken("文件太大".to_string()));
    }
    let texts = decode::readings(&bytes).map_err(Unread::Broken)?;
    let mut references = Vec::new();
    let mut failed = None;
    for text in &texts {
        match &reader.reading {
            Reading::Page => references.extend(extract::page(text)),
            Reading::Style => references.extend(extract::style(text)),
            Reading::Markdown => references.extend(extract::markdown(text)),
            Reading::Declared(syntax) => match extract::declared(text, syntax) {
                Ok(found) => references.extend(found),
                Err(error) => failed = Some(error),
            },
            Reading::Guess => {}
        }
    }
    if let Some(error) = failed {
        return Err(Unread::Broken(error));
    }
    if texts.len() > 1 {
        references.sort_unstable();
        references.dedup();
    }
    let garbled = |text: &str| text.contains(char::REPLACEMENT_CHARACTER);
    let mut all = references.iter().flatten();
    let unsure =
        all.any(|one| garbled(one.written.text()) || one.names.iter().any(|name| garbled(name)));
    Ok(Read { references, unsure })
}

/// 读到上限多一个字节为止，看得出超没超。
fn bytes_of(file: &Path) -> Result<Vec<u8>, String> {
    let info = fs::metadata(file).map_err(io_error)?;
    if !info.is_file() {
        return Err("不是普通文件".to_string());
    }
    let mut bytes = Vec::new();
    let opened = fs::File::open(file).map_err(io_error)?;
    let read = opened.take(MOST_BYTES + 1).read_to_end(&mut bytes);
    read.map_err(io_error)?;
    Ok(bytes)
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
