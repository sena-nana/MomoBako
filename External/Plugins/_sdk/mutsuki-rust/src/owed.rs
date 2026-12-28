//! 同步时没读完、下次还要再读的文件：排在后面读，总断在同一处的隔久再试。
//!
//! 算法：每个没读完的文件记下它的标记（大小和修改时间）、断在哪个文件哪个错误号、连着几次。标记没变又断在同一处的次数
//! 加一，到 [`PATIENCE`] 次就隔一阵再读，每多一次间隔翻倍；这期间直接答「没读成」，不碰磁盘上的内容。
//! 只有说不清会不会好的错误才这样数；知道是断网、被占着的每次都试，盘一接回来就读得到。记在内存里，插件重启后从头数。

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant, SystemTime},
};

use crate::disk::{Breaks, Lost};

/// 连着这么多次断在同一处，就不再每次都试。
const PATIENCE: u32 = 3;
const FIRST_PAUSE: Duration = Duration::from_secs(10 * 60);
const LONGEST_PAUSE: Duration = Duration::from_secs(6 * 3600);
/// 记这么多就清空重来。
const MOST: usize = 50_000;

/// 大小和修改时间，看不到的为空。
pub(crate) type Mark = Option<(u64, Option<SystemTime>)>;

pub(crate) fn mark(path: &Path) -> Mark {
    let info = std::fs::metadata(path).ok()?;
    Some((info.len(), info.modified().ok()))
}

/// 断在哪里：哪个文件、它的标记、错误号。
type Place = (PathBuf, Mark, Option<i32>);

struct Owed {
    mark: Mark,
    /// 断在说不清会不会好的地方才有。
    place: Option<Place>,
    times: u32,
    tried: Instant,
}

static OWED: LazyLock<Mutex<HashMap<PathBuf, Owed>>> = LazyLock::new(Mutex::default);

fn owed() -> MutexGuard<'static, HashMap<PathBuf, Owed>> {
    OWED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 断在同一处 `times` 次以后隔多久再试。
fn pause(times: u32) -> Duration {
    match times.checked_sub(PATIENCE) {
        None => Duration::ZERO,
        Some(more) => FIRST_PAUSE
            .saturating_mul(1 << more.min(10))
            .min(LONGEST_PAUSE),
    }
}

/// 上次没读完。
pub(crate) fn is_owed(file: &Path) -> bool {
    owed().contains_key(file)
}

/// 还没到再试的时候。文件或断开的那处变了就马上再试。
pub(crate) fn is_resting(file: &Path) -> bool {
    let owed = owed();
    let Some(known) = owed.get(file) else {
        return false;
    };
    let Some((place, then, _)) = &known.place else {
        return false;
    };
    known.tried.elapsed() < pause(known.times) && mark(file) == known.mark && mark(place) == *then
}

/// 这次又没读完，`breaks` 是断开的几处。
pub(crate) fn put(file: &Path, breaks: &Breaks) {
    let strange = breaks.0.iter().all(Lost::is_strange);
    let place = breaks.0.first().filter(|_| strange);
    let place = place.map(|lost| (lost.path.clone(), mark(&lost.path), lost.code));
    let mark = mark(file);
    let mut owed = owed();
    let same = owed
        .get(file)
        .filter(|known| known.mark == mark && known.place == place);
    let times = same.map_or(1, |known| known.times.saturating_add(1));
    if owed.len() >= MOST {
        owed.clear();
    }
    let new = Owed {
        mark,
        place,
        times,
        tried: Instant::now(),
    };
    owed.insert(file.to_path_buf(), new);
}

/// 读完了。
pub(crate) fn settle(file: &Path) {
    owed().remove(file);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauses_grow_up_to_a_limit() {
        assert_eq!(pause(PATIENCE - 1), Duration::ZERO);
        assert_eq!(pause(PATIENCE), FIRST_PAUSE);
        assert_eq!(pause(PATIENCE + 1), FIRST_PAUSE * 2);
        assert_eq!(pause(u32::MAX), LONGEST_PAUSE);
    }
}
