//! 失败计数和退避：决定插件进程或会话什么时候可以重新拉起、什么时候放弃。

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::services::plugin_error::{PluginCallError, PROCESS_BACKOFF, PROCESS_UNAVAILABLE};

/// 重启策略。第 n 次失败后等 `backoff[n - 1]`；窗口内失败次数超过 `backoff` 的长度就放弃。
#[derive(Clone, Debug)]
pub(super) struct RestartPolicy {
    pub(super) backoff: Vec<Duration>,
    pub(super) window: Duration,
}

impl Default for RestartPolicy {
    fn default() -> Self {
        Self {
            backoff: [0, 1, 2, 4, 8].map(Duration::from_secs).to_vec(),
            window: Duration::from_secs(600),
        }
    }
}

/// 一个进程或会话的失败记录。放弃以后不再恢复，重载插件时换新的记录。
pub(super) struct RestartTracker {
    policy: RestartPolicy,
    failures: VecDeque<Instant>,
    retry_at: Option<Instant>,
    last_reason: Option<String>,
    given_up: Option<String>,
}

impl RestartTracker {
    pub(super) fn new(policy: RestartPolicy) -> Self {
        Self {
            policy,
            failures: VecDeque::new(),
            retry_at: None,
            last_reason: None,
            given_up: None,
        }
    }

    /// 记一次失败，返回是否已经放弃。窗口以外的失败不再计数。
    pub(super) fn record_failure(&mut self, reason: &str, now: Instant) -> bool {
        while self
            .failures
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) >= self.policy.window)
        {
            self.failures.pop_front();
        }
        self.failures.push_back(now);
        self.last_reason = Some(reason.to_string());
        match self.policy.backoff.get(self.failures.len() - 1) {
            Some(delay) => {
                self.retry_at = Some(now + *delay);
                false
            }
            None => {
                self.given_up = Some(format!(
                    "插件连续失败 {} 次，已停止重启，重载插件后恢复。最近一次：{reason}",
                    self.failures.len()
                ));
                true
            }
        }
    }

    /// 现在能不能拉起；不能时返回明确的原因，不在这里等。
    pub(super) fn check(&self, now: Instant) -> Result<(), PluginCallError> {
        if let Some(reason) = &self.given_up {
            return Err(PluginCallError::new(PROCESS_UNAVAILABLE, reason.clone()));
        }
        match self.retry_at {
            Some(at) if at > now => Err(PluginCallError::new(
                PROCESS_BACKOFF,
                format!(
                    "插件刚失败过，{} 毫秒后才能重新启动。最近一次：{}",
                    (at - now).as_millis().max(1),
                    self.last_reason.as_deref().unwrap_or("未知原因")
                ),
            )),
            _ => Ok(()),
        }
    }

    pub(super) fn given_up(&self) -> Option<&str> {
        self.given_up.as_deref()
    }

    pub(super) fn failure_count(&self) -> usize {
        self.failures.len()
    }

    pub(super) fn last_reason(&self) -> Option<&str> {
        self.last_reason.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_back_off_then_give_up_and_old_ones_expire() {
        let policy = RestartPolicy {
            backoff: vec![Duration::ZERO, Duration::from_secs(1)],
            window: Duration::from_secs(60),
        };
        let start = Instant::now();
        let mut tracker = RestartTracker::new(policy.clone());
        assert!(tracker.check(start).is_ok());
        assert!(!tracker.record_failure("一", start));
        assert!(tracker.check(start).is_ok(), "第一次失败后立即可以重启");
        assert!(!tracker.record_failure("二", start));
        assert_eq!(tracker.check(start).unwrap_err().code, PROCESS_BACKOFF);
        assert!(tracker.check(start + Duration::from_secs(1)).is_ok());
        assert!(tracker.record_failure("三", start + Duration::from_secs(2)));
        let error = tracker.check(start + Duration::from_secs(500)).unwrap_err();
        assert_eq!(error.code, PROCESS_UNAVAILABLE);
        assert!(error.message.contains('三'));

        let mut spaced = RestartTracker::new(policy);
        for minute in 0..10 {
            assert!(!spaced.record_failure("偶发", start + Duration::from_secs(60 * minute)));
        }
    }
}
