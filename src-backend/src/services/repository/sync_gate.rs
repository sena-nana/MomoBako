//! 同一个资源库同时只跑一次同步。
//!
//! - 整库同步在跑时又有人要同步（打开、手动刷新、插件）：不另开一次，让正在跑的那次收尾以前再扫一遍，
//!   等它做完拿同一个结果。
//! - 正在跑的那次失败或被取消了，等着的接过来自己跑。
//! - 监听报来的变化不等，先攒着，跑完再处理（`services/runtime/watcher.rs`）。
//! - 做完了还有搬家留着没写的（[`HeldMoves`]），记在这里：过一会儿自己再整库同步，最多 [`FOLLOW_UPS`] 次；又有
//!   变化报来时，也先整库同步再处理那些变化。只有做完了的一次能换掉或清掉记着的，失败和取消的只会添。
//! - 上次为它同步失败了的，到时候才再试，报来的变化不催它；用户取消了同步、移除了资源库，就不再自己重做，在跑的
//!   也停下。这两种情况下报来的变化，碰着留着的搬家的不写，别的照写。用户再同步或者打开（[`SyncGate::restart`]）
//!   又从头来过。
//! - 在别的写操作里面顺带做的同步（新建、导入、文件操作以后）已经拿着写锁，等不得，不经过这里；
//!   正在分段跑的那次这时写不进去，之后每一段写以前都重新核对，见 `sync_run.rs`。

use std::sync::{Condvar, MutexGuard, PoisonError};

use std::time::Instant;

use super::*;

/// 等别人跑完时隔多久看一次自己有没有被取消。
const WAIT_STEP: Duration = Duration::from_millis(50);

/// 搬家留着没写的，没有新的变化时最多自己再同步几次。
const FOLLOW_UPS: u32 = 3;

/// 第一次隔多久，之后每次加倍。
const FOLLOW_UP_AFTER: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(crate) struct SyncGate {
    slots: Mutex<Slots>,
    ended: Condvar,
}

#[derive(Default)]
struct Slots {
    turn: u64,
    running: BTreeMap<String, Running>,
    /// 每个资源库最近跑完的一次。没做完的没有结果。
    last: BTreeMap<String, (u64, Option<SyncResult>)>,
    /// 最近一次整库同步留着没写的搬家。
    owed: BTreeMap<String, Owed>,
}

/// 等着再整库同步一次的。
struct Owed {
    /// 做完的一次留下的，和那以后没做完的几次各自又留下的。
    held: Vec<HeldMoves>,
    /// 已经为它同步过几次。
    tries: u32,
    /// 什么时候自己再来一次，空的是用户叫停了。
    due: Option<Instant>,
    /// 上次为它同步没做完。
    failed: bool,
}

impl Owed {
    /// 有变化报来时，要不要先整库同步。
    fn wants_sync(&self) -> bool {
        let ready = |due: Instant| self.tries < FOLLOW_UPS && due <= Instant::now();
        self.due.is_some_and(|due| !self.failed || ready(due))
    }
}

/// 一次整库同步怎么结束的。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Ended {
    Finished,
    Failed,
    Cancelled,
}

/// 第几次以后该隔多久。
fn next_due(tries: u32) -> Option<Instant> {
    Some(Instant::now() + FOLLOW_UP_AFTER * 2u32.pow(tries.min(FOLLOW_UPS)))
}

struct Running {
    turn: u64,
    /// 有人在等，收尾以前要再扫一遍。
    wanted: bool,
    /// 已经在收尾，再来的赶不上了。
    closing: bool,
}

/// 轮到自己跑，或者等到了别人跑出来的结果。
pub(super) enum Turn<'a> {
    Mine(SyncPass<'a>),
    Shared(SyncResult),
}

/// 正在跑的一次。丢掉就算结束，没交结果的算没做完。
pub(crate) struct SyncPass<'a> {
    gate: &'a SyncGate,
    repo_id: String,
    result: Option<SyncResult>,
}

