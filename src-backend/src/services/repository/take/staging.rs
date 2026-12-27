//! 取用的暂存目录：下载回来的、从压缩包里取出来的和转好格式的先放这里。
//!
//! 真要写东西时才建，也才腾地方。导出用完就删。交给剪贴板、拖放和别的软件的不知道对方什么时候读完，留着：
//! 启动时清掉放了一天的，平时超过总量就从最早的删起。正在用的、刚交出去的和最近的一份不在腾地方时删。
//!
//! 从有密码的压缩包里取出来的是明文，不留那么久：交出去一小时后删，退出和启动时也全部删掉。文件夹里放一个
//! 记号，程序没正常退出时下次也认得出来。

use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::MutexGuard;
use std::time::Instant;

/// 暂存总共最多这么大，备给剪贴板和别的软件的一次也不能超过它。
pub(super) const LIMIT: u64 = 4 * 1024 * 1024 * 1024;
/// 上次运行留下的，放过这么久才删：退出以后可能还要粘贴。
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);
/// 从有密码的压缩包里取出来的只留这么久。
const SECRET_KEPT: Duration = Duration::from_secs(60 * 60);
/// 刚交出去的，对方多半还在读。
const HANDED: Duration = Duration::from_secs(10 * 60);
/// 有密码的记号，和备好的东西不会重名。
const SECRET_MARK: &str = "secret";

static NEXT: AtomicU64 = AtomicU64::new(1);
/// 这次运行里还动不得的暂存文件夹。
static IN_USE: Mutex<BTreeMap<PathBuf, Use>> = Mutex::new(BTreeMap::new());

#[derive(Clone, Copy)]
enum Use {
    Working,
    Handed(Instant),
}

impl Use {
    fn busy(self) -> bool {
        match self {
            Self::Working => true,
            Self::Handed(at) => at.elapsed() < HANDED,
        }
    }
}

/// 登记表里只有几条路径，别处 panic 过也还能用。
fn in_use() -> MutexGuard<'static, BTreeMap<PathBuf, Use>> {
    IN_USE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn root(service_root: &Path) -> PathBuf {
    service_root.join("take")
}

/// 一次取用的暂存文件夹。没说留下就整个删掉。
pub(super) struct Staging {
    root: PathBuf,
    folder: PathBuf,
    limit: u64,
    made: std::cell::Cell<bool>,
    files: std::cell::Cell<u64>,
    used: std::cell::Cell<u64>,
    kept: std::cell::Cell<bool>,
    secret: std::cell::Cell<bool>,
}

