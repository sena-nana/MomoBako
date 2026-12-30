//! 排次序的先后：界面当场排好，后端一次一次地记。
//!
//! 连着拖几次时，后一次说的「放到谁前面」是照前一次排好的样子说的，所以一次只交一个，前一次记好才交下一个；换了
//! 资源库也接着交完。前一次没记成时，同一个地方后面的几次没有了依据，一起不算，退回后端真正的次序。
//!
//! 第一次给一个很大的地方排要好几秒，等过 [`SLOW_MS`] 状态区才说正在记，平常一闪就好的不说。

use std::collections::VecDeque;

use crate::backend::services::repository::{CANCELLED, OrderChange};

use super::super::ShellViewModel;
use super::super::status::FailureSource;
use super::{CollectionEffect, Place, Unrecorded, heading, order};

/// 等过这么久才说正在记次序。
const SLOW_MS: u64 = 300;

/// 改一次次序。
#[derive(Clone, Debug)]
pub(super) struct Job {
    /// 后台任务的编号，按它取消、认结果。
    task_id: String,
    pub(super) repo_id: String,
    pub(super) place: Place,
    change: OrderChange,
    /// 改好以后照不照手动的看，和改以前。
    pub(super) on: bool,
    was: bool,
}

/// 还没记好的。最前面那个已经交出去了。
#[derive(Clone, Debug, Default)]
pub(crate) struct Queue {
    jobs: VecDeque<Job>,
    seq: u64,
    waited_ms: u64,
    slow: bool,
}

impl Queue {
    pub(super) fn jobs(&self) -> impl Iterator<Item = &Job> {
        self.jobs.iter()
    }

    /// 有次序还没记好。
    pub(crate) fn busy(&self) -> bool {
        !self.jobs.is_empty()
    }

    /// 等得久了，该说一声。
    pub(crate) fn slow(&self) -> bool {
        self.slow
    }

    /// 这个地方还有没记好的。
    fn waits(&self, repo_id: &str, place: &Place) -> bool {
        let mut jobs = self.jobs.iter();
        jobs.any(|job| job.repo_id == repo_id && job.place == *place)
    }

    pub(crate) fn pass_time(&mut self, step_ms: u64) {
        if self.busy() {
            self.waited_ms += step_ms;
        }
    }

    /// 还有多久要说。
    pub(crate) fn due_in(&self) -> Option<u64> {
        (self.busy() && !self.slow).then(|| SLOW_MS.saturating_sub(self.waited_ms))
    }

    /// 时钟走 `step_ms`，刚好等够了时返回真。
    pub(crate) fn tick(&mut self, step_ms: u64) -> bool {
        self.pass_time(step_ms);
        let due = self.due_in() == Some(0);
        self.slow |= due;
        due
    }

    /// 最前面的交给后端。
    fn send(&self) -> Option<CollectionEffect> {
        self.jobs.front().map(|job| CollectionEffect::Order {
            task_id: job.task_id.clone(),
            change: job.change.clone(),
        })
    }

    /// 都记好了，下次重新计时。
    fn rest(&mut self) {
        if !self.busy() {
            (self.waited_ms, self.slow) = (0, false);
        }
    }
}

/// 排上一次改次序。`was` 是改以前这个地方照不照手动的看。
pub(super) fn push(model: &mut ShellViewModel, place: Place, change: OrderChange, was: bool) {
    let (repo_id, on) = match &change {
        OrderChange::Arrange(request) => (request.repo_id.clone(), true),
        OrderChange::SetManual(request) => (request.repo_id.clone(), request.on),
    };
    let state = &mut model.collections;
    let queue = &mut state.queue;
    queue.seq += 1;
    let idle = !queue.busy();
    queue.jobs.push_back(Job {
        task_id: format!("momobako.order.{}", queue.seq),
        repo_id,
        place,
        change,
        on,
        was,
    });
    if idle {
        state.effects.extend(queue.send());
    }
}

/// 一次改完了。记好的接着交下一个；没记成的退回去。同一个地方都记好了才重读，中间读到的次序还不全。
pub(super) fn recorded(model: &mut ShellViewModel, task_id: &str, result: Result<(), String>) {
    let state = &mut model.collections;
    let queue = &mut state.queue;
    let Some(job) = queue.jobs.pop_front_if(|job| job.task_id == task_id) else {
        eprintln!("Nana 没有在等的次序，丢掉：{task_id}");
        return;
    };
    if result.is_err() {
        let same = |other: &Job| other.repo_id == job.repo_id && other.place == job.place;
        queue.jobs.retain(|other| !same(other));
    }
    queue.rest();
    state.effects.extend(queue.send());
    let waits = queue.waits(&job.repo_id, &job.place);
    let here = state.repo_id.as_deref() == Some(job.repo_id.as_str());
    if let Err(error) = &result {
        eprintln!("Nana 次序没记成：{error}");
        if here {
            state.set_manual(&job.place, job.was);
        }
        let name = heading::called(model, &job.place);
        let what = if name.is_empty() {
            "次序".to_string()
        } else {
            format!("「{name}」的次序")
        };
        if error.contains(CANCELLED) {
            let message = format!("{what}没有记，换回原来的了");
            model.status.warn(FailureSource::Collections, message);
        } else {
            let message = format!("{what}没记下，换回原来的了：{error}");
            model.status.fail(FailureSource::Collections, message);
        }
    }
    if waits {
        return;
    }
    let at = Unrecorded {
        repo_id: job.repo_id,
        place: job.place,
    };
    // 眼前是别处、别的资源库也放开。
    order::release(model, &at);
    if here {
        order::refresh(model, &at.place);
        model.collections.reload();
    }
}
