//! 一段动图的解码线程和它解好的帧。
//!
//! 每段动画一个线程，跟着播放头往前解，解好的帧放在一块按字节封顶的缓存里；整段放得下时放一遍就不用再解，
//! 放不下时只留播放头前后的一段。所有动图合起来同时最多解 [`RUNNING`] 帧，别的排队。
//! 解码一步只走一帧，两步之间放开名额，看句柄还在不在、播放头是不是换了地方；等解码插件时不占名额。
//! 句柄放掉、窗口看不见时线程停下，界面线程只取解好的帧，从不等解码。整段都解好以后线程收工，文件跟着关上；
//! 文件要改名、移动、删除时由界面调 [`Session::close`] 提前收工。

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::backend::services::image_codec::{AnimationFrame, FrameReader, FrameStep};

/// 同时最多解几帧。
const RUNNING: usize = 2;
/// 再大的画面也至少留这么多帧：正在放的和下一帧。
const FEWEST: usize = 2;

/// 解好的一帧，不透明的 RGBA。
#[derive(Debug)]
pub(crate) struct Frame {
    pub delay_ms: u32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl From<AnimationFrame> for Frame {
    fn from(frame: AnimationFrame) -> Self {
        Self {
            delay_ms: frame.delay_ms,
            width: frame.image.width(),
            height: frame.image.height(),
            rgba: frame.image.into_raw(),
        }
    }
}

/// 界面这一头的句柄。最后一份放掉时解码线程收工。
#[derive(Clone)]
pub(crate) struct Session(Arc<Handle>);

struct Handle(Arc<Shared>);

impl Drop for Handle {
    fn drop(&mut self) {
        self.0.change(|inner| inner.closed = true);
    }
}

impl std::fmt::Debug for Session {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Session({})", self.id())
    }
}

/// 两头共用的状态。
pub(crate) struct Shared {
    pub id: u64,
    /// 缓存最多多少字节。
    budget: usize,
    inner: Mutex<Inner>,
    changed: Condvar,
}

#[derive(Default)]
struct Inner {
    /// 播放头要的那一帧。
    want: usize,
    /// 一共几帧。后面的解不出来时变小；还没打开时没有。
    total: Option<usize>,
    frames: BTreeMap<usize, Arc<Frame>>,
    bytes: usize,
    /// 播放头在等 `want`，解好了要叫醒界面。
    awaited: bool,
    /// 看不见，先不解。
    resting: bool,
    closed: bool,
    /// 解码线程还在，文件可能开着。
    working: bool,
}

/// 解码线程活着的凭据，线程关掉文件以后放掉它。
pub(crate) struct Working(Arc<Shared>);

impl Drop for Working {
    fn drop(&mut self) {
        self.0.change(|inner| inner.working = false);
    }
}

/// 缓存里留哪一段：播放头前面几帧，后面（含它自己）几帧。
struct Window {
    back: usize,
    ahead: usize,
}

impl Session {
    pub(crate) fn new(id: u64, budget: usize) -> Self {
        Self(Arc::new(Handle(Arc::new(Shared {
            id,
            budget,
            inner: Mutex::default(),
            changed: Condvar::new(),
        }))))
    }

    /// 交给解码线程的那一头。它不算句柄，线程留着不会让会话一直开着。
    pub(crate) fn shared(&self) -> Arc<Shared> {
        self.0.0.clone()
    }

    pub(crate) fn id(&self) -> u64 {
        self.0.0.id
    }

    /// 一共几帧；还没打开时没有。
    pub(crate) fn total(&self) -> Option<usize> {
        self.0.0.lock().total
    }

    /// 播放头到了 `index`：解好了就给，没解好时记下在等，解好以后叫醒界面。
    pub(crate) fn take(&self, index: usize) -> Option<Arc<Frame>> {
        self.0.0.change(|inner| {
            inner.want = index;
            let frame = inner.frames.get(&index).cloned();
            inner.awaited = frame.is_none();
            frame
        })
    }

    /// 解码线程还没关掉文件。整段都解好、或者线程没有起来时不占文件。
    pub(crate) fn holds_file(&self) -> bool {
        self.0.0.lock().working
    }

    /// 不再解，等线程把文件关上，最多等 `limit`。返回关上了没有。
    pub(crate) fn close(&self, limit: Duration) -> bool {
        self.0.0.change(|inner| inner.closed = true);
        let shared = &self.0.0;
        let waited = shared
            .changed
            .wait_timeout_while(shared.lock(), limit, |inner| inner.working)
            .unwrap_or_else(PoisonError::into_inner);
        !waited.0.working
    }

