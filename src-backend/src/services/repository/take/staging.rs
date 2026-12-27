//! 取用的暂存目录：下载回来的、转好格式的先放这里。
//!
//! 导出用完就删。交给剪贴板、拖放和别的软件的不知道对方什么时候读完，留着：启动时清掉放了一天的，
//! 平时超过总量就从最早的删起。

use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

/// 暂存总共最多这么大，一次取用也不能超过它。
pub(super) const LIMIT: u64 = 4 * 1024 * 1024 * 1024;
/// 上次运行留下的，放过这么久才删：退出以后可能还要粘贴。
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);

static NEXT: AtomicU64 = AtomicU64::new(1);

fn root(service_root: &Path) -> PathBuf {
    service_root.join("take")
}

/// 一次取用的暂存文件夹。没说留下就整个删掉。
pub(super) struct Staging {
    folder: PathBuf,
    limit: u64,
    files: std::cell::Cell<u64>,
    kept: std::cell::Cell<bool>,
}

impl Staging {
    pub(super) fn create(service_root: &Path, limit: u64) -> Result<Self, String> {
        let root = root(service_root);
        // 先给这一次腾地方，只留下一半，这样备好的不会马上又被清掉。
        trim(&root, limit / 2);
        let started = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let folder = root.join(format!(
            "{started}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&folder).map_err(|error| format!("暂存目录建不了：{error}"))?;
        Ok(Self {
            folder,
            limit,
            files: Default::default(),
            kept: Default::default(),
        })
    }

    pub(super) fn path(&self) -> &Path {
        &self.folder
    }

    /// 还没有用过的临时文件名。
    pub(super) fn work_file(&self) -> Result<PathBuf, String> {
        self.next_place("work")
    }

    /// 给一次下载单独建一个文件夹。
    pub(super) fn download_folder(&self) -> Result<PathBuf, String> {
        let folder = self.next_place("get")?;
        fs::create_dir_all(&folder).map_err(|error| format!("暂存目录建不了：{error}"))?;
        Ok(folder)
    }

    fn next_place(&self, kind: &str) -> Result<PathBuf, String> {
        self.files.set(self.files.get() + 1);
        Ok(self.folder.join(format!("{kind}-{}", self.files.get())))
    }

    /// 备好的东西超过上限时停下。
    pub(super) fn check_size(&self) -> Result<(), String> {
        let size = folder_size(&self.folder);
        if size > self.limit {
            return Err(format!(
                "要备的文件超过 {}，太大了。请直接导出到文件夹。",
                size_text(self.limit)
            ));
        }
        Ok(())
    }

    /// 交给别人读，先不删。
    pub(super) fn keep(&self) {
        self.kept.set(true);
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.kept.get() {
            remove(&self.folder);
        }
    }
}

/// 启动时清掉放久了的，只在还没有取用时做。
pub(crate) fn clear_staging(service_root: &Path) {
    let old = SystemTime::now().checked_sub(KEPT);
    for (folder, made) in folders(&root(service_root)) {
        if old.is_some_and(|old| made < old) {
            remove(&folder);
        }
    }
}

/// 从最早的删起，直到不超过 `limit`。
pub(super) fn trim(root: &Path, limit: u64) {
    let mut found = folders(root);
    found.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| right.0.cmp(&left.0)));
    let mut total = 0_u64;
    for (folder, _) in found {
        total = total.saturating_add(folder_size(&folder));
        if total > limit {
            remove(&folder);
        }
    }
}

fn folders(root: &Path) -> Vec<(PathBuf, SystemTime)> {
    let entries = fs::read_dir(root).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| {
            let info = entry.metadata().ok()?;
            let made = info.modified().ok()?;
            info.is_dir().then(|| (entry.path(), made))
        })
        .collect()
}

fn folder_size(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let sizes = entries.map(|entry| match entry.metadata() {
        Ok(info) if info.is_dir() => folder_size(&entry.path()),
        Ok(info) => info.len(),
        Err(_) => 0,
    });
    sizes.sum()
}

fn remove(folder: &Path) {
    if let Err(error) = fs::remove_dir_all(folder) {
        crate::app_log!(
            "warn",
            "take",
            "stagingLeft",
            "取用的暂存文件清不掉。",
            serde_json::json!({
                "path": folder.display().to_string(),
                "error": error.to_string(),
            })
        );
    }
}
