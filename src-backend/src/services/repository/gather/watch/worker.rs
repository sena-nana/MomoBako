//! 看一遍规则里的文件夹：等文件写完，走收集口收进来，记下收过的，该移走的移走。
//!
//! 看哪里由 `listen` 说：平时只看系统通知提到的地方和到了时候的文件，隔一阵才整个走一遍。一个文件连着两秒没变
//! 才算写完，真正收以前再看它一眼。
//!
//! 两个程序同时开着时，每条规则只有拿到系统锁的那个收，另一个等着接手。

use super::take_away::{settle_left, Whose};
use super::*;
use std::{
    collections::BTreeSet,
    sync::{
        atomic::{AtomicBool, Ordering},
        PoisonError,
    },
    time::Instant,
};

/// 这么久没变才算写完。
const SETTLED: Duration = Duration::from_secs(2);
/// 收过又变的先等这么久，每多一次翻一倍。
const REWRITTEN: Duration = Duration::from_secs(30);
/// 重收了这么多次还在变的（一直往后添的日志），以后一天最多收一次，免得回收站里堆满一份份旧的。
const REWRITES_AT_ONCE: u32 = 3;
const ONCE_A_DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// 被别的程序占着的最多隔多久再试；占了这么久就告诉用户。
const BUSY_AT_MOST: Duration = Duration::from_secs(60);
const BUSY_TOLD: Duration = Duration::from_secs(10 * 60);
/// 收不到系统通知的文件夹多久整个看一遍，网络盘多半是这样。
const LOOK_EVERY: Duration = Duration::from_secs(60);
/// 收得到通知的也隔一阵整个看一遍，通知偶尔会漏。
const LOOK_OVER_EVERY: Duration = Duration::from_secs(10 * 60);
/// 整个看一遍很慢的，歇着的时间至少是它的这么多倍。
const REST_AFTER_LOOK: u32 = 20;
/// 没成的最多隔多久再试；很慢的也最多歇这么久。
const RETRY_AT_MOST: Duration = Duration::from_secs(60 * 60);

/// 本进程盯着的情况，跟着 [`RepositoryState`] 活。
#[derive(Default)]
pub(in super::super::super) struct Watching {
    now: Mutex<BTreeMap<String, Post>>,
    /// 不归哪条规则管的、改了名没能改回来的原文件。
    others: Mutex<Stuck>,
    pub(super) listener: Mutex<Option<listen::Listener>>,
    pub(super) stopping: AtomicBool,
}

/// 程序要退出了，手上这一批不收了，下次打开再收。
impl CancellationCheck for Watching {
    fn is_cancelled(&self) -> bool {
        self.stopping.load(Ordering::Relaxed)
    }
}

/// 这一轮看哪里。
#[derive(Debug, Default)]
pub(in super::super::super) struct Look {
    /// 每条规则都从头看。
    pub(in super::super::super) everything: bool,
    /// 系统通知说动过的地方。
    pub(in super::super::super) paths: BTreeSet<PathBuf>,
    /// 收得到系统通知的文件夹。
    pub(in super::super::super) heard: BTreeSet<PathBuf>,
}

/// 看完一轮以后：最晚什么时候要再看，现在盯着哪些文件夹。
pub(in super::super::super) struct Passed {
    pub(in super::super) next: Option<Instant>,
    pub(super) folders: BTreeSet<PathBuf>,
}

/// 一条规则现在怎么样。
#[derive(Default)]
struct Post {
    lock: Option<File>,
    /// 上次整个看的是哪个文件夹；还没整个看过时是空的。
    source: Option<PathBuf>,
    /// 什么时候再整个看一遍。
    over_at: Option<Instant>,
    /// 还没收的文件。
    waiting: HashMap<PathBuf, Waiting>,
    /// 收好了、原文件还没移走的。
    leaving: HashMap<PathBuf, Leaving>,
    /// 改成了临时名字、还没能改回来的原文件，和为什么。
    stuck: Stuck,
    /// 最早什么时候又有事做。
    next: Option<Instant>,
    status: Status,
}

struct Waiting {
    stamp: Stamp,
    /// 不变多久才算写完。
    settle: Duration,
    /// 再怎么不变，也不在这以前收。
    not_before: Instant,
    ready_at: Instant,
    /// 从什么时候起一直有人占着，试过几次。
    busy: Option<(Instant, u32)>,
    trouble: Trouble,
}

