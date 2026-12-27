//! 限着记的日志：没配过对的人也能引出来的拒绝，同一种一分钟最多记一条，内容截短，不让人把日志撑大。

use super::log;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const GAP: Duration = Duration::from_secs(60);
/// 别人写的内容最多记几个字。
const LONGEST: usize = 100;

/// 几种拒绝各算各的。
#[derive(Default)]
pub(super) struct Quiet {
    /// 不是本机程序发来的。
    pub(super) refused: Gate,
    /// 钥匙对、来源不对。
    pub(super) mismatched: Gate,
    /// 名单读不出来。
    pub(super) unreadable: Gate,
}

/// 上次记的时刻，和那以后没记的条数。
#[derive(Default)]
pub(super) struct Gate(Mutex<(Option<Instant>, usize)>);

impl Gate {
    /// 该不该记。该记时返回上次以来略过了几条。
    fn pass(&self, now: Instant) -> Option<usize> {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if state.0.is_some_and(|last| now - last < GAP) {
            state.1 += 1;
            return None;
        }
        state.0 = Some(now);
        Some(std::mem::take(&mut state.1))
    }

    pub(super) fn log(&self, action: &str, message: &str, mut context: serde_json::Value) {
        if let Some(skipped) = self.pass(Instant::now()) {
            context["skipped"] = skipped.into();
            log(action, message, context);
        }
    }
}

/// 别人写的内容，截短了再进日志。
pub(super) fn excerpt(text: &str) -> String {
    let mut short = text.chars().take(LONGEST).collect::<String>();
    if short.len() < text.len() {
        short.push('…');
    }
    short
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_refusals_are_counted_instead_of_logged() {
        let gate = Gate::default();
        let start = Instant::now();
        assert_eq!(gate.pass(start), Some(0));
        for second in 0..50 {
            assert_eq!(gate.pass(start + Duration::from_secs(second)), None);
        }
        assert_eq!(gate.pass(start + GAP), Some(50));
        assert_eq!(gate.pass(start + GAP * 2), Some(0));
        assert_eq!(excerpt("短"), "短");
        assert_eq!(excerpt(&"字".repeat(5000)).chars().count(), LONGEST + 1);
    }
}
