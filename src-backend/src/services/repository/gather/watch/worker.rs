//! 盯着规则里的文件夹：等文件写完，走收集口收进来，记下收过的。
//!
//! 每一轮把规则和文件夹从头看一遍，不靠系统通知说的是什么：通知只用来早点叫醒，漏了的过一分钟也会看到，程序没开时
//! 落下的开起来第一轮就补上。一个文件连着两秒没变才算写完。
//!
//! 两个程序同时开着时，每条规则只有拿到系统锁的那个收，另一个等着接手。

use super::*;
use crate::services::repository::plugin::sha256_path;
use notify::{event::AccessKind, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::BTreeSet,
    sync::{
        mpsc::{channel, RecvTimeoutError, Sender},
        PoisonError, Weak,
    },
    time::Instant,
};

/// 这么久没变才算写完。
const SETTLED: Duration = Duration::from_secs(2);
/// 没有动静时多久看一遍。网络盘不一定有通知。
const LOOK_EVERY: Duration = Duration::from_secs(60);
/// 收失败以后最多隔多久再试。
const RETRY_AT_MOST: Duration = Duration::from_secs(60 * 60);

/// 本进程盯着的情况，跟着 [`RepositoryState`] 活。
#[derive(Default)]
pub(in super::super::super) struct Watching {
    now: Mutex<BTreeMap<String, Post>>,
    wake: Mutex<Option<Sender<()>>>,
}

/// 一条规则现在怎么样。
#[derive(Default)]
struct Post {
    lock: Option<File>,
    /// 还没收的文件：样子、从什么时候起是这个样子、失败过几次。
    waiting: HashMap<PathBuf, Waiting>,
    status: Status,
}

struct Waiting {
    stamp: Stamp,
    ready_at: Instant,
    failures: u32,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Status {
    pub(super) problem: Option<String>,
    pub(super) other_process: bool,
}

impl Watching {
    /// 规则改了，马上看一遍。
    pub(super) fn look_again(&self) {
        let wake = self.wake.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(wake) = wake.as_ref() {
            // 收的那头没了是程序正在退出。
            let _ = wake.send(());
        }
    }

    pub(super) fn status(&self, rule_id: &str) -> Status {
        let now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        now.get(rule_id)
            .map(|post| post.status.clone())
            .unwrap_or_default()
    }

    /// 看一遍全部规则，写完了的收进来。交回还有没有在等的，和正盯着的文件夹。
    pub(in super::super::super) fn pass(
        &self,
        state: &RepositoryState,
        locked: Locked<'_>,
        at: Instant,
    ) -> Result<(bool, BTreeSet<PathBuf>), String> {
        let mut ledger = Ledger::open(state)?;
        let rules = ledger.rules()?;
        // 收的时候不拿着，不然界面问一句「怎么样了」要等到收完。
        let mut posts = std::mem::take(&mut *self.lock_now());
        // 删掉的、停了的放开锁。
        posts.retain(|id, _| rules.iter().any(|rule| rule.rule_id == *id && !rule.paused));
        let mut folders = BTreeSet::new();
        for rule in rules.iter().filter(|rule| !rule.paused) {
            let post = posts.entry(rule.rule_id.clone()).or_default();
            let before = post.status.problem.clone();
            post.status.problem = match post.look(state, &mut ledger, rule, locked, at) {
                Ok(problem) => problem,
                Err(error) => Some(error),
            };
            if let (false, Some(problem)) = (before == post.status.problem, &post.status.problem) {
                log(
                    "warn",
                    "watchTrouble",
                    "盯着的文件夹没能收。",
                    serde_json::json!({ "ruleId": rule.rule_id, "problem": problem }),
                );
            }
            folders.insert(rule.source.clone());
        }
        let waiting = posts.values().any(|post| !post.waiting.is_empty());
        *self.lock_now() = posts;
        Ok((waiting, folders))
    }

