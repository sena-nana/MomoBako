//! 静默重查正在看的智能文件夹或条件：列表不换成读取中，选择和说明都留着。
//!
//! 改素材、同步、内容版本变了都会来请，十万件的库查一次要一两百毫秒，还要重铺一遍。所以同时只查一次，两次之间
//! 至少隔 [`REQUERY_GAP_MS`]，中间来请的并成一次。
//!
//! 没查成的隔一会儿再查，和读内容一样最多再试 [`RETRIES`] 次、一次比一次等得久，都不成才写进状态区。同一个内容版本
//! 只来请一次重查，不再试的话列表会一直停在旧次序。
//!
//! 每次查询有自己的号（[`SidebarState::query_seq`]），条件、排序换过以后，先发出的那次回来不算。

use super::SidebarState;
use crate::shell::collections::Unrecorded;
use crate::shell::files::content::{RETRIES, RETRY_MS};

/// 两次静默重查之间至少隔这么久。
pub(super) const REQUERY_GAP_MS: u64 = 1_000;

/// 静默重查的状态。
#[derive(Clone, Debug, Default)]
pub(super) struct Requery {
    /// 在途的查询是静默的：列表留在原处，结果回来也不清选择。
    quiet: bool,
    /// 有查询在途时又改过素材，那次回来以后再查一次。
    again: bool,
    clock_ms: u64,
    last_ms: Option<u64>,
    due_ms: Option<u64>,
    /// 连着几次没查成。
    tries: u64,
    /// 哪里的次序是刚排的，后端还没记好，和看着它的那个视图：先不重查，记好以后总要查一次。
    held: Option<(Unrecorded, String)>,
}

impl SidebarState {
    /// 最近一次发出的查询，结果带着同一个号才用。
    pub(in crate::shell) fn query_seq(&self) -> u64 {
        self.query_seq
    }

    /// 发出一次新的查询：在途的和等着的静默重查都由它代替。返回它的号。
    pub(super) fn next_query(&mut self) -> u64 {
        let requery = &mut self.requery;
        (requery.quiet, requery.again, requery.due_ms) = (false, false, None);
        requery.tries = 0;
        requery.held = None;
        self.query_seq += 1;
        self.query_seq
    }

    /// 眼前的结果当场排好了：在途的查询作废，记好以前不重查。
    pub(in crate::shell) fn hold_order(&mut self, at: Unrecorded) {
        self.next_query();
        self.smart_loading = false;
        self.requery.held = self.active_smart_folder_id.clone().map(|view| (at, view));
    }

    /// 这一处定下来了，不管现在看着哪里都不再挡。
    pub(in crate::shell) fn release_order(&mut self, at: &Unrecorded) {
        self.requery.held.take_if(|(held, _)| held == at);
    }

    /// 改过素材、发现文件变了以后请一次重查。查询在途时等它回来，刚查过时等到间隔够了。
    pub(in crate::shell) fn requery_quietly(&mut self) {
        let requery = &mut self.requery;
        let active = self.active_smart_folder_id.as_ref();
        let mut held = requery.held.iter();
        if held.any(|(_, view)| Some(view) == active) {
            return;
        }
        if self.smart_loading || requery.quiet {
            requery.again = true;
            return;
        }
        let ready = requery.last_ms.map(|last| last + REQUERY_GAP_MS);
        match ready.filter(|ready| *ready > requery.clock_ms) {
            Some(ready) => requery.due_ms = Some(ready),
            None => self.requery_now(),
        }
    }

    fn requery_now(&mut self) {
        self.requery.due_ms = None;
        let Some(repo_id) = self.bound_repo_id.clone() else {
            return;
        };
        let seed = self.shown_result().and_then(|shown| shown.seed);
        let tries = self.requery.tries;
        self.query_with(&repo_id, seed);
        self.requery.tries = tries;
        self.requery.quiet = std::mem::take(&mut self.smart_loading);
        self.requery.last_ms = Some(self.requery.clock_ms);
    }

    /// 时钟走 `step_ms`，等着的重查到点就发。
    pub(crate) fn tick_requery(&mut self, step_ms: u64) {
        self.pass_requery_time(step_ms);
        let requery = &self.requery;
        if requery.due_ms.is_some_and(|due| due <= requery.clock_ms) {
            self.requery_now();
        }
    }

    pub(crate) fn pass_requery_time(&mut self, step_ms: u64) {
        self.requery.clock_ms += step_ms;
    }

    /// 等着的重查还有多久。
    pub(crate) fn requery_due_in(&self) -> Option<u64> {
        let due = self.requery.due_ms?;
        Some(due.saturating_sub(self.requery.clock_ms))
    }

    /// 在途的查询是静默的。
    pub(super) fn requerying(&self) -> bool {
        self.requery.quiet
    }

    /// 查询在途时有没有又来请过，取走。
    pub(super) fn take_again(&mut self) -> bool {
        std::mem::take(&mut self.requery.again)
    }

    /// 静默重查的结果回来了：又改过或者没查到时不用它，列表留着原来的。没查到的过一会儿再查，
    /// 试够了次数才写进状态区。返回这份结果用不用。
    pub(super) fn settle_quiet(&mut self, error: Option<&String>) -> bool {
        let requery = &mut self.requery;
        requery.quiet = false;
        let Some(error) = error else {
            requery.tries = 0;
            if self.take_again() {
                self.requery_quietly();
                return false;
            }
            return true;
        };
        requery.tries += 1;
        let tries = requery.tries;
        eprintln!("Nana 第 {tries} 次重查智能文件夹失败，列表留着原来的：{error}");
        if tries > RETRIES {
            requery.tries = 0;
            self.smart_error.clone_from(error);
        } else {
            requery.due_ms = Some(requery.clock_ms + RETRY_MS * tries);
        }
        // 在途时又来请过的是新的一次，不用等那么久。
        if self.take_again() {
            self.requery_quietly();
        }
        false
    }
}
