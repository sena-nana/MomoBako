//! 在一堆指纹里找像的，分成组。
//!
//! 算法：每次拿没分组的里面最靠前的一张当头，把后面和**它**够像的收进来，不看和组里别的像不像。所以不会一个传一个，
//! 把两头不相干的串进一组；排在前面的（调用的人按从大到小排）就是组里的第一张。
//!
//! 十万张两两比是五十亿次，粗筛的 64 位单独排成一列连着扫，过得了的不到百分之一才比完整的指纹；几个线程一起扫。
//! 分批定：一批里的头各自找完再按次序收人，已经进了组的不再扫，几万张都差不多的库也不会越扫越慢。

use std::sync::atomic::{AtomicUsize, Ordering};

use super::fingerprint::{Fingerprint, COARSE};
use super::Closeness;

/// 一批这么多张一起扫。
const BATCH: usize = 256;

/// 分组，交回每组在 `pictures` 里的位置，第一个是头。
///
/// `settled` 说一组是不是已经定过「不是一回事」：定过的不出现，里面的除了头仍然可以进别的组，免得后来的一张只像其中一张时
/// 看不到。`stop` 为真时停下，交回空。
pub(in super::super) fn group_similar(
    pictures: &[Fingerprint],
    closeness: Closeness,
    settled: impl Fn(&[usize]) -> bool,
    stop: impl Fn() -> bool + Sync,
) -> Option<Vec<Vec<usize>>> {
    let coarse: Vec<u64> = pictures.iter().map(Fingerprint::coarse).collect();
    let mut grouped = vec![false; pictures.len()];
    let mut groups = Vec::new();
    let mut from = 0;
    while from < pictures.len() {
        let mut heads = Vec::with_capacity(BATCH);
        while from < pictures.len() && heads.len() < BATCH {
            if !grouped[from] {
                heads.push(from);
            }
            from += 1;
        }
        let found = scan(pictures, &coarse, &grouped, &heads, closeness, &stop)?;
        for (head, near) in heads.into_iter().zip(found) {
            if grouped[head] {
                continue;
            }
            let mut group = vec![head];
            group.extend(near.into_iter().filter(|other| !grouped[*other]));
            if group.len() < 2 || settled(&group) {
                continue;
            }
            for member in &group {
                grouped[*member] = true;
            }
            groups.push(group);
        }
    }
    Some(groups)
}

/// 每个头后面有哪些和它够像。
fn scan(
    pictures: &[Fingerprint],
    coarse: &[u64],
    grouped: &[bool],
    heads: &[usize],
    closeness: Closeness,
    stop: &(impl Fn() -> bool + Sync),
) -> Option<Vec<Vec<usize>>> {
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = Vec::new();
        loop {
            let turn = next.fetch_add(1, Ordering::Relaxed);
            let Some(&head) = heads.get(turn) else {
                return Some(done);
            };
            if stop() {
                return None;
            }
            let near = near_one(pictures, coarse, grouped, head, closeness);
            done.push((turn, near));
        }
    };
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let parts: Vec<_> = std::thread::scope(|scope| {
        let others: Vec<_> = (1..threads.min(heads.len()))
            .map(|_| scope.spawn(work))
            .collect();
        let mine = work();
        let others = others.into_iter().map(|thread| {
            thread
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        });
        std::iter::once(mine).chain(others).collect()
    });
    let mut found = vec![Vec::new(); heads.len()];
    for part in parts {
        for (turn, near) in part? {
            found[turn] = near;
        }
    }
    Some(found)
}

fn near_one(
    pictures: &[Fingerprint],
    coarse: &[u64],
    grouped: &[bool],
    head: usize,
    closeness: Closeness,
) -> Vec<usize> {
    let mine = coarse[head];
    let rest = coarse[head + 1..].iter().zip(head + 1..);
    rest.filter(|(other, _)| (**other ^ mine).count_ones() <= COARSE)
        .map(|(_, index)| index)
        .filter(|index| !grouped[*index] && pictures[head].is_like(&pictures[*index], closeness))
        .collect()
}
