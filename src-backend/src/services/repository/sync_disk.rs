//! 同步写入以前再看一眼磁盘：扫描以后有没有变，是真没了还是只换了大小写。
//!
//! Windows 和 macOS 的磁盘多半不分大小写：`甲/A.png` 改成 `甲/a.png` 以后，旧写法照样打得开，光看文件在不在
//! 认不出它改过名。这里另外比真正的位置，两种写法指到同一个文件就是改了写法。测试里能让一个线程当成
//! 不分大小写的磁盘来看，见 [`caseless`]。

use super::*;

/// 资源库的文件夹。来源的路径不对应磁盘时什么都看不到。
pub(super) struct Disk {
    root: PathBuf,
    local: bool,
}

/// 这次扫到的文件，能按不分大小写的写法找。
pub(super) struct Scanned<'a> {
    files: &'a [DiscoveredFile],
    exact: HashSet<&'a str>,
    /// 小写到这次扫到的写法，用到才排。
    folded: std::cell::OnceCell<HashMap<String, &'a str>>,
}

impl<'a> Scanned<'a> {
    pub(super) fn new(files: &'a [DiscoveredFile]) -> Self {
        let exact = files.iter().map(|file| file.relative_path.as_str());
        Self {
            files,
            exact: exact.collect(),
            folded: std::cell::OnceCell::new(),
        }
    }

    pub(super) fn contains(&self, path: &str) -> bool {
        self.exact.contains(path)
    }

    /// 只差大小写的另一种写法。
    fn other_spelling(&self, path: &str) -> Option<&'a str> {
        let folded = self.folded.get_or_init(|| {
            let paths = self.files.iter().map(|file| file.relative_path.as_str());
            paths.map(|path| (path.to_lowercase(), path)).collect()
        });
        let other = folded.get(&path.to_lowercase()).copied();
        other.filter(|other| *other != path)
    }
}

impl Disk {
    pub(super) fn of(repo: &RepositoryRecord) -> Self {
        Self {
            root: PathBuf::from(&repo.summary.path),
            local: repository_supports_local_root_access(repo),
        }
    }

    pub(super) fn is_local(&self) -> bool {
        self.local
    }

    /// 资源库自己的文件夹还在。
    pub(super) fn is_there(&self) -> bool {
        self.local && self.root.is_dir()
    }

    /// 没扫到的一个文件是不是确实没了：磁盘上没有，或者有的是换了大小写的那个。本来就不收的算没有，
    /// 看不清的（没有权限之类）不算没有。
    pub(super) fn lost(&self, path: &str, found: &Scanned<'_>) -> bool {
        let here = self.local
            && !is_unlisted_path(path)
            && match fs::symlink_metadata(self.at(path)) {
                Ok(info) => info.is_file(),
                Err(error) => !matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ),
            };
        let same = |other: &str| {
            let place = |path: &str| fs::canonicalize(self.at(path)).ok();
            place(path).is_some_and(|here| Some(here) == place(other))
        };
        !here || found.other_spelling(path).is_some_and(same)
    }

    /// 这里有没有文件夹，链接过去的也算。
    pub(super) fn has_folder(&self, path: &str) -> bool {
        self.at(path).is_dir()
    }

    /// 没扫到的一个文件夹是不是还在，该扫得到。来源不走进链接，链接和它里面的空文件夹都不列出来，不算。
    pub(super) fn lists_folder(&self, path: &str) -> bool {
        !is_unlisted_path(path)
            && Path::new(path)
                .ancestors()
                .filter_map(Path::to_str)
                .filter(|path| !path.is_empty())
                .all(|path| fs::symlink_metadata(self.at(path)).is_ok_and(|info| info.is_dir()))
    }

    /// 这条路径打得开，磁盘上记的却是另一种大小写：是改名以前的旧写法。
    pub(super) fn respelled(&self, path: &str) -> bool {
        if !self.local || !folds() {
            return false;
        }
        let real = fs::canonicalize(self.at(path));
        let (Ok(real), Ok(root)) = (real, fs::canonicalize(&self.root)) else {
            return false;
        };
        real.strip_prefix(root).is_ok_and(|real| {
            let real = real.to_string_lossy().replace('\\', "/");
            real != path && real.to_lowercase() == path.to_lowercase()
        })
    }

    fn at(&self, path: &str) -> PathBuf {
        #[cfg(test)]
        if folds() {
            return caseless::resolve(&self.root, path);
        }
        self.root.join(path)
    }
}

/// 这里的磁盘会不会不分大小写。
fn folds() -> bool {
    #[cfg(test)]
    if caseless::is_on() {
        return true;
    }
    NAMES_FOLD
}

/// 测试用：这个线程把磁盘当成不分大小写的来看。
#[cfg(test)]
pub(super) mod caseless {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        static ON: Cell<bool> = const { Cell::new(false) };
    }

    pub(in super::super) fn turn_on() {
        ON.with(|on| on.set(true));
    }

    pub(in super::super) fn is_on() -> bool {
        ON.with(Cell::get)
    }

    /// 逐段找，有一模一样的用它，没有就用只差大小写的。
    pub(in super::super) fn resolve(root: &Path, path: &str) -> PathBuf {
        path.split('/').fold(root.to_path_buf(), |folder, name| {
            let exact = folder.join(name);
            let entries = fs::read_dir(&folder).into_iter().flatten().flatten();
            let mut names = entries.map(|entry| entry.file_name());
            if exact.exists() {
                return exact;
            }
            let same = |other: &std::ffi::OsString| {
                other.to_string_lossy().to_lowercase() == name.to_lowercase()
            };
            names.find(same).map_or(exact, |other| folder.join(other))
        })
    }
}