impl SyncGate {
    fn slots(&self) -> MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 没有在跑的就占下，有就返回 `None`。
    pub(super) fn try_enter(&self, repo_id: &str) -> Option<SyncPass<'_>> {
        self.take(&mut self.slots(), repo_id)
    }

    fn take<'a>(&'a self, slots: &mut Slots, repo_id: &str) -> Option<SyncPass<'a>> {
        if slots.running.contains_key(repo_id) {
            return None;
        }
        slots.turn += 1;
        let running = Running {
            turn: slots.turn,
            wanted: false,
            closing: false,
        };
        slots.running.insert(repo_id.to_string(), running);
        Some(SyncPass {
            gate: self,
            repo_id: repo_id.to_string(),
            result: None,
        })
    }

    /// 一次整库同步还留着的搬家。做完了的换掉以前记着的，空的就是都写完了；没做完的只往里添，可能有别的同步和它
    /// 交叠，见文件开头。用户叫停以后，别的同步结束不会又让它自己重做。
    pub(super) fn note_held(&self, repo_id: &str, held: HeldMoves, ended: Ended) {
        let mut slots = self.slots();
        let mut owed = slots.owed.remove(repo_id).unwrap_or_else(|| Owed {
            held: Vec::new(),
            tries: 0,
            due: next_due(0),
            failed: false,
        });
        if ended == Ended::Finished {
            owed.held.clear();
        }
        if !held.is_empty() {
            owed.held.push(held);
        }
        if owed.held.is_empty() {
            return;
        }
        owed.failed = ended != Ended::Finished;
        owed.due = match ended {
            Ended::Cancelled => None,
            _ => owed.due.and_then(|_| next_due(owed.tries)),
        };
        slots.owed.insert(repo_id.to_string(), owed);
    }

    /// 用户又要同步这个资源库了，以前叫停的、次数用完的从头来过。
    pub(super) fn restart(&self, repo_id: &str) {
        if let Some(owed) = self.slots().owed.get_mut(repo_id) {
            owed.tries = 0;
            owed.due = next_due(0);
        }
    }

    /// 时候到了、次数还没用完的。
    pub(super) fn follow_ups_due(&self) -> Vec<String> {
        let now = Instant::now();
        let slots = self.slots();
        let due = slots.owed.iter();
        let due = due
            .filter(|(_, owed)| owed.tries < FOLLOW_UPS && owed.due.is_some_and(|due| due <= now));
        due.map(|(repo_id, _)| repo_id.clone()).collect()
    }

    /// 要为留着的搬家同步了，先记一次。同步失败的也算，免得一直重来。
    /// 没有留着的、现在不该来的返回 `None`。
    pub(super) fn begin_follow_up(&self, repo_id: &str) -> Option<FollowUp<'_>> {
        let mut slots = self.slots();
        let owed = slots.owed.get_mut(repo_id)?;
        if !owed.wants_sync() {
            return None;
        }
        // 还没扫描就失败的，也算失败。
        owed.failed = true;
        owed.tries = owed.tries.saturating_add(1);
        owed.due = next_due(owed.tries);
        Some(FollowUp {
            gate: self,
            repo_id: repo_id.to_string(),
        })
    }

    /// `which` 选中的资源库不再自己重做，在跑的也停下。留着的搬家还记着。
    pub(super) fn stop_follow_ups(&self, which: impl Fn(&str) -> bool) {
        let mut slots = self.slots();
        for (repo_id, owed) in &mut slots.owed {
            if owed.due.is_some() && which(repo_id) {
                owed.due = None;
                crate::app_log!(
                    "info",
                    "repository.sync",
                    "followUpStopped",
                    "为留着的搬家再同步先停下，等用户再同步或者打开。",
                    serde_json::json!({ "repoId": repo_id })
                );
            }
        }
    }

    /// 去掉碰着留着的搬家的那些。
    pub(super) fn leave_held(
        &self,
        repo_id: &str,
        paths: &std::collections::BTreeSet<String>,
    ) -> std::collections::BTreeSet<String> {
        let slots = self.slots();
        let Some(owed) = slots.owed.get(repo_id) else {
            return paths.clone();
        };
        let left = paths
            .iter()
            .filter(|path| !owed.held.iter().any(|held| held.touches(path)));
        let left = left.cloned().collect::<std::collections::BTreeSet<_>>();
        if left.len() < paths.len() {
            crate::app_log!(
                "info",
                "repository.sync",
                "changesLeftForMoves",
                "有搬家还留着没写，碰着它们的变化先不处理，交给下一次整库同步。",
                serde_json::json!({
                    "repoId": repo_id,
                    "left": paths.len() - left.len(),
                    "moves": owed.held.iter().map(HeldMoves::summary).collect::<Vec<_>>(),
                })
            );
        }
        left
    }

    /// 占下，或者等正在跑的那次。等的时候可以取消。
    pub(super) fn enter(
        &self,
        repo_id: &str,
        cancellation: &dyn CancellationCheck,
    ) -> Result<Turn<'_>, String> {
        let mut slots = self.slots();
        loop {
            if let Some(pass) = self.take(&mut slots, repo_id) {
                return Ok(Turn::Mine(pass));
            }
            let Some(running) = slots.running.get_mut(repo_id) else {
                continue;
            };
            let (turn, joined) = (running.turn, !running.closing);
            running.wanted |= joined;
            while slots
                .running
                .get(repo_id)
                .is_some_and(|running| running.turn == turn)
            {
                cancellation.checkpoint()?;
                slots = self
                    .ended
                    .wait_timeout(slots, WAIT_STEP)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            let last = slots.last.get(repo_id);
            let last = last.filter(|(last, _)| joined && *last == turn);
            if let Some((_, Some(result))) = last {
                return Ok(Turn::Shared(result.clone()));
            }
        }
    }
}