    /// 看不见时歇着，看得见了接着解。
    pub(crate) fn rest(&self, resting: bool) {
        self.0.0.change(|inner| inner.resting = resting);
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change<T>(&self, change: impl FnOnce(&mut Inner) -> T) -> T {
        let answer = change(&mut self.lock());
        self.changed.notify_all();
        answer
    }

    /// 要起解码线程了。返回的凭据交给线程，线程关掉文件以后放掉。
    pub(crate) fn work(self: &Arc<Self>) -> Working {
        self.change(|inner| inner.working = true);
        Working(self.clone())
    }

    /// 界面已经不要了。
    pub(crate) fn closed(&self) -> bool {
        self.lock().closed
    }

    /// 等到有要解的帧。`next` 是接着往下读最省的那一帧。界面不要了、或者整段都解好了时没有。
    fn next_job(&self, next: usize) -> Option<usize> {
        let mut inner = self.lock();
        loop {
            if inner.closed || inner.complete(self.budget) {
                return None;
            }
            if !inner.resting
                && let Some(index) = inner.missing(self.budget, next)
            {
                return Some(index);
            }
            inner = self
                .changed
                .wait(inner)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// 存下一帧，挤掉离播放头远的。返回界面是不是正等着它。
    fn store(&self, index: usize, frame: Frame) -> bool {
        self.change(|inner| {
            inner.bytes += frame.rgba.len();
            inner.frames.insert(index, Arc::new(frame));
            inner.trim(self.budget);
            index == inner.want && std::mem::take(&mut inner.awaited)
        })
    }

    /// 从 `index` 起解不出来，动画到它前面为止。
    fn cut(&self, index: usize) {
        self.change(|inner| {
            inner.total = Some(index);
            inner.frames.retain(|at, _| *at < index);
            inner.bytes = inner.frames.values().map(|frame| frame.rgba.len()).sum();
            inner.awaited = false;
            // 一帧都没有，没什么可等的了。
            inner.closed |= index == 0;
        });
    }
}

impl Inner {
    /// 整段都在缓存里，也放得下：以后不会再挤掉哪一帧，不用再读文件。
    fn complete(&self, budget: usize) -> bool {
        self.total == Some(self.frames.len()) && self.window(budget).is_none()
    }

    /// 按已经解出的帧多大，算缓存里放得下哪一段。整段放得下时没有。
    fn window(&self, budget: usize) -> Option<Window> {
        let total = self.total.unwrap_or(0);
        let each = self.bytes / self.frames.len().max(1);
        let room = (budget / each.max(1)).max(FEWEST);
        if room >= total {
            return None;
        }
        // 往回一帧一帧看时不用每次从头解，留四分之一给前面的。
        let back = room / 4;
        Some(Window {
            back,
            ahead: room - back,
        })
    }

    /// 接下来解哪一帧。
    ///
    /// 播放头那一帧在时，往后补满这一段，过了末尾接着从头。不在时先解到它：解码只能往前走，已经走过头
    /// 就得从头来，所以顺路把它前面的几帧也留下，接着往回看就不用再来一遍。
    fn missing(&self, budget: usize, next: usize) -> Option<usize> {
        let total = self.total.filter(|total| *total > 0)?;
        let want = self.want.min(total - 1);
        let (back, ahead) = match self.window(budget) {
            Some(window) => (window.back, window.ahead),
            None => (total, total),
        };
        let absent = |index: &usize| !self.frames.contains_key(index);
        if !absent(&want) {
            return (1..ahead).map(|step| (want + step) % total).find(absent);
        }
        let passed = if next <= want { next } else { 0 };
        (want.saturating_sub(back).max(passed)..=want).find(absent)
    }

    fn trim(&mut self, budget: usize) {
        let (Some(window), Some(total)) = (self.window(budget), self.total) else {
            return;
        };
        let want = self.want;
        self.frames.retain(|index, _| {
            let ahead = (index + total - want % total) % total;
            ahead < window.ahead || total - ahead <= window.back
        });
        self.bytes = self.frames.values().map(|frame| frame.rgba.len()).sum();
    }
}

/// 所有动图合起来同时能解几帧。
pub(crate) struct Gate {
    running: Mutex<usize>,
    freed: Condvar,
    limit: usize,
}

pub(crate) static GATE: Gate = Gate::new(RUNNING);

struct Turn<'a>(&'a Gate);

impl Gate {
    pub(crate) const fn new(limit: usize) -> Self {
        Self {
            running: Mutex::new(0),
            freed: Condvar::new(),
            limit,
        }
    }

    fn enter(&self) -> Turn<'_> {
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        while *running >= self.limit {
            running = self
                .freed
                .wait(running)
                .unwrap_or_else(PoisonError::into_inner);
        }
        *running += 1;
        Turn(self)
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut running = self
            .0
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *running -= 1;
        self.0.freed.notify_one();
    }
}

/// 解码线程做的事，到句柄放掉或者整段解好为止。界面等着的那一帧解好、或者动画到头了，叫一次 `ready`。
pub(crate) fn run(
    shared: &Shared,
    reader: &mut dyn FrameReader,
    gate: &Gate,
    name: &str,
    ready: impl Fn(),
) {
    let total = reader.info().frames;
    shared.change(|inner| inner.total = Some(total));
    let mut next = 0;
    // 正往后走，路过到第几帧了；这时出错是它坏了，不是要的那一帧。
    let mut passing = None;
    // 每走一步都重新问要哪一帧，往后跳很多帧的途中也能停下或改主意。
    while let Some(index) = shared.next_job(next) {
        let step = reader.prepare(index).and_then(|()| {
            let _turn = gate.enter();
            reader.step(index)
        });
        match step {
            Ok(FrameStep::Passed(at)) => {
                next = at;
                passing = Some(at);
            }
            Ok(FrameStep::Ready(frame)) => {
                next = index + 1;
                passing = None;
                if shared.store(index, frame.into()) {
                    ready();
                }
            }
            Err(error) => {
                let broken = passing.take().map_or(index, |at| index.min(at));
                eprintln!("Nana 动图第 {} 帧起解不出来：{name}：{error}", broken + 1);
                next = 0;
                shared.cut(broken);
                ready();
            }
        }
    }
}

#[cfg(any(test, feature = "acceptance"))]
impl Shared {
    /// 直接放进解好的帧，不开线程。
    pub(crate) fn fill(&self, frames: Vec<Frame>) {
        self.change(|inner| inner.total = Some(frames.len()));
        for (index, frame) in frames.into_iter().enumerate() {
            self.store(index, frame);
        }
    }
}

#[cfg(test)]
impl Session {
    pub(crate) fn cached(&self) -> Vec<usize> {
        self.0.0.lock().frames.keys().copied().collect()
    }

    pub(crate) fn resting(&self) -> bool {
        self.0.0.lock().resting
    }
}
