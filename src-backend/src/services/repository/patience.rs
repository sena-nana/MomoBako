//! 这一次最多等到什么时候。
//!
//! 平常等写锁、等别的进程、等数据库都有各自的耐心，加起来能有好几秒。关窗口时界面线程在等，几处合起来只能等到
//! 一个时刻：[`waiting_until`] 把它记在这条线程上，等的地方用 [`patience`] 问还能等多久。资源库的操作从头到尾在
//! 一条线程上做，所以不用一层层传下去。

use std::cell::Cell;
use std::time::{Duration, Instant};

use rusqlite::Connection;

thread_local! {
    static UNTIL: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// 做 `work` 的时候最多等到 `until`，空的照平常等。做完换回原来的。
pub(crate) fn waiting_until<T>(until: Option<Instant>, work: impl FnOnce() -> T) -> T {
    struct Restore(Option<Instant>);
    impl Drop for Restore {
        fn drop(&mut self) {
            UNTIL.set(self.0);
        }
    }
    let _restore = Restore(UNTIL.replace(until));
    work()
}

/// 平常等 `usual` 的地方，现在还能等多久。
pub(super) fn patience(usual: Duration) -> Duration {
    UNTIL.get().map_or(usual, |until| {
        usual.min(until.saturating_duration_since(Instant::now()))
    })
}

/// 别的连接正写着时等多久，照现在还能等的算。开连接以后又等过别的，要再叫一次。
pub(super) fn limit_busy_wait(connection: &Connection) -> Result<(), rusqlite::Error> {
    let usual = Duration::from_millis(super::utils::SQLITE_BUSY_TIMEOUT_MS);
    connection.busy_timeout(patience(usual))
}
