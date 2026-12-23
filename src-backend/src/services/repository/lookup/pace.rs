//! 联网查询的节奏：每个插件每秒最多几次，被限流时等多久，等待时能取消。

use super::super::*;
use super::LookupHost;

/// 等待时隔多久看一次有没有取消。
const SLICE: Duration = Duration::from_millis(200);

/// 每个插件下一次最早什么时候能问（宿主的单调时钟）。所有查询任务共用一份。
#[derive(Default)]
pub(crate) struct RateLimiter {
    next: Mutex<HashMap<String, Duration>>,
}

impl RateLimiter {
    /// 占下一个位置，返回轮到它的时刻。占位在锁里完成，两个任务一起问也会排开。
    fn reserve(&self, plugin_id: &str, now: Duration, interval: Duration) -> Duration {
        let mut next = self.next.lock().unwrap_or_else(|error| error.into_inner());
        let slot = next.get(plugin_id).copied().unwrap_or_default().max(now);
        next.insert(plugin_id.to_string(), slot + interval);
        slot
    }

    /// 问完以后再推一次：从答复回来算起也隔够一个间隔，进程启动慢也不会挤到一起。
    fn finished(&self, plugin_id: &str, now: Duration, interval: Duration) {
        let mut next = self.next.lock().unwrap_or_else(|error| error.into_inner());
        let entry = next.entry(plugin_id.to_string()).or_default();
        *entry = (*entry).max(now + interval);
    }
}

/// 轮到了再调用插件。等待中取消时返回 `None`，没有调用。
pub(super) fn paced<T>(
    host: &dyn LookupHost,
    plugin_id: &str,
    requests_per_second: f64,
    cancellation: &dyn CancellationCheck,
    call: impl FnOnce() -> T,
) -> Option<T> {
    let interval = Duration::from_secs_f64(1.0 / requests_per_second);
    let slot = host.limiter().reserve(plugin_id, host.elapsed(), interval);
    let wait = slot.saturating_sub(host.elapsed());
    if !wait_for(host, wait, cancellation, |_| {}) {
        return None;
    }
    let answer = call();
    host.limiter().finished(plugin_id, host.elapsed(), interval);
    Some(answer)
}

/// 等一段时间，每过一秒报一次还剩几秒。取消时马上返回 `false`。
pub(super) fn wait_for(
    host: &dyn LookupHost,
    duration: Duration,
    cancellation: &dyn CancellationCheck,
    mut tick: impl FnMut(u64),
) -> bool {
    let deadline = host.elapsed() + duration;
    let mut reported = None;
    loop {
        if cancellation.is_cancelled() {
            return false;
        }
        let left = deadline.saturating_sub(host.elapsed());
        if left.is_zero() {
            return true;
        }
        let seconds = left.as_secs_f64().ceil() as u64;
        if reported != Some(seconds) {
            reported = Some(seconds);
            tick(seconds);
        }
        host.sleep(left.min(SLICE));
    }
}