/// 改成了临时名字、还没能改回来的原文件。
#[derive(Default)]
struct Stuck {
    files: HashMap<PathBuf, String>,
    /// 有没办成的时，最早什么时候再试。
    retry_at: Option<Instant>,
    trouble: Trouble,
}

impl Stuck {
    /// 到了时候就再试一次。一次比一次隔得久，找起来可能要翻整个文件夹。
    fn settle(&mut self, state: &RepositoryState, whose: &Whose<'_>, at: Instant) {
        if self.retry_at.is_some_and(|retry_at| retry_at > at) {
            return;
        }
        self.files = settle_left(state, whose);
        match self.files.values().min().cloned() {
            Some(reason) => self.retry_at = Some(at + self.trouble.again(reason)),
            None => *self = Self::default(),
        }
    }
}

impl Waiting {
    /// 有人占着写的接着等，一次比一次等得久；占了很久的告诉用户。
    fn wait_while_busy(&mut self, path: &Path, at: Instant) {
        if !scan::is_being_written(path) {
            self.busy = None;
            return;
        }
        let (since, times) = self.busy.unwrap_or((at, 0));
        let pause = self.settle * 2_u32.saturating_pow(times.min(8));
        self.ready_at = at + pause.min(BUSY_AT_MOST).max(self.settle);
        self.busy = Some((since, times + 1));
        if at.saturating_duration_since(since) >= BUSY_TOLD {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            self.trouble.reason = Some(format!("「{name}」一直被别的程序占着，它放开了再收"));
        }
    }
}

struct Leaving {
    seen: Seen,
    retry_at: Instant,
    trouble: Trouble,
}

/// 失败过几次，上次为什么。
#[derive(Default)]
struct Trouble {
    failures: u32,
    reason: Option<String>,
}

