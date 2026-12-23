//! 把确认的移动排成一步一步的计划。
//!
//! 一步只做一件事：新建一层文件夹，或者把一个文件从一处移到另一处。每一步都存库，所以换位置要借的临时名字
//! 也是单独的一步，断在哪里都能从记录里看出来。

use super::disk::{folded, occupied};
use super::*;

/// 换位置时借用的临时名字的前缀。
pub(super) const TEMPORARY_PREFIX: &str = "~momobako-organize-";

/// 一个文件要从哪到哪。
#[derive(Debug, Clone)]
pub(super) struct Relocation {
    pub asset_id: String,
    pub from: String,
    pub to: String,
}

/// 计划里的一步。`asset_id` 和 `from` 空着的是新建文件夹 `to`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PlannedStep {
    pub asset_id: String,
    pub from: String,
    pub to: String,
}

/// 排次序。
///
/// 算法：新位置没有被这一批里别的文件占着的先移，移走以后等着它旧位置的文件就能移了；一轮下来还剩的互相
/// 等着（甲换乙、乙换甲，或者只改大小写），让其中一个先改成临时名字，把环打开，最后再从临时名字移到新位置。
/// 要用的文件夹不存在时，在第一次用到它之前新建。
pub(super) fn arrange(root: &Path, plan_id: &str, moves: Vec<Relocation>) -> Vec<PlannedStep> {
    let mut by_source = HashMap::<String, Vec<usize>>::new();
    for (index, item) in moves.iter().enumerate() {
        by_source.entry(folded(&item.from)).or_default().push(index);
    }
    // 每个文件还在等几个位置让出来；自己占着（只改大小写）也算。
    let mut waits = vec![0_usize; moves.len()];
    let mut waiting = vec![Vec::new(); moves.len()];
    for (index, item) in moves.iter().enumerate() {
        for blocker in by_source.get(&folded(&item.to)).into_iter().flatten() {
            waits[index] += 1;
            waiting[*blocker].push(index);
        }
    }
    let mut steps = Vec::new();
    let mut folders = FolderSteps::new(root);
    let mut ready = (0..moves.len())
        .filter(|index| waits[*index] == 0)
        .collect::<VecDeque<_>>();
    // 借了临时名字的文件现在在哪。
    let mut parked = HashMap::<usize, String>::new();
    let mut vacated = vec![false; moves.len()];
    let mut finished = vec![false; moves.len()];
    let mut next = 0;
    loop {
        while let Some(index) = ready.pop_front() {
            let item = &moves[index];
            folders.ensure(&parent_relative_path(&item.to), &mut steps);
            steps.push(PlannedStep {
                asset_id: item.asset_id.clone(),
                from: parked.remove(&index).unwrap_or_else(|| item.from.clone()),
                to: item.to.clone(),
            });
            finished[index] = true;
            release(index, &mut vacated, &mut waits, &waiting, &mut ready);
        }
        while next < moves.len() && (finished[next] || vacated[next]) {
            next += 1;
        }
        if next == moves.len() {
            return steps;
        }
        let item = &moves[next];
        let temporary = temporary_path(plan_id, next, &item.from);
        steps.push(PlannedStep {
            asset_id: item.asset_id.clone(),
            from: item.from.clone(),
            to: temporary.clone(),
        });
        parked.insert(next, temporary);
        release(next, &mut vacated, &mut waits, &waiting, &mut ready);
    }
}

/// 一个文件让出了旧位置：等着它的少等一个，不用等的排进队里。
fn release(
    index: usize,
    vacated: &mut [bool],
    waits: &mut [usize],
    waiting: &[Vec<usize>],
    ready: &mut VecDeque<usize>,
) {
    if std::mem::replace(&mut vacated[index], true) {
        return;
    }
    for waiter in &waiting[index] {
        waits[*waiter] -= 1;
        if waits[*waiter] == 0 {
            ready.push_back(*waiter);
        }
    }
}

/// 同一个文件夹里的临时名字，扩展名照旧。
fn temporary_path(plan_id: &str, index: usize, path: &str) -> String {
    let extension = Path::new(path)
        .extension()
        .map(|value| format!(".{}", value.to_string_lossy()))
        .unwrap_or_default();
    join_relative_path(
        &parent_relative_path(path),
        &format!("{TEMPORARY_PREFIX}{plan_id}-{index}{extension}"),
    )
}

/// 这条路径是不是整理借用的临时名字。
pub(super) fn is_temporary(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .is_some_and(|name| name.starts_with(TEMPORARY_PREFIX))
}

/// 已经有的、或者已经排进计划的文件夹。
struct FolderSteps {
    root: PathBuf,
    known: HashSet<String>,
}

impl FolderSteps {
    fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            known: HashSet::from([String::new()]),
        }
    }

    fn ensure(&mut self, folder: &str, steps: &mut Vec<PlannedStep>) {
        if self.known.contains(folder) {
            return;
        }
        self.ensure(&parent_relative_path(folder), steps);
        if !occupied(&self.root.join(folder)) {
            steps.push(PlannedStep {
                asset_id: String::new(),
                from: String::new(),
                to: folder.to_string(),
            });
        }
        self.known.insert(folder.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arranged(moves: &[(&str, &str)]) -> Vec<(String, String)> {
        let moves = moves
            .iter()
            .map(|(from, to)| Relocation {
                asset_id: from.to_string(),
                from: from.to_string(),
                to: to.to_string(),
            })
            .collect();
        arrange(Path::new("/不存在的资源库"), "p", moves)
            .into_iter()
            .map(|step| (step.from, step.to))
            .collect()
    }

    fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
        items
            .iter()
            .map(|(from, to)| (from.to_string(), to.to_string()))
            .collect()
    }

    /// 接龙的从尾巴开始移，不用临时名字；互换和只改大小写各借一次；文件夹只建一遍。
    #[test]
    fn steps_never_run_into_each_other() {
        assert_eq!(
            arranged(&[("a", "b"), ("b", "c"), ("c", "d/e/c")]),
            pairs(&[
                ("", "d"),
                ("", "d/e"),
                ("c", "d/e/c"),
                ("b", "c"),
                ("a", "b")
            ])
        );
        assert_eq!(
            arranged(&[("a.x", "b.x"), ("b.x", "a.x")]),
            pairs(&[
                ("a.x", "~momobako-organize-p-0.x"),
                ("b.x", "a.x"),
                ("~momobako-organize-p-0.x", "b.x"),
            ])
        );
        assert_eq!(
            arranged(&[("d/a", "d/A")]),
            pairs(&[
                ("d/a", "d/~momobako-organize-p-0"),
                ("", "d"),
                ("d/~momobako-organize-p-0", "d/A"),
            ])
        );
        assert!(is_temporary("d/~momobako-organize-p-0"));
        assert!(!is_temporary("~momobako-organize-/d"));
    }
}
