//! 链接着的文件：只在设计稿的文件夹和下面找，不去别处看。

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use crate::document::Link;

/// 最多往下找几层、看多少个文件。
const MAX_DEPTH: usize = 4;
const MAX_SEEN: usize = 20_000;

/// 链接的名字和文件里写的几种路径。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wanted {
    pub name: String,
    pub paths: Vec<String>,
}

impl Wanted {
    pub fn new(path: &str) -> Self {
        Self {
            name: last_part(path).to_string(),
            paths: vec![path.to_string()],
        }
    }
}

/// 路径的最后一段，两种斜杠都认。
fn last_part(path: &str) -> &str {
    let path = path.trim_end_matches(['/', '\\']);
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// 逐个去找。先照相对路径，再在文件夹里按名字找。
pub fn find(design: &Path, wanted: Vec<Wanted>) -> Vec<Link> {
    if wanted.is_empty() {
        return Vec::new();
    }
    let Some(folder) = design.parent() else {
        return Vec::new();
    };
    let mut around: Option<HashMap<String, PathBuf>> = None;
    let links = wanted.into_iter().map(|wanted| {
        let relative = wanted.paths.iter();
        let relative = relative.filter_map(|path| inside(folder, path)).next();
        let path = relative.or_else(|| {
            let around = around.get_or_insert_with(|| walk(folder));
            around.get(&wanted.name.to_lowercase()).cloned()
        });
        if path.is_none() {
            eprintln!("design link not found: {}", wanted.name);
        }
        Link {
            name: wanted.name,
            path,
        }
    });
    links.collect()
}

/// 相对路径指着文件夹里面真有的文件才算；带 `..` 的、绝对路径都不去看。
fn inside(folder: &Path, path: &str) -> Option<PathBuf> {
    let path = path.replace('\\', "/");
    let path = path.strip_prefix("./").unwrap_or(&path);
    let plain = !path.is_empty()
        && !path.contains(':')
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
    let path = folder.join(path);
    let folder = folder.canonicalize().ok()?;
    let found = plain && path.is_file() && path.canonicalize().ok()?.starts_with(folder);
    found.then_some(path)
}

/// 文件夹和下面几层里的文件，按小写的名字；同名的取最浅的。符号链接不跟。
fn walk(folder: &Path) -> HashMap<String, PathBuf> {
    let mut found = HashMap::new();
    let mut folders = vec![folder.to_path_buf()];
    let mut seen = 0;
    for _ in 0..=MAX_DEPTH {
        let mut deeper = Vec::new();
        for folder in &folders {
            let entries = match std::fs::read_dir(folder) {
                Ok(entries) => entries,
                Err(error) => {
                    eprintln!("design links: cannot list a folder: {error}");
                    continue;
                }
            };
            for entry in entries.flatten() {
                seen += 1;
                if seen > MAX_SEEN {
                    eprintln!("design links: too many files around, stopped looking");
                    return found;
                }
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    deeper.push(entry.path());
                } else if kind.is_file() {
                    let name = entry.file_name().to_string_lossy().to_lowercase();
                    found.entry(name).or_insert_with(|| entry.path());
                }
            }
        }
        folders = deeper;
    }
    found
}
