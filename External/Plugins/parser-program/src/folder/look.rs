//! 看文件夹里有什么。每看一处就记下它当时的修改时间，之后凭这份记录判断结论还作不作数。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use momobako_mutsuki_plugin_sdk::disk;

/// 一个文件夹最多看这么多项。
const MAX_ITEMS: usize = 20_000;
/// 认一个文件夹最多翻这么多个文件夹、花这么久。
const MAX_FOLDERS: usize = 2_000;
const MAX_TIME: Duration = Duration::from_secs(5);
/// 刚改过的文件夹下一刻可能又改，修改时间却分辨不出来，这种结论只用一次。
const SETTLED: Duration = Duration::from_secs(2);

/// 修改时间和大小；不存在也是一种情况。
pub type Mark = Option<(Option<SystemTime>, u64)>;

pub fn mark(path: &Path) -> Mark {
    let info = std::fs::metadata(path).ok()?;
    // 文件夹的大小在有的系统上会跟着变，没有意义。
    let len = if info.is_dir() { 0 } else { info.len() };
    Some((info.modified().ok(), len))
}

/// 一个文件夹里的名字，不分大小写排好，每次看都是同一个次序。符号链接不算。
#[derive(Debug, Default)]
pub struct Listing {
    pub folders: Vec<String>,
    pub files: Vec<String>,
}

pub fn extension(name: &str) -> String {
    let end = name.rsplit_once('.').map_or("", |(_, end)| end);
    end.to_ascii_lowercase()
}

pub fn stem(name: &str) -> &str {
    let name = name.rsplit('/').next().unwrap_or(name);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

fn same<'a>(names: &'a [String], wanted: &str) -> Option<&'a str> {
    let wanted = wanted.to_lowercase();
    names
        .iter()
        .find(|name| name.to_lowercase() == wanted)
        .map(String::as_str)
}

impl Listing {
    fn read(path: &Path) -> Option<Self> {
        let entries = match disk::read_dir(path) {
            Ok(entries) => entries,
            Err(error) => {
                eprintln!("folder not read {}: {error}", path.display());
                return None;
            }
        };
        let mut listing = Self::default();
        for entry in entries.take(MAX_ITEMS) {
            let name = entry.file_name().to_string_lossy().into_owned();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => listing.folders.push(name),
                Ok(kind) if kind.is_file() => listing.files.push(name),
                _ => {}
            }
        }
        for names in [&mut listing.folders, &mut listing.files] {
            names.sort_by_cached_key(|name| (name.to_lowercase(), name.clone()));
        }
        Some(listing)
    }

    /// 实际写法的文件名，不分大小写。
    pub fn file(&self, name: &str) -> Option<&str> {
        same(&self.files, name)
    }

    pub fn folder(&self, name: &str) -> Option<&str> {
        same(&self.folders, name)
    }

    /// 某个扩展名的文件，扩展名用小写。
    pub fn with<'a>(&'a self, wanted: &'a str) -> impl Iterator<Item = &'a str> {
        let files = self.files.iter().map(String::as_str);
        files.filter(move |name| extension(name) == wanted)
    }
}

pub struct Look {
    pub root: PathBuf,
    lists: RefCell<HashMap<String, Option<Rc<Listing>>>>,
    seen: RefCell<Vec<(PathBuf, Mark)>>,
    fresh: Cell<bool>,
    started: Instant,
    cut: Cell<bool>,
}

impl Look {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            lists: RefCell::default(),
            seen: RefCell::default(),
            fresh: Cell::new(false),
            started: Instant::now(),
            cut: Cell::new(false),
        }
    }

    /// 相对路径用 `/` 分，空的是根。
    pub fn path(&self, inner: &str) -> PathBuf {
        let parts = inner.split('/').filter(|part| !part.is_empty());
        parts.fold(self.root.clone(), |path, part| path.join(part))
    }

    fn note(&self, path: PathBuf) {
        let mark = mark(&path);
        let settled = mark
            .as_ref()
            .and_then(|(modified, _)| modified.as_ref()?.elapsed().ok());
        // 时间在将来的也信不过。
        if mark.is_some() && settled.is_none_or(|settled| settled < SETTLED) {
            self.fresh.set(true);
        }
        self.seen.borrow_mut().push((path, mark));
    }

    pub fn list(&self, inner: &str) -> Option<Rc<Listing>> {
        let key = inner.trim_matches('/').to_string();
        if let Some(known) = self.lists.borrow().get(&key) {
            return known.clone();
        }
        if self.lists.borrow().len() >= MAX_FOLDERS || self.started.elapsed() > MAX_TIME {
            self.cut.set(true);
            return None;
        }
        let path = self.path(inner);
        // 先记时间再看内容：看的时候有人在改，下次就会发现时间不对。
        self.note(path.clone());
        let found = disk::metadata(&path)
            .is_ok_and(|info| info.is_dir())
            .then(|| Listing::read(&path))
            .flatten()
            .map(Rc::new);
        self.lists.borrow_mut().insert(key, found.clone());
        found
    }

    /// 从根往下逐层找，不分大小写，交回实际写法。
    pub fn folder(&self, inner: &str) -> Option<String> {
        let mut at = String::new();
        for part in inner.split('/').filter(|part| !part.is_empty()) {
            let list = self.list(&at)?;
            at = join(&at, list.folder(part)?);
        }
        Some(at)
    }

    pub fn file(&self, inner: &str) -> Option<String> {
        let (folder, name) = inner.rsplit_once('/').unwrap_or(("", inner));
        let folder = self.folder(folder)?;
        let list = self.list(&folder)?;
        Some(join(&folder, list.file(name)?))
    }

    /// 要看内容的文件也记下来，内容变了结论就要重来。
    pub fn text(&self, inner: &str) -> Option<String> {
        let path = self.path(&self.file(inner)?);
        self.note(path.clone());
        crate::text::read(&path)
    }

    /// 只拿路径，会打开它的人用。
    pub fn opened(&self, inner: &str) -> PathBuf {
        let path = self.path(inner);
        self.note(path.clone());
        path
    }

    /// 没看完就停了。
    pub fn cut(&self) -> bool {
        self.cut.get()
    }

    /// 看过的地方，和里面有没有刚刚改过的。
    pub fn finish(self) -> (Vec<(PathBuf, Mark)>, bool) {
        (self.seen.into_inner(), self.fresh.get() || self.cut.get())
    }

    /// 文件夹自己的名字。
    pub fn name(&self) -> String {
        let name = self.root.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }
}

pub fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_string()
    } else {
        format!("{folder}/{name}")
    }
}
