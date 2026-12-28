//! 取用的暂存目录：下载回来的、从压缩包里取出来的和转好格式的先放这里。
//!
//! 真要写东西时才建，也才腾地方。导出用完就删。交给剪贴板、拖放和别的软件的不知道对方什么时候读完，留着：
//! 启动时清掉放了一天的，平时超过总量就从最早的删起。正在用的、刚交出去的和最近的一份不在腾地方时删。
//!
//! 从有密码的压缩包里取出来的是明文，不留那么久：交出去一小时后删，退出和启动时也全部删掉。记号写在文件夹的
//! 名字里，删到一半也认得出来。
//!
//! MomoBako 可以同时开两个，共用这个目录。每个文件夹里有一把系统锁：正在写的时候拿着，有密码的一直拿到删掉，
//! 别的进程看见锁着的就不动。交出去时把锁文件删掉，文件夹的修改时间正好就是交出去的时间；有锁文件却没人拿着的，
//! 是没正常退出留下的。

use super::*;
use std::collections::BTreeSet;
use std::fs::TryLockError;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::MutexGuard;

/// 暂存总共最多这么大，备给剪贴板和别的软件的一次也不能超过它。
pub(super) const LIMIT: u64 = 4 * 1024 * 1024 * 1024;
/// 上次运行留下的，放过这么久才删：退出以后可能还要粘贴。
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);
/// 从有密码的压缩包里取出来的只留这么久。
const SECRET_KEPT: Duration = Duration::from_secs(60 * 60);
/// 没删掉（多半是别的软件正开着），隔这么久再试。
const SECRET_RETRY: Duration = match cfg!(test) {
    true => Duration::from_millis(20),
    false => Duration::from_secs(5 * 60),
};
/// 退出时删不掉，等一下再试，最多这么多次。
const LAST_TRIES: usize = 10;
const LAST_WAIT: Duration = Duration::from_millis(50);
/// 刚交出去的，对方多半还在读。
const HANDED: Duration = Duration::from_secs(10 * 60);
const LOCK_FILE: &str = "in-use.lock";
/// 有密码的，名字用它结尾。
const SECRET_END: &str = "-secret";

static NEXT: AtomicU64 = AtomicU64::new(1);
/// 这个进程拿着的锁。
static HELD: Mutex<BTreeMap<PathBuf, Hold>> = Mutex::new(BTreeMap::new());
/// 正在退出，不许再往里写的暂存目录。
static CLOSED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

struct Hold {
    _lock: File,
    /// 还在写；已经交出去、只等时间到的为假。
    working: bool,
}

