//! 直接读 `.git`，不调用 git 程序：现在在哪个分支，最近一次提交说了什么、什么时候。

use std::path::{Path, PathBuf};

use momobako_mutsuki_plugin_sdk::disk;
use serde::Serialize;

use super::pack;
use crate::facts::utc;
use crate::source::{find, read_capped, small_file};
use crate::text::short;

/// 分支引用着引用时最多跟这么多层。
const MAX_HOPS: usize = 5;
const MAX_PACKED_REFS: u64 = 64 * 1024 * 1024;
/// 一个对象解开最多这么大；提交说明远到不了。
pub const MAX_OBJECT: u64 = 16 * 1024 * 1024;
const MAX_MESSAGE: usize = 200;

#[derive(Debug, PartialEq, Serialize)]
pub struct Commit {
    pub message: String,
    pub branch: String,
    pub at: String,
}

struct Repository {
    /// 这个工作区自己的，`HEAD` 在这里。
    own: PathBuf,
    /// 几个工作区共用的，对象和分支在这里。
    shared: PathBuf,
}

fn line(path: &Path) -> Option<String> {
    let bytes = small_file(path, 64 * 1024).ok()?;
    let text = String::from_utf8_lossy(&bytes).trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// `written` 是仓库里写的位置。网络共享和设备路径一碰就会连出去，不跟。
pub fn beside(base: &Path, written: &str) -> Option<PathBuf> {
    let slash = |at: usize| matches!(written.as_bytes().get(at), Some(b'/' | b'\\'));
    if written.is_empty() || (slash(0) && slash(1)) {
        eprintln!("git location skipped: {written}");
        return None;
    }
    Some(base.join(written))
}

impl Repository {
    /// 子模块和附加工作区的 `.git` 是一个文件，写着真正的位置。
    fn open(root: &Path) -> Option<Self> {
        let place = root.join(".git");
        let own = if disk::is_dir(&place) {
            place
        } else {
            let to = line(&place)?;
            beside(root, to.strip_prefix("gitdir:")?.trim())?
        };
        let shared = match line(&own.join("commondir")) {
            Some(to) => Some(beside(&own, &to)?),
            None => None,
        };
        Some(Self {
            shared: shared.unwrap_or_else(|| own.clone()),
            own,
        })
    }

    /// 一个引用现在指向哪次提交。
    fn resolve(&self, name: &str) -> Option<String> {
        let mut name = name.to_string();
        for _ in 0..MAX_HOPS {
            // 名字是从仓库里读来的，不能让它走出去。
            if name.split('/').any(|part| part.is_empty() || part == "..") || name.contains('\\') {
                return None;
            }
            let written = line(&self.own.join(&name)).or_else(|| line(&self.shared.join(&name)));
            match written {
                Some(text) => match text.strip_prefix("ref:") {
                    Some(next) => name = next.trim().to_string(),
                    None => return is_id(&text).then_some(text),
                },
                None => return self.packed(&name),
            }
        }
        None
    }

    /// 收在一起的引用，一行一个。
    fn packed(&self, name: &str) -> Option<String> {
        let bytes = small_file(&self.shared.join("packed-refs"), MAX_PACKED_REFS).ok()?;
        let text = String::from_utf8_lossy(&bytes);
        let mut rows = text.lines().filter_map(|line| line.split_once(' '));
        let (id, _) = rows.find(|(_, own)| own.trim() == name)?;
        is_id(id).then(|| id.to_string())
    }

    /// 放对象的几个文件夹：自己的，和借用的别的仓库的。
    fn stores(&self) -> Vec<PathBuf> {
        let own = self.shared.join("objects");
        let borrowed = line(&own.join("info/alternates")).unwrap_or_default();
        let borrowed = borrowed.lines().take(8);
        let borrowed = borrowed.filter_map(|path| beside(&own, path.trim()));
        std::iter::once(own.clone()).chain(borrowed).collect()
    }

    fn commit(&self, id: &str) -> Result<Vec<u8>, String> {
        for store in self.stores() {
            let loose = store.join(&id[..2]).join(&id[2..]);
            if disk::is_file(&loose) {
                let packed = small_file(&loose, MAX_OBJECT)?;
                let plain = read_capped(flate2::read::ZlibDecoder::new(&packed[..]), MAX_OBJECT)?;
                let head = plain
                    .iter()
                    .position(|byte| *byte == 0)
                    .ok_or("提交不完整")?;
                if !plain.starts_with(b"commit ") {
                    return Err("指向的不是一次提交".into());
                }
                return Ok(plain[head + 1..].to_vec());
            }
            if let Some(found) = pack::find(&store.join("pack"), id)? {
                return Ok(found);
            }
        }
        Err("找不到最近的提交".into())
    }
}

/// 40 位是 SHA-1 的仓库，64 位是 SHA-256 的。
fn is_id(text: &str) -> bool {
    [40, 64].contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// 最近一次提交；不是仓库、还没有提交的没有。
pub fn latest(root: &Path) -> Option<Commit> {
    let repository = Repository::open(root)?;
    let head = line(&repository.own.join("HEAD"))?;
    let (id, branch) = match head.strip_prefix("ref:") {
        Some(name) => {
            let name = name.trim();
            let branch = name.strip_prefix("refs/heads/").unwrap_or(name);
            (repository.resolve(name)?, branch.to_string())
        }
        // 没在任何分支上，写提交号的开头。
        None => (is_id(&head).then(|| head.clone())?, head[..7].to_string()),
    };
    match repository.commit(&id.to_lowercase()) {
        Ok(commit) => read(&commit, branch),
        Err(error) => {
            eprintln!("last commit not read {}: {error}", root.display());
            None
        }
    }
}

fn read(commit: &[u8], branch: String) -> Option<Commit> {
    let end = find(commit, b"\n\n")?;
    let head = String::from_utf8_lossy(&commit[..end]).into_owned();
    let committer = head
        .lines()
        .find_map(|line| line.strip_prefix("committer "))?;
    // 末尾两项是 Unix 秒和时区。
    let seconds: i64 = committer.rsplit(' ').nth(1)?.parse().ok()?;
    let message = crate::text::decode(&commit[end + 2..]);
    let first = message
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default();
    // 年份超过四位的时间写不成标准格式。
    let seconds = Some(seconds).filter(|seconds| (0..253_402_300_800).contains(seconds))?;
    Some(Commit {
        message: short(first, MAX_MESSAGE),
        branch: short(&branch, MAX_MESSAGE),
        at: utc(seconds),
    })
}