    fn lock_now(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Post>> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Post {
    /// 看一条规则。交回要告诉用户的麻烦，没有时是空的。
    fn look(
        &mut self,
        state: &RepositoryState,
        ledger: &mut Ledger,
        rule: &Rule,
        locked: Locked<'_>,
        at: Instant,
    ) -> Result<Option<String>, String> {
        if !self.holds(state, rule)? {
            return Ok(None);
        }
        let files = files_in(&rule.source)?;
        let seen = ledger.seen(&rule.rule_id)?;
        let fresh = files
            .into_iter()
            .filter(|(path, stamp)| seen.get(path) != Some(stamp))
            .collect::<BTreeMap<_, _>>();
        self.waiting.retain(|path, _| fresh.contains_key(path));
        for (path, stamp) in fresh {
            match self.waiting.get_mut(&path) {
                Some(waiting) if waiting.stamp == stamp => {}
                _ => {
                    let waiting = Waiting {
                        stamp,
                        ready_at: at + SETTLED,
                        failures: 0,
                    };
                    self.waiting.insert(path, waiting);
                }
            }
        }
        let mut ready = self
            .waiting
            .iter()
            .filter(|(_, waiting)| waiting.ready_at <= at)
            .map(|(path, waiting)| (path.clone(), waiting.stamp.clone()))
            .collect::<Vec<_>>();
        if ready.is_empty() {
            // 上次没收成的还在等着再试，麻烦照旧挂着。
            let stuck = self.waiting.values().any(|waiting| waiting.failures > 0);
            return Ok(self.status.problem.take().filter(|_| stuck));
        }
        ready.sort();
        self.collect(state, ledger, rule, ready, locked, at)
    }

    /// 这条规则是不是归这个进程收。
    fn holds(&mut self, state: &RepositoryState, rule: &Rule) -> Result<bool, String> {
        if self.lock.is_none() {
            let path = state.root.join(format!("watch-{}.lock", rule.rule_id));
            let file = OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(path)
                .map_err(io_error)?;
            self.lock = match file.try_lock() {
                Ok(()) => Some(file),
                Err(fs::TryLockError::WouldBlock) => None,
                Err(fs::TryLockError::Error(error)) => return Err(io_error(error)),
            };
            self.status.other_process = self.lock.is_none();
        }
        Ok(self.lock.is_some())
    }

    /// 收写完了的这些，一次算一件事。
    fn collect(
        &mut self,
        state: &RepositoryState,
        ledger: &mut Ledger,
        rule: &Rule,
        ready: Vec<(PathBuf, Stamp)>,
        locked: Locked<'_>,
        at: Instant,
    ) -> Result<Option<String>, String> {
        let result = self.bring_in(state, rule, &ready, locked);
        if result
            .as_ref()
            .is_ok_and(|response| !response.collected.is_empty())
        {
            state.emit_repository_structure_updated(RepositoryStructureUpdatedEvent {
                repo_id: rule.repo_id.clone(),
                reason: "watch".to_string(),
                indexed_at: None,
            });
        }
        let mut problem = None;
        for (index, (path, stamp)) in ready.iter().enumerate() {
            let outcome = match &result {
                Ok(response) => landed(response, index),
                Err(error) => Err(error.clone()),
            };
            match outcome {
                Ok((kept_at, collected)) => {
                    if rule.move_original {
                        let kept = library_path(state, &rule.repo_id, &kept_at)?;
                        if let Err(error) = take_away(path, stamp, &kept) {
                            problem = Some(format!("收进来了，原文件没能移走：{error}"));
                        }
                    }
                    remember(&ledger.0, &rule.rule_id, path, stamp, collected).map_err(db_error)?;
                    self.waiting.remove(path);
                }
                Err(reason) => {
                    if let Some(waiting) = self.waiting.get_mut(path) {
                        waiting.failures += 1;
                        let pause = LOOK_EVERY * 2_u32.saturating_pow(waiting.failures.min(8) - 1);
                        waiting.ready_at = at + pause.min(RETRY_AT_MOST);
                    }
                    problem = Some(reason);
                }
            }
        }
        Ok(problem)
    }

    fn bring_in(
        &self,
        state: &RepositoryState,
        rule: &Rule,
        ready: &[(PathBuf, Stamp)],
        locked: Locked<'_>,
    ) -> Result<GatherResponse, String> {
        let (_, connection) = open_repository(state, &rule.repo_id)?;
        let parent = folder_of(&connection, rule)?.ok_or("要收进去的文件夹不在了")?;
        drop(connection);
        let mut folders = BTreeSet::new();
        let wanted = ready.iter().enumerate().map(|(index, (path, _))| {
            let inner = path
                .parent()
                .and_then(|at| at.strip_prefix(&rule.source).ok());
            let inner = inner.map(|inner| inner.to_string_lossy().replace('\\', "/"));
            let inner = inner.unwrap_or_default();
            let parent = if inner.is_empty() {
                parent.clone()
            } else {
                let inside = join_relative_path(&parent, &inner);
                folders.insert(inside.clone());
                inside
            };
            // 原文件留在那儿还会被别的软件改，所以一定复制，不建硬链接。
            let source = Source::Local {
                path: path.clone(),
                link: false,
            };
            Wanted {
                tags: rule.tags.clone(),
                ..Wanted::new(index, source, &parent)
            }
        });
        let wanted = wanted.collect::<Vec<_>>();
        let name = rule.source.file_name().unwrap_or(rule.source.as_os_str());
        let collector = Collector {
            origin: Origin::watch(),
            kind: OperationKind::Import,
            code: "watch".to_string(),
            sentence: Sentence::counted(format!("从「{}」自动收进来", name.to_string_lossy())),
            note: None,
        };
        let gather = Gather {
            state,
            cancellation: &NeverCancelled,
            report: &|_| {},
            locked,
        };
        gather.run_job(Job {
            folders: folders.into_iter().collect(),
            ..Job::new(&rule.repo_id, &parent, wanted, collector)
        })
    }
}

/// 第几件收到了库里哪儿，是不是新收的；没收成时是原因。
fn landed(response: &GatherResponse, index: usize) -> Result<(String, bool), String> {
    if let Some(entry) = response.collected.iter().find(|entry| entry.index == index) {
        return Ok((entry.path.clone(), true));
    }
    if let Some(known) = response
        .duplicates
        .iter()
        .find(|known| known.index == index)
    {
        return Ok((known.path.clone(), false));
    }
    let failure = response
        .failed
        .iter()
        .find(|failure| failure.index == index);
    Err(failure.map_or_else(
        || "没有收进来".to_string(),
        |failure| format!("{}：{}", failure.name, failure.reason),
    ))
}

fn library_path(state: &RepositoryState, repo_id: &str, path: &str) -> Result<PathBuf, String> {
    let repo = state.load_repository_record(repo_id)?;
    resolve_repository_relative_path(Path::new(&repo.summary.path), path)
}

/// 移走原文件：库里那份已经在盘上，两份从头读一遍哈希一样，原文件也还是收的时候那个样子，才删。
pub(in super::super) fn take_away(
    original: &Path,
    stamp: &Stamp,
    kept: &Path,
) -> Result<(), String> {
    if sha256_path(kept)? != sha256_path(original)? {
        return Err("和库里那份对不上".to_string());
    }
    if operation::file_stamp(original)? != *stamp {
        return Err("它又变了".to_string());
    }
    fs::remove_file(original).map_err(io_error)
}

/// 在后台一直盯着，资源库运行时没了就停。
pub(crate) fn start_worker(
    state: &Arc<RepositoryState>,
    write_lock: Arc<Mutex<()>>,
) -> Result<(), String> {
    let (wake, woken) = channel();
    *state
        .watching
        .wake
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(wake.clone());
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        // 自己读文件也会引来「打开」「读过」这类通知，听了就停不下来。
        let matters = event.map_or(true, |event| match event.kind {
            EventKind::Access(AccessKind::Close(mode)) => mode == notify::event::AccessMode::Write,
            EventKind::Access(_) => false,
            _ => true,
        });
        if matters {
            // 收的那头没了是程序正在退出。
            let _ = wake.send(());
        }
    })
    .map_err(|error| error.to_string())?;
    let state = Arc::downgrade(state);
    std::thread::Builder::new()
        .name("momobako-watch".to_string())
        .spawn(move || {
            let mut watched = BTreeSet::new();
            // 刚打开时先让界面用资源库，隔一会儿再看第一遍。
            let mut pause = SETTLED;
            loop {
                match woken.recv_timeout(pause) {
                    // 一口气来的一串通知只看一遍，再歇一小会儿等它们到齐。
                    Ok(()) => {
                        std::thread::sleep(Duration::from_millis(200));
                        while woken.try_recv().is_ok() {}
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                pause = match look_once(&state, &write_lock, &mut watcher, &mut watched) {
                    Some(true) => SETTLED,
                    Some(false) => LOOK_EVERY,
                    None => return,
                };
            }
        })
        .map(|_| ())
        .map_err(io_error)
}

/// 看一遍，顺便让系统通知跟上规则里的文件夹。运行时没了时交回空的。
fn look_once(
    state: &Weak<RepositoryState>,
    write_lock: &Mutex<()>,
    watcher: &mut RecommendedWatcher,
    watched: &mut BTreeSet<PathBuf>,
) -> Option<bool> {
    let state = state.upgrade()?;
    let locked = |work: &mut dyn FnMut() -> Result<(), String>| {
        let _guard = write_lock
            .lock()
            .map_err(|_| "repository write lock poisoned".to_string())?;
        work()
    };
    let (waiting, folders) = match state.watching.pass(&state, &locked, Instant::now()) {
        Ok(found) => found,
        Err(error) => {
            log(
                "error",
                "watchPassFailed",
                "盯着的文件夹这一轮没能看。",
                serde_json::json!({ "error": error }),
            );
            return Some(false);
        }
    };
    for gone in watched.difference(&folders) {
        // 文件夹自己没了的，系统已经不盯了。
        let _ = watcher.unwatch(gone);
    }
    watched.retain(|folder| folders.contains(folder) && folder.is_dir());
    for folder in folders {
        if watched.contains(&folder) || !folder.is_dir() {
            continue;
        }
        match watcher.watch(&folder, RecursiveMode::Recursive) {
            Ok(()) => {
                watched.insert(folder);
            }
            Err(error) => log(
                "warn",
                "watchNoticeFailed",
                "这个文件夹收不到系统通知，改成每分钟看一遍。",
                serde_json::json!({ "error": error.to_string() }),
            ),
        }
    }
    Some(waiting)
}
