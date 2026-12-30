//! 一个文件里写着用到哪些别的文件：读一遍，把写着的相对路径化成资源库里的路径。
//!
//! 怎么读归格式管：网页、样式表和 Markdown 宿主自己画，自己读；别的格式由插件清单的 `contributes.nearbyFiles`
//! 说（[`NearbyFiles`]）。不是 UTF-8 的照样读（[`decode`]），大的分段读（[`scan`]），写坏了的、有认不出的名字的
//! 读多少算多少，再按放在一起的猜。打不开、大得离谱、记不下的是没看全（[`Sight::Unseen`]），不能当成没用着谁。
//!
//! 文件在后台读（[`Working`]），列表最多等一会儿，没读完的先按猜的算，读完的下次用得上；有操作要独占这个库时马上停，
//! 换了资源库也停。读过的按素材和它的内容记着，占的内存有上限（[`kept`]）。

mod decode;
mod extract;
mod kept;
mod pool;
mod scan;

use std::collections::BTreeSet;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Instant;

use unicode_normalization::{is_nfc, UnicodeNormalization};

pub(super) use self::extract::{Alternative, Reference, Written};
#[cfg(test)]
pub(super) use self::kept::{bytes_of as kept_bytes, limit};
pub(super) use self::kept::{forget, Sight};
use self::kept::{hash_of, Keeping, Outcome, Place};
pub(super) use self::pool::References;
use self::scan::Unread;
use super::analysis::CONTENT_KEY;
use super::*;
use crate::services::repository::background::{self, Working};
use crate::services::repository::plugin::{NearbyFiles, ReferenceSyntax};
use crate::services::repository::whole_folder::ancestors;

/// 这种活的名字，一个库同时只有一个线程在读。
pub(super) const JOB: &str = "references";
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

/// 一批文件读到的，次序和要的一样。
pub(super) struct AllRead {
    pub(super) sights: Vec<Sight>,
    /// `sights` 里的编号各是哪一条。
    pub(super) references: References,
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
    // 读不出的不用记着。
    let readable: Vec<_> = readers
        .iter()
        .filter(|reader| reader.reading != Reading::Guess)
        .collect();
    let files = files(repo, connection, &readable)?;
    let marks: Vec<u64> = readable
        .iter()
        .map(|reader| {
            let content = files.get(&reader.asset_id).map(|(content, _)| content);
            hash_of(&(&reader.asset_id, content, &reader.reading))
        })
        .collect();
    let place = Place::open(&repo.summary.repo_id, names, &marks);
    let deadline = Instant::now() + wait;
    let mut complete = false;
    let mut started = false;
    // 上一回自己去读时还剩几个。读过一回一个都没少的（线程起不来），这次不再试。
    let mut before = None;
    // 等着的时候换了资源库，不用再读。
    while let Some(missing) = place.missing(&marks) {
        complete = missing.unread.is_empty();
        let nothing = complete && missing.again.is_empty();
        if nothing || (started && (complete || Instant::now() >= deadline)) {
            break;
        }
        let Some(database) = connection.path().filter(|path| !path.is_empty()) else {
            break;
        };
        let database = Path::new(database);
        if before == Some(missing.unread.len()) {
            break;
        }
        if let Some(working) = Working::claim(database, JOB) {
            started = true;
            before = Some(missing.unread.len());
            let left = missing.unread.into_iter().chain(missing.again);
            let jobs: Vec<_> = left
                .map(|at| {
                    let file = files.get(&readable[at].asset_id);
                    let file = file.map(|(_, file)| file.clone());
                    (marks[at], readable[at].clone(), file)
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
        // 只是再试先前打不开的，不等：没看全已经说了，试成了下次就知道。
        while !complete && background::is_running(database, JOB) && Instant::now() < deadline {
            thread::sleep(LOOK);
        }
    }
    let (sights, references) = place.sights(&marks);
    let mut known = sights.into_iter();
    let sight = |reader: &Reader| match reader.reading {
        Reading::Guess => Sight::Guess,
        _ => known.next().unwrap_or(Sight::Waiting),
    };
    Ok(AllRead {
        sights: readers.iter().map(sight).collect(),
        references,
        complete,
    })
}

/// 一个一个读，读一个记一个，叫停、换了资源库、满了就停。没看全的、记不下的，最后各记一条日志。
fn read_in_background(working: &Working, place: &Place, jobs: Vec<(u64, Reader, Option<PathBuf>)>) {
    let (mut unread, mut squeezed, mut read) = (HashMap::new(), 0_usize, 0_usize);
    let count = jobs.len();
    let mut full = false;
    // 大文件每读一段也看一眼。
    let stopped = || working.stopped() || !place.is_open();
    for (mark, reader, file) in jobs {
        let outcome = match file {
            Some(file) => {
                let reading = || scan::read(&file, &reader.reading, &place.looked, &stopped);
                // 读一个文件时崩溃的，下次还是会崩，不能让它挡着后面的。
                catch_unwind(AssertUnwindSafe(reading)).map_err(|_| ())
            }
            None => Ok(Err(Unread::Gone("不在库里了".to_string()))),
        };
        let (why, error, outcome) = match outcome {
            Ok(Ok(read)) => (None, String::new(), Outcome::Read(read)),
            Ok(Err(Unread::Stopped)) => break,
            Ok(Err(Unread::Gone(error))) => (Some("gone"), error, Outcome::Gone { again: true }),
            Ok(Err(Unread::Closed(error))) => {
                (Some("closed"), error, Outcome::Unseen { again: true })
            }
            Ok(Err(Unread::TooLarge)) => {
                let error = "文件太大，或者写着的引用太多".to_string();
                (Some("tooLarge"), error, Outcome::Unseen { again: false })
            }
            Err(()) => {
                let error = "读的时候崩溃".to_string();
                (Some("panicked"), error, Outcome::Unseen { again: false })
            }
        };
        if let Some(why) = why {
            let (count, _) = unread.entry(why).or_insert((0_usize, (reader.path, error)));
            *count += 1;
        }
        match place.keep(mark, outcome) {
            Keeping::Whole => {}
            Keeping::Squeezed => squeezed += 1,
            Keeping::Full => {
                full = true;
                break;
            }
            Keeping::Gone => break,
        }
        read += 1;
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
    if full {
        crate::app_log!(
            "warn",
            "repository.duplicates",
            "referencesFull",
            "记着的引用到上限了，剩下的文件算没看全，重复的要逐组定。",
            serde_json::json!({ "count": count - read })
        );
    }
}

/// 每份现在是什么内容、文件在哪。
fn files(
    repo: &RepositoryRecord,
    connection: &Connection,
    readers: &[&Reader],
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
