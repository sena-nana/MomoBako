//! 替宿主打开文件的插件往哪里写：插件数据目录下的临时文件夹，宿主定名字，用完整个删掉。取页和文字书共用。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::file_call::FileFailure;

/// 一个文件最多这么大。
const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;

static NEXT: AtomicU64 = AtomicU64::new(1);

/// 一个临时文件夹，不用了整个删掉。
pub(super) struct WorkFolder(PathBuf);

impl WorkFolder {
    pub(super) fn create(parent: &Path) -> Result<Self, String> {
        let folder = parent.join(format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&folder).map_err(|error| format!("临时目录建不了：{error}"))?;
        Ok(Self(folder))
    }

    pub(super) fn file(&self, name: impl ToString) -> PathBuf {
        self.0.join(name.to_string())
    }
}

impl Drop for WorkFolder {
    fn drop(&mut self) {
        remove_folder(&self.0);
    }
}

pub(super) fn remove_folder(folder: &Path) {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => crate::app_log!(
            "warn",
            "plugin",
            "bookFilesLeft",
            "看书用的临时文件清不掉。",
            serde_json::json!({
                "path": folder.display().to_string(),
                "error": error.to_string(),
            })
        ),
        _ => {}
    }
}

pub(super) fn path_text(path: &Path) -> Result<&str, FileFailure> {
    path.to_str()
        .ok_or_else(|| FileFailure::Host("文件路径里有不能交给插件的字符".into()))
}

/// 插件写了没有，大小合不合适。`what` 是写给用户看的名字。
pub(super) fn check_file(file: &Path, what: &str) -> Result<(), String> {
    let size = fs::metadata(file)
        .map_err(|_| format!("插件没有写出{what}"))?
        .len();
    if size > MAX_FILE_BYTES {
        return Err(format!("{what}太大：{size} 字节"));
    }
    Ok(())
}
