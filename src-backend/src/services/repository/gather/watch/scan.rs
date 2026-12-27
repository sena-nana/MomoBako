//! 盯着的文件夹里哪些要收：隐藏的、没下载完的、别的软件的临时文件、别的资源库都不算，链接也不跟。

use super::nesting::is_library;
use super::*;

/// 下载软件给没下载完的加的尾巴。旁边有一个「自己的名字加尾巴」的，那个文件也还没下载完。
const UNFINISHED: [&str; 18] = [
    ".part",
    ".partial",
    ".crdownload",
    ".download",
    ".opdownload",
    ".downloading",
    ".filepart",
    ".aria2",
    ".!qb",
    ".!ut",
    ".!bt",
    ".bc!",
    ".td",
    ".td.cfg",
    ".xltd",
    ".xltd.cfg",
    ".ytdl",
    ".tmp",
];

/// 旁边那一份这么久没动过，是以前剩下的，不再等它。
const LEFT_BEHIND: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// 去掉没下载完的尾巴，剩下它下载完以后的名字。没有尾巴的是空的。
fn without_ending(name: &str) -> Option<&str> {
    let ending = UNFINISHED.iter().find(|ending| {
        let start = name.len().checked_sub(ending.len());
        start
            .and_then(|start| name.get(start..))
            .is_some_and(|end| end.eq_ignore_ascii_case(ending))
    })?;
    Some(&name[..name.len() - ending.len()])
}

/// 过一会儿就没了，或者本来就不给人看的。
fn is_passing(name: &str) -> bool {
    name.starts_with('.')
        || name.starts_with("~$")
        || ["thumbs.db", "desktop.ini"]
            .iter()
            .any(|one| name.eq_ignore_ascii_case(one))
        || without_ending(name).is_some()
        || is_unlisted_name(name)
}

/// 文件夹里（连同下级）现在有哪些要收的文件。
pub(super) fn files_in(
    folder: &Path,
    stop: &dyn CancellationCheck,
) -> Result<Vec<(PathBuf, Stamp)>, String> {
    let mut files = Vec::new();
    let mut folders = Vec::new();
    list(folder, &mut files, &mut folders).map_err(io_error)?;
    while let Some(folder) = folders.pop() {
        stop.checkpoint()?;
        if let Err(error) = list(&folder, &mut files, &mut folders) {
            log(
                "warn",
                "watchReadFailed",
                "盯着的文件夹里有一处读不了。",
                serde_json::json!({ "error": error.to_string() }),
            );
        }
    }
    files.sort();
    Ok(files)
}

/// 只列这一层。
fn list(
    folder: &Path,
    files: &mut Vec<(PathBuf, Stamp)>,
    folders: &mut Vec<PathBuf>,
) -> std::io::Result<()> {
    if is_library(folder) {
        return Ok(());
    }
    let entries = fs::read_dir(folder)?.flatten().collect::<Vec<_>>();
    let names = entries
        .iter()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let unfinished = entries
        .iter()
        .zip(&names)
        .filter_map(|(entry, name)| Some((entry, without_ending(name)?)))
        .filter(|(entry, _)| !is_left_behind(entry.metadata()))
        .map(|(_, name)| operation::folded(name))
        .collect::<HashSet<_>>();
    for (entry, name) in entries.iter().zip(&names) {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if is_passing(name) {
            continue;
        }
        if kind.is_dir() {
            folders.push(entry.path());
        } else if kind.is_file() && !unfinished.contains(&operation::folded(name)) {
            // 列出来以后刚好没了的，下次就看不到了。
            if let Ok(stamp) = operation::file_stamp(&entry.path()) {
                files.push((entry.path(), stamp));
            }
        }
    }
    Ok(())
}