/// 为留着的搬家自己来的一次同步，[`SyncGate::stop_follow_ups`] 以后停下。
pub(super) struct FollowUp<'a> {
    gate: &'a SyncGate,
    repo_id: String,
}

impl CancellationCheck for FollowUp<'_> {
    fn is_cancelled(&self) -> bool {
        let slots = self.gate.slots();
        let owed = slots.owed.get(&self.repo_id);
        owed.is_some_and(|owed| owed.due.is_none())
    }
}

impl RepositoryState {
    /// 只有 `kept` 这些还登记着，别的不再自己重做。
    pub(crate) fn stop_removed_follow_ups(&self, kept: &HashSet<&str>) {
        self.sync_gate
            .stop_follow_ups(|repo_id| !kept.contains(repo_id));
    }
}

impl SyncPass<'_> {
    /// 一遍扫完了：又有人要的话再来一遍，否则开始收尾，之后来的不再搭这一次。
    pub(super) fn wanted_again(&self) -> bool {
        let mut slots = self.gate.slots();
        let Some(running) = slots.running.get_mut(&self.repo_id) else {
            return false;
        };
        let wanted = std::mem::take(&mut running.wanted);
        running.closing = !wanted;
        wanted
    }

    /// 做完了，结果也给等着的。
    pub(super) fn finish(mut self, result: &SyncResult) {
        self.result = Some(result.clone());
    }
}

