//! 压缩包里的文件名：分卷算哪种格式，包里写的路径怎么变成能放进任何系统的文件名。

use std::collections::{HashMap, HashSet};

/// 一个名字最多这么多字节，比各系统的上限小一点，留给改名用。
const MAX_NAME_BYTES: usize = 200;
const RESERVED: &[&str] = &["con", "prn", "aux", "nul"];

/// 一个文件名算哪种压缩包，小写。分卷 `a.7z.001` 看里面那一段，`a.r00` 是 RAR，`a.z01` 是 ZIP。
pub(super) fn archive_extension(name: &str) -> String {
    let name = name.to_lowercase();
    let mut parts = name.rsplit('.');
    let last = parts.next().unwrap_or_default();
    let numbered = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    if last.len() >= 2 && numbered(last) {
        return parts.next().unwrap_or_default().to_string();
    }
    if last.len() == 3 && numbered(&last[1..]) {
        match last.as_bytes()[0] {
            b'r' => return "rar".to_string(),
            b'z' => return "zip".to_string(),
            _ => {}
        }
    }
    last.to_string()
}

/// 把包里的一批路径（和它是不是文件夹）换成能用的：去掉各系统不收的字符和名字，重名的加编号。次序不变。
///
/// 先把文件夹都定下来，再放文件：和文件夹同名的文件改名，不然取出来时一个会盖住另一个。大小写不同也算重名，
/// Windows 上它们是同一个文件；文件夹这样重名的合在一起。
pub(super) fn unique_paths<'a>(entries: impl Iterator<Item = (&'a str, bool)>) -> Vec<String> {
    let cleaned = entries
        .map(|(path, directory)| (clean_path(path), directory))
        .collect::<Vec<_>>();
    // 小写的文件夹路径 -> 第一次见到的写法。
    let mut folders = HashMap::<String, String>::new();
    for (path, directory) in &cleaned {
        let ends = path.match_indices('/').map(|(at, _)| at);
        let ends = ends.chain(directory.then_some(path.len()));
        for end in ends {
            let folder = &path[..end];
            folders
                .entry(folder.to_lowercase())
                .or_insert_with(|| folder.to_string());
        }
    }
    let known = |folder: &str| folders.get(&folder.to_lowercase()).cloned();
    let mut used = HashSet::new();
    let mut next = HashMap::<String, usize>::new();
    cleaned
        .into_iter()
        .map(|(path, directory)| {
            if directory {
                return known(&path).unwrap_or(path);
            }
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", &path));
            let folder = known(folder).map_or(String::new(), |folder| format!("{folder}/"));
            let (stem, end) = match name.rfind('.').filter(|at| *at > 0) {
                Some(at) => name.split_at(at),
                None => (name, ""),
            };
            let mut unique = format!("{folder}{name}");
            // 从这个名字上次编到的号接着往下数，几十万个同名的也不慢。
            let number = next.entry(unique.to_lowercase()).or_insert(2);
            while folders.contains_key(&unique.to_lowercase())
                || !used.insert(unique.to_lowercase())
            {
                unique = format!("{folder}{stem} ({number}){end}");
                *number += 1;
            }
            unique
        })
        .collect()
}

fn clean_path(path: &str) -> String {
    let parts = path.split(['/', '\\']).filter(|part| !part.is_empty());
    let parts = parts.filter(|part| *part != ".").map(clean_name);
    parts.collect::<Vec<_>>().join("/")
}

/// 一段名字换成任何系统都收的。资源库自己用的文件夹名也不能占。
fn clean_name(name: &str) -> String {
    let replaced = name.chars().map(|ch| match ch {
        '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
        ch if ch.is_control() => '_',
        ch => ch,
    });
    let replaced = replaced.collect::<String>();
    let name = replaced.trim_end_matches(['.', ' ']).trim_start();
    let (stem, end) = match name
        .rfind('.')
        .filter(|at| *at > 0 && name.len() - at <= 20)
    {
        Some(at) => name.split_at(at),
        None => (name, ""),
    };
    let mut room = MAX_NAME_BYTES.saturating_sub(end.len()).min(stem.len());
    while !stem.is_char_boundary(room) {
        room -= 1;
    }
    let base = stem.split('.').next().unwrap_or_default().to_lowercase();
    let port = base
        .strip_prefix("com")
        .or_else(|| base.strip_prefix("lpt"))
        .is_some_and(|number| {
            number.len() == 1 && number.bytes().all(|byte| byte.is_ascii_digit())
        });
    let taken = RESERVED.contains(&&*base) || port || is_library_folder(name);
    format!(
        "{}{}{end}",
        if name.is_empty() || taken { "_" } else { "" },
        &stem[..room]
    )
}

fn is_library_folder(name: &str) -> bool {
    crate::services::repository::is_internal_repository_dir(&name.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes_are_the_format_they_split() {
        let cases = [
            ("a.7z", "7z"),
            ("A.ZIP", "zip"),
            ("a.7z.001", "7z"),
            ("a.part2.rar", "rar"),
            ("a.r00", "rar"),
            ("a.z01", "zip"),
            ("a.tar.gz", "gz"),
            ("zip", "zip"),
            ("a.mp3", "mp3"),
        ];
        for (name, extension) in cases {
            assert_eq!(archive_extension(name), extension, "{name}");
        }
    }

    #[test]
    fn names_become_safe_and_unique() {
        let paths = [
            ("a/b.png", false),
            ("A/B.png", false),
            ("a/b.png", false),
            ("说明:1?.txt", false),
            ("aux.txt", false),
            ("x", false),
            ("x/y", false),
            ("../../etc/passwd", false),
            (".momo/state.db", false),
            ("空的 /", true),
            ("尾巴. ", false),
        ];
        assert_eq!(
            unique_paths(paths.into_iter()),
            [
                "a/b.png",
                "a/B (2).png",
                "a/b (3).png",
                "说明_1_.txt",
                "_aux.txt",
                "x (2)",
                "x/y",
                "_/_/etc/passwd",
                "_.momo/state.db",
                "空的",
                "尾巴",
            ]
        );
        // 二十万个同名的也很快编完。
        let same = unique_paths((0..200_000).map(|_| ("x.txt", false)));
        assert_eq!(same.last().map(String::as_str), Some("x (200000).txt"));
        let long = clean_name(&format!("{}.png", "长".repeat(200)));
        assert!(long.len() <= MAX_NAME_BYTES && long.ends_with("长.png"));
    }
}