/// 登记表里只有几条路径，别处 panic 过也还能用。
fn known<T>(table: &'static Mutex<T>) -> MutexGuard<'static, T> {
    table
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn root(service_root: &Path) -> PathBuf {
    service_root.join("take")
}

/// 这个程序正在退出，暂存不再收东西，没做完的取用也停下。
pub(super) fn closed(service_root: &Path) -> bool {
    known(&CLOSED).contains(&root(service_root))
}

/// 一次取用的暂存文件夹。没说留下就整个删掉。
pub(super) struct Staging {
    root: PathBuf,
    folder: Arc<Folder>,
    limit: u64,
    files: std::cell::Cell<u64>,
    used: std::cell::Cell<u64>,
}

/// 暂存文件夹本身。最后一个拿着它的放手时收拾：等不及的下载还在往里写，要等它写完。
pub(super) struct Folder {
    root: PathBuf,
    /// 在 `root` 里叫什么，不带有密码的记号。
    name: String,
    secret: AtomicBool,
    made: AtomicBool,
    kept: AtomicBool,
}

impl Folder {
    fn path(&self) -> PathBuf {
        let end = match self.secret.load(Ordering::Acquire) {
            true => SECRET_END,
            false => "",
        };
        self.root.join(format!("{}{end}", self.name))
    }
}

impl Staging {
    /// 只定好位置，不碰磁盘。
    pub(super) fn new(service_root: &Path, limit: u64) -> Self {
        let root = root(service_root);
        let started = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let name = format!(
            "{started}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        Self {
            folder: Arc::new(Folder {
                root: root.clone(),
                name,
                secret: AtomicBool::new(false),
                made: AtomicBool::new(false),
                kept: AtomicBool::new(false),
            }),
            root,
            limit,
            files: Default::default(),
            used: Default::default(),
        }
    }

    /// 第一次要写东西：腾地方，再建文件夹、上锁。以后每次写以前看一眼是不是在退出：那时文件夹可能已经删了，
    /// 不能再建出来。
    fn prepare(&self) -> Result<(), String> {
        let made = self.folder.made.load(Ordering::Acquire);
        if !made {
            trim(&self.root, self.limit / 2);
        }
        // 拿着表建，退出那边要么还没开始，要么看得见这个文件夹。
        let closed = known(&CLOSED);
        if closed.contains(&self.root) {
            return Err("软件正在退出".to_string());
        }
        if made {
            return Ok(());
        }
        let folder = self.folder.path();
        fs::create_dir_all(&folder).map_err(cannot_make)?;
        self.folder.made.store(true, Ordering::Release);
        let lock = File::create(folder.join(LOCK_FILE)).map_err(cannot_make)?;
        lock.try_lock().map_err(|error| cannot_make(error.into()))?;
        let hold = Hold {
            _lock: lock,
            working: true,
        };
        known(&HELD).insert(folder, hold);
        Ok(())
    }

    /// 里面会有从加密的压缩包里取出来的东西。记号在名字里，所以要在写第一样东西以前说。
    pub(super) fn mark_secret(&self) -> Result<(), String> {
        if self.folder.made.load(Ordering::Acquire) {
            return Err("暂存文件夹已经建好了，改不成放加密内容的".to_string());
        }
        self.folder.secret.store(true, Ordering::Release);
        Ok(())
    }

    pub(super) fn path(&self) -> PathBuf {
        self.folder.path()
    }

    /// 拿着它，暂存文件夹就不会被收拾掉。
    pub(super) fn guard(&self) -> Arc<Folder> {
        self.folder.clone()
    }

    /// 还没有用过的临时文件名。
    pub(super) fn work_file(&self) -> Result<PathBuf, String> {
        self.next_place("work")
    }

    /// 还没有用过的空文件夹。
    pub(super) fn work_folder(&self) -> Result<PathBuf, String> {
        let folder = self.next_place("get")?;
        fs::create_dir(&folder).map_err(cannot_make)?;
        Ok(folder)
    }

    fn next_place(&self, kind: &str) -> Result<PathBuf, String> {
        self.prepare()?;
        self.files.set(self.files.get() + 1);
        Ok(self.path().join(format!("{kind}-{}", self.files.get())))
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
        Path::new(file).starts_with(self.path())
    }

    /// 交给别人读，先不删。
    pub(super) fn keep(&self) {
        self.folder.kept.store(true, Ordering::Release);
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if !*self.made.get_mut() {
            return;
        }
        let folder = self.path();
        let secret = *self.secret.get_mut();
        // 退出时清过有密码的了，这时才备好的不能留。
        let leaving = secret && known(&CLOSED).contains(&self.root);
        if !*self.kept.get_mut() || leaving {
            if !remove(&folder) && secret {
                expire(folder, SECRET_RETRY);
            }
        } else if secret {
            if let Some(hold) = known(&HELD).get_mut(&folder) {
                hold.working = false;
            }
            expire(folder, SECRET_KEPT);
        } else {
            known(&HELD).remove(&folder);
            // 顺带把文件夹的修改时间改成现在。
            if let Err(error) = fs::remove_file(folder.join(LOCK_FILE)) {
                left(
                    "暂存文件夹的锁删不掉，下次启动会当成没用完的清掉。",
                    &folder,
                    &error,
                );
            }
        }
    }
}

/// 过 `kept` 这么久就删掉有密码的，删不掉隔一会儿再试。线程随程序结束，那时另有一次清理。
fn expire(folder: PathBuf, kept: Duration) {
    let place = folder.clone();
    let started = std::thread::Builder::new()
        .name("take-secret".to_string())
        .spawn(move || {
            std::thread::sleep(kept);
            remove_until_gone(&place, SECRET_RETRY);
        });
    if let Err(error) = started {
        left(
            "加密压缩包里取出来的文件不能按时清掉，退出时再清。",
            &folder,
            &error,
        );
    }
}

fn remove_until_gone(folder: &Path, wait: Duration) {
    while !remove(folder) {
        std::thread::sleep(wait);
    }
}

/// 启动时清掉放久了的、有密码的和没正常退出留下的。别的进程正拿着的不动。
pub(crate) fn clear_staging(service_root: &Path) {
    let root = root(service_root);
    known(&CLOSED).remove(&root);
    let old = SystemTime::now().checked_sub(KEPT);
    for (folder, made) in folders(&root) {
        let state = State::of(&folder);
        let stale =
            is_secret(&folder) || state == State::Leftover || old.is_some_and(|old| made < old);
        if state != State::Busy && stale {
            remove(&folder);
        }
    }
}

/// 退出时清掉有密码的，明文不留在磁盘上。从这时起暂存不再收东西；正在备的可能刚好还在写，删不掉的多试几次。
pub(crate) fn clear_secret_staging(service_root: &Path) {
    let root = root(service_root);
    known(&CLOSED).insert(root.clone());
    let found = folders(&root).into_iter().map(|(folder, _)| folder);
    let mut left = found
        .filter(|folder| is_secret(folder))
        .filter(|folder| {
            let own = known(&HELD).contains_key(folder);
            own || State::of(folder) != State::Busy
        })
        .collect::<Vec<_>>();
    for _ in 0..LAST_TRIES {
        left.retain(|folder| !remove(folder));
        if left.is_empty() {
            return;
        }
        std::thread::sleep(LAST_WAIT);
    }
}

fn is_secret(folder: &Path) -> bool {
    let name = folder.file_name().unwrap_or_default();
    name.to_string_lossy().ends_with(SECRET_END)
}

/// 一个暂存文件夹现在有没有人用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// 有进程拿着锁，包括这一个。
    Busy,
    /// 交出去了。
    Handed,
    /// 有锁文件却没人拿着：那个进程没正常退出。
    Leftover,
}

impl State {
    fn of(folder: &Path) -> Self {
        if let Some(hold) = known(&HELD).get(folder) {
            return match hold.working {
                true => Self::Busy,
                false => Self::Handed,
            };
        }
        let lock = match OpenOptions::new().write(true).open(folder.join(LOCK_FILE)) {
            Ok(lock) => lock,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Self::Handed,
            // 问不出来就当有人在用，宁可多留。
            Err(error) => {
                left("看不出暂存文件夹有没有人用，先留着。", folder, &error);
                return Self::Busy;
            }
        };
        match lock.try_lock() {
            Ok(()) => Self::Leftover,
            Err(TryLockError::WouldBlock) => Self::Busy,
            Err(TryLockError::Error(error)) => {
                left("看不出暂存文件夹有没有人用，先留着。", folder, &error);
                Self::Busy
            }
        }
    }
}

/// 刚交出去不久。两边的时钟差一点、写成了将来的也算。
fn recent(made: SystemTime) -> bool {
    made.elapsed().unwrap_or_else(|ahead| ahead.duration()) < HANDED
}

/// 从最早的删起，直到不超过 `limit`。正在用的、刚交出去的不删；最近交出去的一份再大也留着，不然一件大东西
/// 刚备好就没了。
fn trim(root: &Path, limit: u64) {
    let mut found = folders(root);
    found.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| right.0.cmp(&left.0)));
    let mut total = 0_u64;
    let mut latest = true;
    for (folder, made) in found {
        let state = State::of(&folder);
        let handed = state == State::Handed;
        let spared = state == State::Busy || (handed && (latest || recent(made)));
        latest &= !handed;
        total = total.saturating_add(folder_size(&folder));
        if total > limit && !spared {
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

fn cannot_make(error: std::io::Error) -> String {
    format!("暂存目录建不了：{error}")
}

fn left(message: &str, folder: &Path, error: &std::io::Error) {
    crate::app_log!(
        "warn",
        "take",
        "stagingLeft",
        message,
        serde_json::json!({
            "path": folder.display().to_string(),
            "error": error.to_string(),
        })
    );
}

/// 删掉一个暂存文件夹或者里面的一个文件夹，交回还在不在：已经没了也算成。Windows 上锁着的文件删不掉，
/// 先把锁放开。
pub(super) fn remove(folder: &Path) -> bool {
    drop(known(&HELD).remove(folder));
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            left("取用的暂存文件清不掉。", folder, &error);
            false
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::repository::test_support::unique_temp_dir;

    /// 备好 `bytes` 字节。
    fn put(root: &Path, bytes: usize) -> Staging {
        fill(Staging::new(root, 100), bytes)
    }

    fn fill(staging: Staging, bytes: usize) -> Staging {
        fs::write(staging.work_file().unwrap(), vec![0; bytes]).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        staging
    }

    fn hand_out(staging: Staging) -> PathBuf {
        staging.keep();
        staging.path()
    }

    fn secret(root: &Path) -> Staging {
        let staging = Staging::new(root, 100);
        staging.mark_secret().unwrap();
        fill(staging, 1)
    }

    /// 装作很久以前就交出去了。
    fn age(folder: &Path, by: Duration) {
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // 要改时间；打开的是文件夹。
            options.access_mode(0x0100).custom_flags(0x0200_0000);
        }
        let opened = options.open(folder).unwrap();
        opened.set_modified(SystemTime::now() - by).unwrap();
    }

    /// 另一个程序写了一份：开着时拿着锁。
    fn elsewhere(root: &Path, name: &str) -> (PathBuf, File) {
        let folder = super::root(root).join(name);
        fs::create_dir_all(&folder).unwrap();
        let lock = File::create(folder.join(LOCK_FILE)).unwrap();
        lock.try_lock().unwrap();
        (folder, lock)
    }

    #[test]
    fn only_idle_older_files_make_room() {
        let root = unique_temp_dir("take-trim");
        let old = hand_out(put(&root, 30));
        let working = put(&root, 40);
        let fresh = hand_out(put(&root, 40));
        drop(put(&root, 1));
        assert!(old.is_dir() && fresh.is_dir(), "刚交出去的不删");
        assert!(working.path().is_dir(), "正在备的不删");
        age(&old, 3 * HANDED);
        // 不写暂存的取用不腾地方。
        drop(Staging::new(&root, 100));
        assert!(old.is_dir());
        drop(put(&root, 1));
        assert!(!old.exists() && fresh.is_dir() && working.path().is_dir());
        // 一件就超过一半的，还是最近的一份时留着。
        age(&fresh, 3 * HANDED);
        let big = hand_out(put(&root, 90));
        age(&big, 2 * HANDED);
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
        let open = hand_out(put(&root, 1));
        let handed = hand_out(secret(&root));
        assert!(is_secret(&handed) && handed.is_dir());
        // 有密码的要先说，建好以后改不了名字。
        assert!(put(&root, 1).mark_secret().is_err());

        // 退出时还在备的：删掉以后不会再建出来，做完了也不留。
        let working = secret(&root);
        clear_secret_staging(&root);
        assert!(open.is_dir() && !handed.exists() && !working.path().exists());
        assert!(working.work_file().is_err() && working.work_folder().is_err());
        assert!(Staging::new(&root, 100).work_file().is_err() && closed(&root));
        let gone = hand_out(working);
        assert!(!gone.exists());

        // 没正常退出：启动时认得名字。没有密码的放一天。
        fs::create_dir_all(&handed).unwrap();
        clear_staging(&root);
        assert!(open.is_dir() && !handed.exists() && !closed(&root));
        age(&open, 2 * KEPT);
        clear_staging(&root);
        assert!(!open.exists());
        let _ = fs::remove_dir_all(root);
    }

    /// 同时开着两个程序：另一个拿着锁的不动，它没了以后才清。
    #[test]
    fn another_running_program_keeps_its_files() {
        let root = unique_temp_dir("take-two");
        let (secret, first) = elsewhere(&root, "1-1-1-secret");
        let (plain, second) = elsewhere(&root, "1-1-2");
        fs::write(plain.join("大"), vec![0; 90]).unwrap();
        age(&plain, 2 * KEPT);
        clear_staging(&root);
        drop(put(&root, 1));
        clear_secret_staging(&root);
        assert!(secret.is_dir() && plain.is_dir());
        drop((first, second));
        clear_staging(&root);
        assert!(
            !secret.exists() && !plain.exists(),
            "没人拿着的是上次剩下的"
        );
        let _ = fs::remove_dir_all(root);
    }

    /// 等不及的下载还在往里写：文件夹等它放手才删。
    #[test]
    fn a_late_writer_keeps_the_folder_until_it_ends() {
        let root = unique_temp_dir("take-late");
        let staging = put(&root, 1);
        let (folder, late) = (staging.path(), staging.guard());
        drop(staging);
        assert!(folder.is_dir());
        drop(late);
        assert!(!folder.exists());
        let _ = fs::remove_dir_all(root);
    }

    /// 没交出去的有密码的，放手时删不掉也接着试，不留到退出。
    #[cfg(unix)]
    #[test]
    fn a_secret_that_was_not_handed_over_is_tried_again() {
        let root = unique_temp_dir("take-unkept");
        let staging = secret(&root);
        let place = staging.path();
        let name = place.file_name().unwrap();
        // 暂存目录换成一个链接：先指到同名的是文件的地方，删文件夹会失败，再一下子换回真的。
        let (take, real, blocked) = (super::root(&root), root.join("真"), root.join("占着"));
        fs::rename(&take, &real).unwrap();
        fs::create_dir(&blocked).unwrap();
        fs::write(blocked.join(name), b"").unwrap();
        std::os::unix::fs::symlink(&blocked, &take).unwrap();
        drop(staging);
        assert!(blocked.join(name).exists());
        let next = root.join("换");
        std::os::unix::fs::symlink(&real, &next).unwrap();
        fs::rename(&next, &take).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while real.join(name).exists() {
            assert!(std::time::Instant::now() < deadline, "没有再试");
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = fs::remove_dir_all(root);
    }

    /// 有密码的删不掉时接着试，直到没了。
    #[cfg(unix)]
    #[test]
    fn a_stubborn_secret_is_tried_again() {
        let root = unique_temp_dir("take-stubborn");
        let folder = root.join("1-1-1-secret");
        fs::create_dir_all(&folder).unwrap();
        // 拿一个文件占着名字，删文件夹会失败。
        fs::remove_dir(&folder).unwrap();
        fs::write(&folder, b"").unwrap();
        let place = folder.clone();
        let trying =
            std::thread::spawn(move || remove_until_gone(&place, Duration::from_millis(5)));
        std::thread::sleep(Duration::from_millis(30));
        assert!(!trying.is_finished());
        fs::remove_file(&folder).unwrap();
        trying.join().unwrap();
        let _ = fs::remove_dir_all(root);
    }
}