/// 只看 `source` 里的这一处：一个文件，或者一个文件夹里的全部。不在了、不该收的什么也没有。
pub(super) fn files_at(
    source: &Path,
    path: &Path,
    stop: &dyn CancellationCheck,
) -> Vec<(PathBuf, Stamp)> {
    let mut path = path.to_path_buf();
    // 没下载完的那个没了，就轮到下载完的。
    if let Some(name) = path.file_name().map(|name| name.to_string_lossy()) {
        if let Some(finished) = without_ending(&name).map(str::to_string) {
            path = path.with_file_name(finished);
        }
    }
    let Ok(inside) = path.strip_prefix(source) else {
        return Vec::new();
    };
    let mut at = source.to_path_buf();
    for part in inside.components() {
        // 上级是链接、是别的资源库的都不看。
        let reachable = fs::symlink_metadata(&at).is_ok_and(|kind| kind.is_dir());
        let hidden = is_passing(&part.as_os_str().to_string_lossy());
        if (at != source && !reachable) || hidden || is_library(&at) {
            return Vec::new();
        }
        at.push(part);
    }
    match fs::symlink_metadata(&path) {
        Ok(kind) if kind.is_dir() => files_in(&path, stop).unwrap_or_default(),
        Ok(kind) if kind.is_file() && !is_unfinished(&path) => operation::file_stamp(&path)
            .map(|stamp| vec![(path, stamp)])
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// 旁边还有它没下载完的那一份。
fn is_unfinished(path: &Path) -> bool {
    UNFINISHED.iter().any(|ending| {
        let mut name = path.as_os_str().to_os_string();
        name.push(ending);
        let companion = fs::symlink_metadata(Path::new(&name));
        companion.is_ok() && !is_left_behind(companion)
    })
}

/// 很久没动过了。看不到时间的不算，接着等。
fn is_left_behind(companion: std::io::Result<fs::Metadata>) -> bool {
    let modified = companion.and_then(|companion| companion.modified());
    modified.is_ok_and(|at| at.elapsed().is_ok_and(|age| age > LEFT_BEHIND))
}

/// 有别的程序正开着它写。Windows 上用「不许别人写」的方式打开一次就知道；别的系统问不出来，靠它一直没变。
pub(super) fn is_being_written(path: &Path) -> bool {
    #[cfg(test)]
    if test_support::is_busy(path) {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        const ERROR_SHARING_VIOLATION: i32 = 32;
        let opened = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path);
        // 别的错误收的时候会说。
        return opened.is_err_and(|error| error.raw_os_error() == Some(ERROR_SHARING_VIOLATION));
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unfinished_downloads_and_their_companions_wait() {
        for name in [
            "a.zip.part",
            "A.ZIP.CRDOWNLOAD",
            "电影.mkv.!qB",
            "a.!ut",
            "a.xltd",
            "a.bt.td",
            "a.downloading",
            "a.zip.aria2",
            "a.filepart",
            "~$表.xlsx",
            ".隐藏",
        ] {
            assert!(is_passing(name), "{name}");
        }
        for name in ["a.zip", "part", "猫", "a.partly.png"] {
            assert!(!is_passing(name), "{name}");
        }

        let root = test_support::unique_temp_dir("watch-scan");
        for name in [
            "好了.zip",
            "没好.zip",
            "没好.zip.aria2",
            "夹/没好.bin",
            "夹/没好.bin.PART",
        ] {
            let path = root.join(name);
            fs::create_dir_all(path.parent().expect("parent")).expect("folder");
            fs::write(path, name).expect("file");
        }
        fs::create_dir_all(root.join("别的库/.momo")).expect("library");
        fs::write(root.join("别的库/图.png"), "图").expect("file");
        let names = |files: Vec<(PathBuf, Stamp)>| {
            let files = files.into_iter();
            files.map(|(path, _)| path).collect::<Vec<_>>()
        };
        assert_eq!(
            names(files_in(&root, &NeverCancelled).expect("list")),
            [root.join("好了.zip")]
        );
        for path in ["没好.zip", "没好.zip.aria2", "别的库/图.png", "没有"] {
            let found = files_at(&root, &root.join(path), &NeverCancelled);
            assert!(found.is_empty(), "{path}");
        }
        // 尾巴没了，按那个没了的名字也找得到下载完的。
        fs::remove_file(root.join("没好.zip.aria2")).expect("done");
        let companion = root.join("没好.zip.aria2");
        let found = || names(files_at(&root, &companion, &NeverCancelled));
        assert_eq!(found(), [root.join("没好.zip")]);
        // 旁边那份是很久以前剩下的，不等了；最近还动过的接着等。
        for (days, waits) in [(1, true), (8, false)] {
            let file = File::create(root.join("没好.zip.part")).expect("left");
            let day = Duration::from_secs(24 * 60 * 60);
            file.set_modified(SystemTime::now() - day * days)
                .expect("time");
            assert_eq!(found().is_empty(), waits, "{days}");
            let listed = names(files_in(&root, &NeverCancelled).expect("list"));
            assert_eq!(listed.contains(&root.join("没好.zip")), !waits, "{days}");
        }
        fs::remove_dir_all(root).expect("cleanup");
    }
}
