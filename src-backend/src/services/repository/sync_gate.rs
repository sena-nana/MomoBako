//! 同一个资源库同时只跑一次同步。
//!
//! - 整库同步在跑时又有人要同步（打开、手动刷新、插件）：不另开一次，让正在跑的那次收尾以前再扫一遍，
//!   等它做完拿同一个结果。
//! - 正在跑的那次失败或被取消了，等着的接过来自己跑。
//! - 监听报来的变化不等，先攒着，跑完再处理（`services/runtime/watcher.rs`）。
//! - 在别的写操作里面顺带做的同步（新建、导入、文件操作以后）已经拿着写锁，等不得，不经过这里；
//!   正在分段跑的那次这时写不进去，之后每一段写以前都重新核对，见 `sync_run.rs`。

use std::sync::{Condvar, MutexGuard, PoisonError};

use super::*;

/// 等别人跑完时隔多久看一次自己有没有被取消。
const WAIT_STEP: Duration = Duration::from_millis(50);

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
}
