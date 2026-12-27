//! 目标文件夹里现在有什么。不覆盖的改名等共用的磁盘操作在 `operation/disk.rs`。

use super::*;
use crate::services::repository::operation::folded;

/// 一个文件夹里的一项。
#[derive(Debug, Clone)]
struct Listed {
    name: String,
    is_dir: bool,
}

/// 目标文件夹的内容，每个文件夹只读一遍磁盘。
///
/// 名字比较不分大小写：Windows 和 macOS 上只差大小写就是同一个文件，资源库也可能搬过去用，
/// 所以在分大小写的系统上也按同一套规则判断。
pub(super) struct DiskIndex {
    root: PathBuf,
    canonical_root: PathBuf,
    /// 文件夹（实际写法）→ 小写名字 → 同名的几项。不存在的文件夹是空的。
    folders: HashMap<String, HashMap<String, Vec<Listed>>>,
    /// 这一批要新建的文件夹：小写路径 → 第一次出现的写法。
    planned: HashMap<String, String>,
}

impl DiskIndex {
    pub(super) fn new(root: &Path) -> Result<Self, String> {
        Ok(Self {
            root: root.to_path_buf(),
            canonical_root: root.canonicalize().map_err(io_error)?,
            folders: HashMap::new(),
            planned: HashMap::new(),
        })
    }

    fn list(&mut self, folder: &str) -> Result<&HashMap<String, Vec<Listed>>, String> {
        if !self.folders.contains_key(folder) {
            let mut names = HashMap::<String, Vec<Listed>>::new();
            match fs::read_dir(self.root.join(folder)) {
                Ok(entries) => {
                    for entry in entries {
                        let entry = entry.map_err(io_error)?;
                        let name = entry.file_name().to_string_lossy().to_string();
                        // 跟着符号链接看它指向的是不是文件夹。
                        let is_dir = fs::metadata(entry.path())
                            .map(|metadata| metadata.is_dir())
                            .unwrap_or(false);
                        names
                            .entry(folded(&name))
                            .or_default()
                            .push(Listed { name, is_dir });
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(format!("读不了文件夹「{folder}」：{error}")),
            }
            self.folders.insert(folder.to_string(), names);
        }
        Ok(&self.folders[folder])
    }

    /// 把算出来的文件夹对到实际的写法上：已有的（不分大小写）用已有的，这一批里先出现的写法带着后面的走。
    /// 路上有同名文件，或者文件夹是指到资源库外面的链接时，返回原因。
    pub(super) fn resolve_folder(&mut self, names: &[String]) -> Result<String, String> {
        let mut current = String::new();
        for name in names {
            let wanted = join_relative_path(&current, name);
            let found = self.list(&current)?.get(&folded(name)).and_then(|items| {
                items
                    .iter()
                    .find(|item| item.is_dir && item.name == *name)
                    .or_else(|| items.iter().find(|item| item.is_dir))
                    .or_else(|| items.first())
                    .cloned()
            });
            current = match found {
                Some(item) if item.is_dir => {
                    let path = join_relative_path(&current, &item.name);
                    let inside = self
                        .root
                        .join(&path)
                        .canonicalize()
                        .is_ok_and(|real| real.starts_with(&self.canonical_root));
                    if !inside {
                        return Err(format!("「{path}」指到资源库外面，不能往里移动"));
                    }
                    path
                }
                Some(item) => {
                    let path = join_relative_path(&current, &item.name);
                    return Err(format!("「{path}」是文件，不能当文件夹"));
                }
                None => self
                    .planned
                    .entry(folded(&wanted))
                    .or_insert(wanted)
                    .clone(),
            };
        }
        Ok(current)
    }

    /// 占着这个位置的路径，不分大小写。
    pub(super) fn occupants(&mut self, folder: &str, name: &str) -> Result<Vec<String>, String> {
        Ok(self
            .list(folder)?
            .get(&folded(name))
            .into_iter()
            .flatten()
            .map(|item| join_relative_path(folder, &item.name))
            .collect())
    }
}