impl Trouble {
    /// 又没成，交回隔多久再试。
    fn again(&mut self, reason: String) -> Duration {
        self.failures += 1;
        self.reason = Some(reason);
        let pause = LOOK_EVERY * 2_u32.saturating_pow(self.failures.min(8) - 1);
        pause.min(RETRY_AT_MOST)
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct Status {
    pub(super) problem: Option<String>,
    pub(super) other_process: bool,
}

impl Watching {
    pub(super) fn status(&self, rule_id: &str) -> Status {
        self.lock_now()
            .get(rule_id)
            .map(|post| post.status.clone())
            .unwrap_or_default()
    }

    /// 看一遍，写完了的收进来。
    pub(in super::super::super) fn pass(
        &self,
        state: &RepositoryState,
        locked: Locked<'_>,
        at: Instant,
        look: &Look,
    ) -> Result<Passed, String> {
        let began = Instant::now();
        let ledger = Ledger::open(state)?;
        // 读登记时会认出哪些资源库换了，之后再读规则。
        let libraries = Libraries::load(state)?;
        let rules = ledger.rules_in_place()?;
        // 收的时候不拿着，不然界面问一句「怎么样了」要等到收完。
        let mut posts = std::mem::take(&mut *self.lock_now());
        // 删掉的、停了的放开锁。
        posts.retain(|id, _| rules.iter().any(|rule| rule.rule_id == *id && !rule.paused));
        let mut folders = BTreeSet::new();
        // 这一轮由自己的规则收拾条子的。
        let mut tended = Vec::new();
        for rule in rules.iter().filter(|rule| !rule.paused) {
            let post = posts.entry(rule.rule_id.clone()).or_default();
            let before = post.status.problem.clone();
            let round = Round {
                state,
                ledger: &ledger,
                rule,
                locked,
                at,
                began,
                look,
            };
            // 每一轮都重新核对：建规则的时候没有套在一起，后来可能有了。
            let looked = match libraries.nested_with(&rule.source) {
                Some(name) => Err(nested(&name)),
                None => {
                    let looked = post.look(&round);
                    if post.lock.is_some() {
                        tended.push((rule.rule_id.as_str(), rule.source.as_path()));
                    }
                    looked
                }
            };
            post.status.problem = match looked {
                Ok(()) => post.trouble(),
                Err(error) => {
                    // 好了以后从头看。
                    post.source = None;
                    post.next = Some(at + LOOK_EVERY);
                    Some(error)
                }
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
        let mut others = self.others.lock().unwrap_or_else(PoisonError::into_inner);
        others.settle(state, &Whose::Others(&tended), at);
        let next = posts.values().filter_map(|post| post.next);
        let next = next.chain(others.retry_at).min();
        *self.lock_now() = posts;
        Ok(Passed { next, folders })
    }

    fn lock_now(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Post>> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// 这一轮看一条规则要用的。
struct Round<'r> {
    state: &'r RepositoryState,
    ledger: &'r Ledger,
    rule: &'r Rule,
    locked: Locked<'r>,
    at: Instant,
    began: Instant,
    look: &'r Look,
}

impl Round<'_> {
    /// 现在是什么时候。这一轮可能已经走了很久。
    fn now(&self) -> Instant {
        self.at + self.began.elapsed()
    }
}

/// 一个写完了、要收的文件。
struct Ready {
    path: PathBuf,
    stamp: Stamp,
    /// 库里那件正好是它现在的开头。
    instead_of: Option<Superseded>,
}

impl Post {
    fn look(&mut self, round: &Round<'_>) -> Result<(), String> {
        if !self.holds(round.state, round.rule)? {
            self.source = None;
            self.next = Some(round.at + LOOK_EVERY);
            return Ok(());
        }
        let whose = Whose::Rule(&round.rule.rule_id, &round.rule.source);
        self.stuck.settle(round.state, &whose, round.at);
        let due = self.over_at.is_none_or(|over_at| over_at <= round.at);
        let rest = match round.look.everything
            || due
            || self.source.as_ref() != Some(&round.rule.source)
        {
            true => Some(self.look_over(round)?),
            false => {
                self.look_at_noticed(round)?;
                None
            }
        };
        self.recheck_due(round)?;
        self.collect(round)?;
        self.take_away_due(round)?;
        if let Some(rest) = rest {
            // 从都做完了算起，不然很慢的盘刚看完又要看。
            self.over_at = Some(round.now() + rest);
        }
        let waiting = self.waiting.values().map(|waiting| waiting.ready_at);
        let leaving = self.leaving.values().map(|leaving| leaving.retry_at);
        self.next = waiting
            .chain(leaving)
            .chain(self.over_at)
            .chain(self.stuck.retry_at)
            .min();
        Ok(())
    }

    /// 整个文件夹走一遍，交回隔多久再走。
    fn look_over(&mut self, round: &Round<'_>) -> Result<Duration, String> {
        let Round { rule, at, .. } = *round;
        let started = Instant::now();
        let files = files_in(&rule.source, &round.state.watching)?;
        let took = started.elapsed();
        let seen = round.ledger.seen(&rule.rule_id, None)?;
        let here = files.iter().map(|(path, _)| path).collect::<HashSet<_>>();
        self.waiting.retain(|path, _| here.contains(path));
        self.leaving.retain(|path, _| {
            rule.move_original && seen.get(path).is_some_and(|seen| seen.leaving)
        });
        for (path, seen) in seen.iter().filter(|(_, seen)| seen.leaving) {
            let leaving = self.leaving.entry(path.clone());
            leaving.or_insert_with(|| Leaving {
                seen: seen.clone(),
                retry_at: at,
                trouble: Trouble::default(),
            });
        }
        for (path, stamp) in files {
            let known = seen.get(&path);
            self.notice(path, stamp, known, at);
        }
        self.source = Some(rule.source.clone());
        let heard = round.look.heard.contains(&rule.source);
        let usual = if heard { LOOK_OVER_EVERY } else { LOOK_EVERY };
        Ok(rest_after(usual, took))
    }

    /// 只看通知提到的地方。
    fn look_at_noticed(&mut self, round: &Round<'_>) -> Result<(), String> {
        for path in &round.look.paths {
            for (path, stamp) in scan::files_at(&round.rule.source, path, &round.state.watching) {
                let seen = round.ledger.seen(&round.rule.rule_id, Some(&path))?;
                self.notice(path.clone(), stamp, seen.get(&path), round.at);
            }
        }
        Ok(())
    }

    /// 看到一个文件：收过的不管，新的、变了的重新开始等。
    fn notice(&mut self, path: PathBuf, stamp: Stamp, seen: Option<&Seen>, at: Instant) {
        if seen.is_some_and(|seen| seen.stamp == stamp) {
            self.waiting.remove(&path);
            return;
        }
        if let Some(waiting) = self.waiting.get_mut(&path) {
            if waiting.stamp != stamp {
                waiting.stamp = stamp;
                waiting.ready_at = waiting.not_before.max(at + waiting.settle);
                waiting.busy = None;
                waiting.trouble = Trouble::default();
            }
            return;
        }
        // 收过了又变，多半是写写停停，等久一点，免得一次次收半截的。
        let (settle, rest) = match seen.filter(|seen| seen.collected || seen.rewrites > 0) {
            Some(seen) => {
                let times = seen.rewrites.min(REWRITES_AT_ONCE);
                let rest = match times < REWRITES_AT_ONCE {
                    true => Duration::ZERO,
                    false => ONCE_A_DAY.saturating_sub(seen.age()),
                };
                (REWRITTEN * 2_u32.pow(times), rest)
            }
            None => (SETTLED, Duration::ZERO),
        };
        let not_before = at + rest;
        let waiting = Waiting {
            stamp,
            settle,
            not_before,
            ready_at: not_before.max(at + settle),
            busy: None,
            trouble: Trouble::default(),
        };
        self.waiting.insert(path, waiting);
    }

    /// 到了时候的再看一眼：没了的不等了，又变了的、还有人在写的接着等。
    fn recheck_due(&mut self, round: &Round<'_>) -> Result<(), String> {
        for path in self.due(round.at) {
            let now = scan::files_at(&round.rule.source, &path, &round.state.watching).pop();
            let Some((_, stamp)) = now.filter(|(now, _)| *now == path) else {
                self.waiting.remove(&path);
                continue;
            };
            let seen = round.ledger.seen(&round.rule.rule_id, Some(&path))?;
            self.notice(path.clone(), stamp, seen.get(&path), round.at);
            if let Some(waiting) = self.waiting.get_mut(&path) {
                if waiting.ready_at <= round.at {
                    waiting.wait_while_busy(&path, round.at);
                }
            }
        }
        Ok(())
    }

    fn due(&self, at: Instant) -> Vec<PathBuf> {
        let due = self.waiting.iter();
        let due = due.filter(|(_, waiting)| waiting.ready_at <= at);
        let mut due = due.map(|(path, _)| path.clone()).collect::<Vec<_>>();
        due.sort();
        due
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

    /// 收写完了的这些，一次算一件事。记进收过的由收集口做，断电也不会漏。
    fn collect(&mut self, round: &Round<'_>) -> Result<(), String> {
        let Round {
            state, rule, at, ..
        } = *round;
        let due = self.due(at);
        // 要退出了，下次打开再收。
        if due.is_empty() || state.watching.is_cancelled() {
            return Ok(());
        }
        let mut ready = Vec::with_capacity(due.len());
        for path in due {
            let Some(waiting) = self.waiting.get(&path) else {
                continue;
            };
            let seen = round.ledger.seen(&rule.rule_id, Some(&path))?;
            let seen = seen.get(&path).filter(|seen| seen.collected);
            let instead_of = seen.and_then(|seen| {
                grown_from(state, &rule.repo_id, &path, seen)
                    .inspect_err(|error| {
                        // 认不出来就另收一份，什么也不会丢。
                        log(
                            "warn",
                            "watchGrownUnknown",
                            "没能核对上次收的是不是它的开头。",
                            serde_json::json!({ "error": error }),
                        );
                    })
                    .ok()
                    .flatten()
            });
            ready.push(Ready {
                stamp: waiting.stamp.clone(),
                path,
                instead_of,
            });
        }
        let result = bring_in(round, &ready);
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
        for (index, Ready { path, .. }) in ready.iter().enumerate() {
            let failure = match &result {
                Ok(response) => response.failed.iter().find(|one| one.index == index),
                Err(_) => None,
            };
            let reason = match (&result, failure) {
                (Err(error), _) => error.clone(),
                (_, Some(failure)) => format!("{}：{}", failure.name, failure.reason),
                _ => {
                    self.waiting.remove(path);
                    let seen = round.ledger.seen(&rule.rule_id, Some(path))?;
                    if let Some(seen) = seen.get(path).filter(|seen| seen.leaving) {
                        let leaving = Leaving {
                            seen: seen.clone(),
                            retry_at: at,
                            trouble: Trouble::default(),
                        };
                        self.leaving.insert(path.clone(), leaving);
                    }
                    continue;
                }
            };
            if let Some(waiting) = self.waiting.get_mut(path) {
                waiting.ready_at = at + waiting.trouble.again(reason);
            }
        }
        Ok(())
    }

    /// 移走收好了的原文件。没移成的一直记着，隔一阵再试；它没了、又变了就不用移了，变了的会当新文件再收。
    fn take_away_due(&mut self, round: &Round<'_>) -> Result<(), String> {
        let due = self.leaving.iter();
        let due = due.filter(|(_, leaving)| leaving.retry_at <= round.at);
        let mut due = due.map(|(path, _)| path.clone()).collect::<Vec<_>>();
        due.sort();
        // 核对过原文件还是那样、库里那份在哪的，一起移。
        let mut ready = Vec::with_capacity(due.len());
        for path in due {
            let Some(leaving) = self.leaving.get_mut(&path) else {
                continue;
            };
            if self.stuck.files.contains_key(&path) {
                // 它现在是临时名字，先等它改回来。
                leaving.retry_at = self.stuck.retry_at.unwrap_or(round.at);
                continue;
            }
            // 整个文件夹都不在是盘没接上，不能当成原文件没了。
            let same = operation::file_stamp(&path).map_or_else(
                |_| !round.rule.source.is_dir(),
                |stamp| stamp == leaving.seen.stamp,
            );
            match kept_at(round.state, &round.rule.repo_id, &leaving.seen) {
                _ if !same => self.left(round, &path, Ok(()))?,
                Ok(kept) => ready.push((path, leaving.seen.stamp.clone(), kept)),
                Err(error) => self.left(round, &path, Err(error))?,
            }
        }
        let originals = ready.iter().map(|(path, stamp, kept)| Original {
            entry: path,
            file: path,
            stamp: Some(stamp.clone()),
            kept: kept.clone(),
            rule_id: Some(&round.rule.rule_id),
        });
        let stop = &round.state.watching;
        let outcomes = take_away(round.state, &originals.collect::<Vec<_>>(), stop);
        for ((path, ..), outcome) in ready.iter().zip(outcomes) {
            // 要退出了的，下次打开再移。
            if outcome.is_ok() || !stop.is_cancelled() {
                self.left(round, path, outcome)?;
            }
        }
        Ok(())
    }

    /// 记下移走了没有，没移走的隔一阵再试。
    fn left(
        &mut self,
        round: &Round<'_>,
        path: &Path,
        outcome: Result<(), String>,
    ) -> Result<(), String> {
        match outcome {
            Ok(()) => {
                round.ledger.left(&round.rule.rule_id, path)?;
                self.leaving.remove(path);
            }
            Err(error) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let reason = format!("「{name}」收进来了，原文件没能移走：{error}");
                if let Some(leaving) = self.leaving.get_mut(path) {
                    leaving.retry_at = round.at + leaving.trouble.again(reason);
                }
            }
        }
        Ok(())
    }

    /// 要告诉用户的麻烦：原文件换了名字的最先说，再是没收进来的。
    fn trouble(&self) -> Option<String> {
        let waiting = self.waiting.iter().map(|(path, one)| (path, &one.trouble));
        let leaving = self.leaving.iter().map(|(path, one)| (path, &one.trouble));
        let first = |troubles: &mut dyn Iterator<Item = (&PathBuf, &Trouble)>| {
            let troubles = troubles.filter(|(_, trouble)| trouble.reason.is_some());
            let first = troubles.min_by_key(|(path, _)| path.to_path_buf());
            first.and_then(|(_, trouble)| trouble.reason.clone())
        };
        let mut waiting = waiting;
        let mut leaving = leaving;
        let stuck = &self.stuck.trouble;
        stuck
            .reason
            .clone()
            .or_else(|| first(&mut waiting))
            .or_else(|| first(&mut leaving))
    }
}

/// 平时隔 `usual` 再看；看一遍用了很久的多歇一会儿。
fn rest_after(usual: Duration, took: Duration) -> Duration {
    usual.max((took * REST_AFTER_LOOK).min(RETRY_AT_MOST))
}

/// 打开规则的资源库。没有人在旁边看着，所以有一点对不上就不打开，等它认得出来再收。
fn open_confirmed(
    state: &RepositoryState,
    repo_id: &str,
) -> Result<(RepositoryRecord, Connection), String> {
    let repo = state.load_repository_record(repo_id)?;
    if matches!(
        repo.found(&state.root),
        Some(Found::Unknown | Found::Another(_))
    ) {
        return Err(repo.not_recognized());
    }
    open_repository(state, repo_id)
}

fn bring_in(round: &Round<'_>, ready: &[Ready]) -> Result<GatherResponse, String> {
    let Round { state, rule, .. } = *round;
    let (_, connection) = open_confirmed(state, &rule.repo_id)?;
    let parent = folder_of(&connection, rule)?.ok_or("要收进去的文件夹不在了")?;
    drop(connection);
    let mut folders = BTreeSet::new();
    let wanted = ready.iter().enumerate().map(|(index, ready)| {
        let inner = ready.path.parent();
        let inner = inner.and_then(|at| at.strip_prefix(&rule.source).ok());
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
            path: ready.path.clone(),
            link: false,
        };
        Wanted {
            tags: rule.tags.clone(),
            instead_of: ready.instead_of.clone(),
            ..Wanted::new(index, source, &parent)
        }
    });
    let wanted = wanted.collect::<Vec<_>>();
    let files = ready.iter().enumerate().map(|(index, ready)| NotedFile {
        index,
        path: ready.path.clone(),
        stamp: ready.stamp.clone(),
    });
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
        cancellation: &state.watching,
        report: &|_| {},
        locked: round.locked,
    };
    gather.run_job(Job {
        folders: folders.into_iter().collect(),
        notes: Some(Notes {
            rule_id: rule.rule_id.clone(),
            leaving: rule.move_original,
            files: files.collect(),
        }),
        ..Job::new(&rule.repo_id, &parent, wanted, collector)
    })
}

/// 收好的那份现在在哪。
fn kept_at(state: &RepositoryState, repo_id: &str, seen: &Seen) -> Result<PathBuf, String> {
    let (repo, connection) = open_confirmed(state, repo_id)?;
    let asset_id = seen.asset_id.as_deref().unwrap_or_default();
    let path = connection
        .query_row(
            "SELECT path FROM assets WHERE asset_id = ?1 AND repo_id = ?2 AND status != 'deleted'",
            params![asset_id, repo.library],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(db_error)?
        .ok_or("库里那份不在了")?;
    resolve_repository_relative_path(Path::new(&repo.summary.path), &path)
}

/// 上次收的那件正好是这个文件现在的开头：没下载完就收了，或者后面又添了东西。用户改过、删掉了那件的不算。
fn grown_from(
    state: &RepositoryState,
    repo_id: &str,
    path: &Path,
    seen: &Seen,
) -> Result<Option<Superseded>, String> {
    let Some(asset_id) = seen.asset_id.clone() else {
        return Ok(None);
    };
    let (repo, connection) = open_confirmed(state, repo_id)?;
    let known = connection
        .query_row(
            "SELECT size_bytes, hash FROM assets
             WHERE asset_id = ?1 AND repo_id = ?2 AND status != 'deleted'",
            params![asset_id, repo.library],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()
        .map_err(db_error)?;
    let Some((size, Some(hash))) = known else {
        return Ok(None);
    };
    let old = Superseded { asset_id, hash };
    if size <= 0
        || old
            .current_path(&connection, Path::new(&repo.summary.path))?
            .is_none()
    {
        return Ok(None);
    }
    let (read, start) = file_start_sha256(path, size as u64, &state.watching)?;
    let same = read == size as u64 && format!("sha256:{start}") == old.hash;
    Ok(same.then_some(old))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_folder_is_looked_at_less_often() {
        let seconds = Duration::from_secs;
        for (took, rest) in [(0, 60), (2, 60), (30, 600), (600, 3600)] {
            assert_eq!(rest_after(LOOK_EVERY, seconds(took)), seconds(rest));
        }
        assert_eq!(rest_after(LOOK_OVER_EVERY, seconds(1)), LOOK_OVER_EVERY);
    }
}