impl Drop for SyncPass<'_> {
    fn drop(&mut self) {
        let mut slots = self.gate.slots();
        if let Some(running) = slots.running.remove(&self.repo_id) {
            let last = (running.turn, self.result.take());
            slots.last.insert(self.repo_id.clone(), last);
        }
        drop(slots);
        self.gate.ended.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(scanned_files: i64) -> SyncResult {
        SyncResult {
            repo_id: "库".into(),
            scanned_files,
            ..SyncResult::default()
        }
    }

    /// 在跑时再来的让它多扫一遍、拿它的结果；别的资源库不等。
    #[test]
    fn a_second_request_joins_the_running_sync() {
        let gate = SyncGate::default();
        let pass = gate.try_enter("库").expect("first");
        assert!(gate.try_enter("库").is_none());
        assert!(gate.try_enter("别的").is_some());
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| match gate.enter("库", &NeverCancelled) {
                Ok(Turn::Shared(result)) => result.scanned_files,
                _ => panic!("should share"),
            });
            while !gate.slots().running["库"].wanted {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(pass.wanted_again());
            assert!(!pass.wanted_again());
            pass.finish(&result(7));
            assert_eq!(waiting.join().expect("joined"), 7);
        });
    }

    /// 收尾时才来的、前面那次没做完的，都自己跑。
    #[test]
    fn a_late_or_abandoned_request_runs_itself() {
        let gate = SyncGate::default();
        for finished in [true, false] {
            let pass = gate.try_enter("库").expect("first");
            assert_eq!(pass.wanted_again(), false);
            std::thread::scope(|scope| {
                let waiting =
                    scope.spawn(|| matches!(gate.enter("库", &NeverCancelled), Ok(Turn::Mine(_))));
                std::thread::sleep(Duration::from_millis(20));
                if finished {
                    pass.finish(&result(1));
                } else {
                    drop(pass);
                }
                assert!(waiting.join().expect("own"));
            });
        }
    }

    /// 留着的搬家隔一会儿才再同步，用完次数就不再自己来；写完了就清掉。
    #[test]
    fn held_moves_are_followed_up_a_few_times() {
        let gate = SyncGate::default();
        let ready = |gate: &SyncGate| {
            if let Some(owed) = gate.slots().owed.get_mut("库") {
                owed.due = Some(Instant::now());
            }
        };
        assert!(gate.begin_follow_up("库").is_none());
        gate.note_held(
            "库",
            HeldMoves::of_file("旧/a.png", "新/a.png"),
            Ended::Finished,
        );
        assert!(gate.follow_ups_due().is_empty(), "还没到时候");
        let mut tries = 0;
        loop {
            ready(&gate);
            if gate.follow_ups_due().is_empty() {
                break;
            }
            assert!(gate.begin_follow_up("库").is_some());
            assert!(gate.follow_ups_due().is_empty(), "同步失败的也要等");
            let held = HeldMoves::of_file("旧/a.png", "新/a.png");
            gate.note_held("库", held, Ended::Finished);
            // 1 秒以后再等 2 秒、4 秒。
            let due = gate.slots().owed["库"].due.expect("again");
            let wait = due - Instant::now();
            let longest = FOLLOW_UP_AFTER * 2u32.pow(tries + 1);
            assert!(wait <= longest && wait > longest / 2, "{wait:?}");
            tries += 1;
        }
        assert_eq!(tries, FOLLOW_UPS);
        // 次数用完了，有新的变化报来时仍先整库同步，碰着的也仍不写。
        assert!(gate.begin_follow_up("库").is_some());
        let paths = ["新", "新/a.png", "旧/a.png", "新的.png"];
        let paths = paths.iter().map(|path| path.to_string()).collect();
        let left = gate.leave_held("库", &paths);
        assert_eq!(left.into_iter().collect::<Vec<_>>(), ["新的.png"]);
        gate.note_held("库", HeldMoves::default(), Ended::Finished);
        assert!(gate.begin_follow_up("库").is_none());
        assert_eq!(gate.leave_held("库", &paths), paths);
    }

    /// 停下以后在跑的那次停得下来，也不再自己来，留着的还在；报来的变化也不引出整库同步，用户再同步才从头来过。
    #[test]
    fn a_stopped_follow_up_keeps_what_is_held() {
        let gate = SyncGate::default();
        for repo_id in ["库", "别的"] {
            let held = HeldMoves::of_file("旧/a.png", "新/a.png");
            gate.note_held(repo_id, held, Ended::Finished);
        }
        let running = gate.begin_follow_up("库").expect("held");
        let other = gate.begin_follow_up("别的").expect("held");
        assert!(!running.is_cancelled());
        gate.stop_follow_ups(|repo_id| repo_id == "库");
        assert!(running.is_cancelled() && !other.is_cancelled());
        gate.note_held("库", HeldMoves::default(), Ended::Cancelled);
        assert!(gate.slots().owed["库"].due.is_none());
        let paths = ["新/a.png".to_string()].into();
        assert!(gate.leave_held("库", &paths).is_empty());
        assert!(gate.begin_follow_up("库").is_none());
        // 别的写操作顺带的同步没做完，也不算用户要重来。
        gate.note_held("库", HeldMoves::default(), Ended::Failed);
        assert!(gate.begin_follow_up("库").is_none());
        gate.restart("库");
        assert!(gate.begin_follow_up("库").is_none(), "没做完的要等到时候");
        gate.slots().owed.get_mut("库").unwrap().due = Some(Instant::now());
        assert!(!gate.begin_follow_up("库").expect("held").is_cancelled());
    }

    /// 一直失败的，到时候才再试；次数用完了就只拦着，用户再同步时从头来过。
    #[test]
    fn failing_syncs_are_not_hurried_by_changes() {
        let gate = SyncGate::default();
        let ready = || gate.slots().owed.get_mut("库").unwrap().due = Some(Instant::now());
        let paths = ["新/a.png".to_string()].into();
        for _ in 0..2 {
            gate.note_held(
                "库",
                HeldMoves::of_file("旧/a.png", "新/a.png"),
                Ended::Failed,
            );
            for _ in 0..FOLLOW_UPS {
                assert!(gate.begin_follow_up("库").is_none(), "还没到时候");
                ready();
                assert!(gate.begin_follow_up("库").is_some());
                // 还没扫描就失败的，什么也不会记。
                assert!(gate.begin_follow_up("库").is_none(), "刚失败过");
                gate.note_held("库", HeldMoves::default(), Ended::Failed);
            }
            ready();
            assert!(gate.begin_follow_up("库").is_none(), "次数用完了");
            assert!(gate.follow_ups_due().is_empty());
            assert!(gate.leave_held("库", &paths).is_empty());
            gate.restart("库");
        }
    }

    /// 两次同步交叠，都没做完：谁先结束都一样，记着的一个不少；做完的一次才换掉。
    #[test]
    fn unfinished_syncs_that_overlap_keep_everything_held() {
        let paths = ["新/a.png", "新/b.png", "新/c.png"].map(str::to_string);
        for ended in [Ended::Failed, Ended::Cancelled] {
            let gate = SyncGate::default();
            gate.note_held("库", HeldMoves::default(), ended);
            assert!(gate.slots().owed.is_empty(), "没有留着的不用记");
            let a = HeldMoves::of_file("旧/a.png", "新/a.png");
            gate.note_held("库", a, Ended::Finished);
            for held in [
                HeldMoves::of_file("旧/b.png", "新/b.png"),
                HeldMoves::default(),
            ] {
                gate.note_held("库", held, ended);
            }
            let left = gate.leave_held("库", &paths.clone().into());
            assert_eq!(left, ["新/c.png".to_string()].into(), "{ended:?}");
            let c = HeldMoves::of_file("旧/c.png", "新/c.png");
            gate.note_held("库", c, Ended::Finished);
            let left = gate.leave_held("库", &paths.clone().into());
            assert_eq!(left.len(), 2, "{ended:?}");
        }
    }
}