impl Staging {
    /// 只定好位置，不碰磁盘。
    pub(super) fn new(service_root: &Path, limit: u64) -> Self {
        let root = root(service_root);
        let started = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let folder = root.join(format!(
            "{started}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        Self {
            root,
            folder,
            limit,
            made: Default::default(),
            files: Default::default(),
            used: Default::default(),
            kept: Default::default(),
            secret: Default::default(),
        }
    }

    /// 第一次要写东西：腾地方，再建文件夹。先登记，别的取用腾地方时就不会删它。
    fn prepare(&self) -> Result<(), String> {
        if self.made.get() {
            return Ok(());
        }
        trim(&self.root, self.limit / 2);
        in_use().insert(self.folder.clone(), Use::Working);
        self.made.set(true);
        fs::create_dir_all(&self.folder).map_err(cannot_make)?;
        if self.secret.get() {
            self.write_mark()?;
        }
        Ok(())
    }

    /// 里面会有从加密的压缩包里取出来的东西。
    pub(super) fn mark_secret(&self) -> Result<(), String> {
        if !self.secret.replace(true) && self.made.get() {
            self.write_mark()?;
        }
        Ok(())
    }

    fn write_mark(&self) -> Result<(), String> {
        fs::write(self.folder.join(SECRET_MARK), b"").map_err(cannot_make)
    }

    pub(super) fn path(&self) -> &Path {
        &self.folder
    }

    /// 还没有用过的临时文件名。
    pub(super) fn work_file(&self) -> Result<PathBuf, String> {
        self.next_place("work")
    }

    /// 还没有用过的空文件夹。
    pub(super) fn work_folder(&self) -> Result<PathBuf, String> {
        let folder = self.next_place("get")?;
        fs::create_dir_all(&folder).map_err(cannot_make)?;
        Ok(folder)
    }

    fn next_place(&self, kind: &str) -> Result<PathBuf, String> {
        self.prepare()?;
        self.files.set(self.files.get() + 1);
        Ok(self.folder.join(format!("{kind}-{}", self.files.get())))
    }

    /// 还要往里写 `more` 字节，一共超过上限时停下。
    pub(super) fn check_size(&self, more: u64) -> Result<(), String> {
        if self.used.get().saturating_add(more) > self.limit {
            return Err(format!(
                "要备的文件超过 {}，太大了。请改用导出，放到一个文件夹里。",
                size_text(self.limit)
            ));
        }
        Ok(())
    }

    /// 记下又放进来 `more` 字节。
    pub(super) fn grow(&self, more: u64) -> Result<(), String> {
        self.check_size(more)?;
        self.used.set(self.used.get() + more);
        Ok(())
    }

    /// 这个文件是不是备在这里的。
    pub(super) fn holds(&self, file: &str) -> bool {
        Path::new(file).starts_with(&self.folder)
    }

    /// 交给别人读，先不删。
    pub(super) fn keep(&self) {
        self.kept.set(true);
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.made.get() {
            return;
        }
        if !self.kept.get() {
            remove(&self.folder);
            in_use().remove(&self.folder);
            return;
        }
        in_use().insert(self.folder.clone(), Use::Handed(Instant::now()));
        if self.secret.get() {
            expire(self.folder.clone());
        }
    }
}

/// 到时间就删掉有密码的。线程随程序结束，那时另有一次清理。
fn expire(folder: PathBuf) {
    let place = folder.clone();
    let started = std::thread::Builder::new()
        .name("take-secret".to_string())
        .spawn(move || {
            std::thread::sleep(SECRET_KEPT);
            remove(&place);
            in_use().remove(&place);
        });
    if let Err(error) = started {
        crate::app_log!(
            "warn",
            "take",
            "expiryNotStarted",
            "加密压缩包里取出来的文件不能按时清掉，退出时再清。",
            serde_json::json!({
                "path": folder.display().to_string(),
                "error": error.to_string(),
            })
        );
    }
}

/// 启动时清掉放久了的和有密码的，只在还没有取用时做。
pub(crate) fn clear_staging(service_root: &Path) {
    let old = SystemTime::now().checked_sub(KEPT);
    for (folder, made) in folders(&root(service_root)) {
        if is_secret(&folder) || old.is_some_and(|old| made < old) {
            remove(&folder);
        }
    }
}

/// 退出时清掉有密码的，明文不留在磁盘上。
pub(crate) fn clear_secret_staging(service_root: &Path) {
    let found = folders(&root(service_root));
    for (folder, _) in found.into_iter().filter(|(folder, _)| is_secret(folder)) {
        remove(&folder);
    }
}

fn is_secret(folder: &Path) -> bool {
    folder.join(SECRET_MARK).exists()
}

/// 从最早的删起，直到不超过 `limit`。正在用的、刚交出去的不删；最近交出去的一份再大也留着，不然一件大东西
/// 刚备好就没了。
fn trim(root: &Path, limit: u64) {
    let mut found = folders(root);
    found.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| right.0.cmp(&left.0)));
    let uses = in_use().clone();
    let mut total = 0_u64;
    let mut latest = true;
    for (folder, _) in found {
        let used = uses.get(&folder).copied();
        let working = matches!(used, Some(Use::Working));
        let spared = used.is_some_and(Use::busy) || (latest && !working);
        latest &= working;
        total = total.saturating_add(folder_size(&folder));
        if total > limit && !spared {
            remove(&folder);
            in_use().remove(&folder);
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

fn cannot_make(error: std::io::Error) -> String {
    format!("暂存目录建不了：{error}")
}

/// 删掉一个暂存文件夹，已经没了也算成。
pub(super) fn remove(folder: &Path) {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => crate::app_log!(
            "warn",
            "take",
            "stagingLeft",
            "取用的暂存文件清不掉。",
            serde_json::json!({
                "path": folder.display().to_string(),
                "error": error.to_string(),
            })
        ),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::repository::test_support::unique_temp_dir;

    /// 备好 `bytes` 字节。
    fn put(root: &Path, bytes: usize) -> Staging {
        let staging = Staging::new(root, 100);
        fs::write(staging.work_file().unwrap(), vec![0; bytes]).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        staging
    }

    fn hand_out(root: &Path, bytes: usize) -> PathBuf {
        let staging = put(root, bytes);
        staging.keep();
        staging.path().to_path_buf()
    }

    /// 装作早就交出去了。
    fn long_ago(folder: &Path) {
        in_use().remove(folder);
    }

    #[test]
    fn only_idle_older_files_make_room() {
        let root = unique_temp_dir("take-trim");
        let old = hand_out(&root, 30);
        let working = put(&root, 40);
        let fresh = hand_out(&root, 40);
        drop(put(&root, 1));
        assert!(old.is_dir() && fresh.is_dir(), "刚交出去的不删");
        assert!(working.path().is_dir(), "正在备的不删");
        long_ago(&old);
        // 不写暂存的取用不腾地方。
        drop(Staging::new(&root, 100));
        assert!(old.is_dir());
        drop(put(&root, 1));
        assert!(!old.exists() && fresh.is_dir() && working.path().is_dir());
        // 一件就超过一半的，还是最近的一份时留着。
        long_ago(&fresh);
        let big = hand_out(&root, 90);
        long_ago(&big);
        drop(put(&root, 1));
        assert!(!fresh.exists() && big.is_dir());
        drop(working);
        let staging = Staging::new(&root, 100);
        assert!(staging.grow(60).is_ok() && staging.grow(41).is_err());
        assert!(staging.check_size(40).is_ok());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn secret_files_do_not_outlive_the_run() {
        let root = unique_temp_dir("take-secret");
        let open = hand_out(&root, 1);
        let staging = put(&root, 1);
        staging.mark_secret().unwrap();
        staging.keep();
        let secret = staging.path().to_path_buf();
        drop(staging);
        clear_secret_staging(&root);
        assert!(open.is_dir() && !secret.exists());

        // 没正常退出：启动时认得记号。没有密码的放一天。
        fs::create_dir_all(&secret).unwrap();
        fs::write(secret.join(SECRET_MARK), b"").unwrap();
        clear_staging(&root);
        assert!(open.is_dir() && !secret.exists());
        #[cfg(unix)]
        {
            let old = SystemTime::now() - Duration::from_secs(2 * 24 * 60 * 60);
            File::open(&open).unwrap().set_modified(old).unwrap();
            clear_staging(&root);
            assert!(!open.exists());
        }
        let _ = fs::remove_dir_all(root);
    }
}
