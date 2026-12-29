//! 一个文件里写着用到哪些别的文件：读一遍，把写着的相对路径化成资源库里的路径。
//!
//! 怎么读归格式管：网页、样式表和 Markdown 宿主自己画，自己读；别的格式由插件清单的 `contributes.nearbyFiles`
//! 说（[`NearbyFiles`]）。读不出的（二进制、写坏了、太大、不是 UTF-8）交回空，由 `part_of` 看放在一起的有谁。
//!
//! 读过的按素材和它的内容记着，内容没变就不再读；记多了把这一次没用到的丢掉。

mod extract;

use std::io::Read;
use std::sync::{LazyLock, PoisonError};

use self::extract::Written;
use super::analysis::CONTENT_KEY;
use super::*;
use crate::services::repository::plugin::{NearbyFiles, ReferenceSyntax};

/// 一个文件最多读这么大，更大的（几百兆的 OBJ、把贴图塞在里面的 glTF）按读不出算。
const MOST_BYTES: u64 = 8 << 20;
/// 记着的超过这么多个就清一次。
const KEPT: usize = 100_000;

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
pub(super) struct Reader {
    pub(super) asset_id: String,
    pub(super) path: String,
    pub(super) reading: Reading,
}

/// 哪份素材、什么内容、怎么读的。
type Mark = (PathBuf, String, String, Reading);
/// 读出来的；读不出的是空的。
type Found = Option<Arc<Vec<Written>>>;

static READ: LazyLock<Mutex<HashMap<Mark, Found>>> = LazyLock::new(Mutex::default);

/// 把这些文件都读一遍，次序和 `readers` 的一样。
pub(super) fn read_all(
    repo: &RepositoryRecord,
    connection: &Connection,
    readers: &[Reader],
) -> Result<Vec<Found>, rusqlite::Error> {
    let files = files(repo, connection, readers)?;
    let root = PathBuf::from(&repo.summary.path);
    let mark = |reader: &Reader| {
        let content = files.get(&reader.asset_id).map(|(content, _)| content);
        let content = content.cloned().unwrap_or_default();
        let asset_id = reader.asset_id.clone();
        (root.clone(), asset_id, content, reader.reading.clone())
    };
    let marks: Vec<_> = readers.iter().map(mark).collect();
    let known = |mark: &Mark| kept().get(mark).cloned();
    let mut found = Vec::with_capacity(readers.len());
    for (reader, mark) in readers.iter().zip(&marks) {
        // 读文件时不占着锁。
        let read = known(mark).unwrap_or_else(|| {
            let file = files.get(&reader.asset_id);
            let read = file.map(|(_, file)| read(file, reader));
            let read = read.unwrap_or(Ok(None));
            // 一时打不开的不记，下次再读。
            let Ok(read) = read else { return None };
            let read = read.map(Arc::new);
            kept().insert(mark.clone(), read.clone());
            read
        });
        found.push(read);
    }
    let mut kept = kept();
    if kept.len() > KEPT {
        let used: HashSet<_> = marks.into_iter().collect();
        kept.retain(|mark, _| used.contains(mark));
    }
    Ok(found)
}

fn kept() -> std::sync::MutexGuard<'static, HashMap<Mark, Found>> {
    READ.lock().unwrap_or_else(PoisonError::into_inner)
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

/// 读一个文件里的引用，读不出的是空的。打不开的报错。
fn read(file: &Path, reader: &Reader) -> Result<Option<Vec<Written>>, String> {
    if reader.reading == Reading::Guess {
        return Ok(None);
    }
    let note = |error: &str| {
        crate::app_log!(
            "info",
            "repository.duplicates",
            "referencesUnreadable",
            "读不出一个文件用到了哪些别的文件，按放在一起的算。",
            serde_json::json!({ "path": reader.path, "error": error })
        );
    };
    let bytes = bytes_of(file).inspect_err(|error| note(error))?;
    let written = text(&bytes).and_then(|text| match &reader.reading {
        Reading::Page => Ok(extract::page(text)),
        Reading::Style => Ok(extract::style(text)),
        Reading::Markdown => Ok(extract::markdown(text)),
        Reading::Declared(syntax) => extract::declared(text, syntax),
        Reading::Guess => Ok(Vec::new()),
    });
    Ok(written.inspect_err(|error| note(error)).ok())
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

fn text(bytes: &[u8]) -> Result<&str, String> {
    if bytes.len() as u64 > MOST_BYTES {
        return Err("文件太大".to_string());
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    std::str::from_utf8(bytes).map_err(|error| error.to_string())
}

/// 比路径用的写法：不分大小写。区分大小写的系统上最多多问用户一句。
pub(super) fn path_key(path: &str) -> String {
    path.to_lowercase()
}

/// 写在 `folder` 里的一个文件里的引用，指着资源库里哪几个路径（[`path_key`] 的写法）。绕出资源库的、网址都不算。
pub(super) fn targets(folder: &str, written: &Written) -> Vec<String> {
    let mut found = Vec::new();
    let mut add = |folder: &str, text: &str| found.extend(resolve(folder, text));
    match written {
        Written::Url(text) => {
            let text = outside(text).unwrap_or(text);
            let path = text.split(['#', '?']).next().unwrap_or_default();
            add(folder, &gather::percent_decode(path));
            // 有的工具照原样写，文件名里本来就有这些字。
            add(folder, text);
        }
        Written::File(text) => add(folder, outside(text).unwrap_or(text)),
        // 笔记软件里的 `[[…]]` 从库的最外层写起，也有从这里写起的。
        Written::Note(text) => {
            add(folder, text);
            add("", text);
        }
    }
    found.dedup();
    found
}

/// 写成作者电脑上的完整路径（`C:\\…`）时只剩文件名：东西其实就放在旁边。
fn outside(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let drive = bytes.get(1) == Some(&b':') && bytes[0].is_ascii_alphabetic();
    let name = text.rsplit(['/', '\\']).next();
    name.filter(|_| drive)
}

/// 接到 `folder` 后面，`.` 和 `..` 化掉。
fn resolve(folder: &str, text: &str) -> Option<String> {
    let text = text.trim().replace('\\', "/");
    let scheme = text
        .split('/')
        .next()
        .is_some_and(|head| head.contains(':'));
    if text.is_empty() || text.starts_with('/') || scheme {
        return None;
    }
    let mut parts: Vec<_> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in text.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(path_key(&parts.join("/")))
}

#[cfg(test)]
mod tests;
