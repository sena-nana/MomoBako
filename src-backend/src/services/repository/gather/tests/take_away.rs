//! 移走原文件：分不清是不是同一个文件的不删，断在哪一步都不会让用户的文件藏在临时名字底下。

use super::watch::Post;
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// 库外和库里各一份一样的，再加上中断以后会用到的动作。
struct Pair {
    yard: Yard,
    original: PathBuf,
    kept: PathBuf,
}

impl Pair {
    fn new(name: &str) -> Self {
        let yard = Yard::new(name);
        let kept = yard.bench.folder.join("图/a.png");
        let original = yard.outside.join("夹/a.png");
        fs::create_dir_all(original.parent().expect("parent")).expect("folder");
        fs::copy(&kept, &original).expect("copy");
        Self {
            yard,
            original,
            kept,
        }
    }

    fn take(&self, entry: &Path, file: &Path) -> Result<(), String> {
        let original = Original {
            entry,
            file,
            stamp: None,
        };
        take_away(
            &self.yard.bench.state,
            &original,
            &self.kept,
            &NeverCancelled,
        )
    }

    /// 走到 `point` 时断电。
    fn crash(&self, point: &'static str, entry: &Path) {
        test_support::set_operation_crash(Some((point, 0)));
        let crashed = catch_unwind(AssertUnwindSafe(|| self.take(entry, &self.original)));
        test_support::set_operation_crash(None);
        assert!(crashed.is_err(), "{point}");
        assert!(!self.original.exists(), "{point}");
        assert_eq!(self.slips(), 1, "{point}");
    }

    fn settle(&self, source: Option<&Path>) -> HashMap<PathBuf, String> {
        settle_left(&self.yard.bench.state, source)
    }

    fn slips(&self) -> usize {
        let folder = self.yard.bench.state.root_path().join("taking-away");
        fs::read_dir(folder).map_or(0, Iterator::count)
    }

    fn names(&self, folder: &str) -> Vec<String> {
        let entries = fs::read_dir(self.yard.outside.join(folder)).expect("list");
        let names = entries.flatten().map(|entry| entry.file_name());
        let mut names = names
            .map(|name| name.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        names.sort();
        names
    }
}

/// 从另一个挂载点看过去盘号不同、路径也看不出来，其实就是库里那份：不删，名字也改回来。
#[cfg(unix)]
#[test]
fn the_library_file_seen_through_another_mount_stays() {
    let pair = Pair::new("away-mount");
    let door = pair.yard.outside.join("门");
    std::os::unix::fs::symlink(pair.yard.bench.folder.join("图"), &door).expect("door");
    test_support::set_other_volume(Some(door.clone()));
    let before = pair.yard.bench.files();
    let through = door.join("a.png");
    let same = pair.take(&through, &through).expect_err("same file");
    // 真的是另一份的，盘号不同也照样移走。
    fs::rename(&pair.original, pair.yard.outside.join("a.png")).expect("move");
    let other = pair.yard.outside.join("a.png");
    test_support::set_other_volume(Some(other.clone()));
    let moved = pair.take(&other, &other);
    test_support::set_other_volume(None);
    assert!(same.contains("同一个文件"), "{same}");
    assert_eq!(pair.yard.bench.files(), before);
    assert_eq!(fs::read_dir(&door).expect("list").count(), 3);
    assert_eq!(moved, Ok(()));
    assert!(!other.exists());
    assert_eq!(pair.slips(), 0);
}

/// 改了名就断电：下次打开改回来。原来的名字又有别的东西了就加序号，不盖掉。
#[test]
fn a_renamed_original_gets_its_name_back() {
    let pair = Pair::new("away-crash");
    pair.crash("take-away-renamed", &pair.original);
    assert_eq!(pair.settle(None), HashMap::new());
    assert!(pair.original.is_file());

    pair.crash("take-away-renamed", &pair.original);
    fs::write(&pair.original, "后来的").expect("new file");
    assert_eq!(pair.settle(Some(&pair.yard.outside)), HashMap::new());
    assert_eq!(pair.names("夹"), ["a (2).png", "a.png"]);
    assert_eq!(fs::read_to_string(&pair.original).expect("newer"), "后来的");
    assert_eq!(pair.slips(), 0);

    // 条子写了一半就断的，什么也没动过。
    let slip = pair.yard.bench.state.root_path().join("taking-away/x.json");
    fs::write(slip, "{\"orig").expect("torn");
    assert_eq!(pair.settle(None), HashMap::new());
    assert_eq!(pair.slips(), 0);
}

/// 断电以后用户把整个文件夹改了名：在盯着的地方里找到它再改回来。
#[test]
fn a_renamed_original_is_found_after_its_folder_moved() {
    let pair = Pair::new("away-folder-moved");
    pair.crash("take-away-renamed", &pair.original);
    let outside = &pair.yard.outside;
    fs::rename(outside.join("夹"), outside.join("新夹")).expect("move");
    assert_eq!(pair.settle(None).len(), 1, "不知道去哪找，先留着");
    assert_eq!(pair.settle(Some(outside)), HashMap::new());
    assert_eq!(pair.names("新夹"), ["a.png"]);
    assert_eq!(pair.slips(), 0);
}

/// Eagle 一件素材一个文件夹：核对过以后断电的接着删完；库里那份变了的改回来。
#[test]
fn a_confirmed_folder_is_removed_after_a_crash() {
    let pair = Pair::new("away-eagle");
    let entry = pair.yard.outside.join("夹");
    fs::write(entry.join("metadata.json"), "{}").expect("metadata");
    pair.crash("take-away-confirmed", &entry);
    let good = fs::read(&pair.kept).expect("kept");
    fs::write(&pair.kept, "坏了").expect("damage");
    assert_eq!(pair.settle(None), HashMap::new());
    assert_eq!(pair.names("夹"), ["a.png", "metadata.json"]);

    fs::write(&pair.kept, good).expect("mend");
    pair.crash("take-away-confirmed", &entry);
    assert_eq!(pair.settle(None), HashMap::new());
    assert_eq!(pair.names(""), [""; 0]);
    assert!(pair.kept.is_file());
}

/// 改不回来的写进规则，重开程序也还在，直到改回来、移走。
#[test]
fn a_name_that_cannot_be_restored_is_reported() {
    let mut post = Post::new("away-stuck", |request| request.move_original = true);
    let original = post.write("搬.png", "要搬的");
    post.look(0);
    test_support::set_operation_crash(Some(("take-away-renamed", 0)));
    let crashed = catch_unwind(AssertUnwindSafe(|| post.look(2)));
    test_support::set_operation_crash(None);
    assert!(crashed.is_err());
    test_support::set_put_back_fails(true);
    let problems = (0..2).map(|_| {
        let root = post.yard.bench.state.root_path();
        post.yard.bench.state = RepositoryState::from_root(root);
        post.look(60);
        post.look(60);
        post.rule().problem.unwrap_or_default()
    });
    let problems = problems.collect::<Vec<_>>();
    test_support::set_put_back_fails(false);
    for problem in problems {
        assert!(
            problem.contains("「搬.png」现在叫「.momobako-moved-"),
            "{problem}"
        );
    }
    post.look(60);
    post.look(60);
    assert_eq!(post.rule().problem, None);
    assert!(!original.exists() && post.has("图/搬.png"));
    assert_eq!(fs::read_dir(&post.yard.outside).expect("list").count(), 0);
}

/// 退出时不等大文件读完：每块看一眼，停了就不动它。
#[test]
fn stopping_leaves_the_original_alone() {
    struct StopAfter(AtomicUsize);
    impl CancellationCheck for StopAfter {
        fn is_cancelled(&self) -> bool {
            let left = self
                .0
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                    left.checked_sub(1)
                });
            left.is_err()
        }
    }
    let pair = Pair::new("away-stop");
    for file in [&pair.kept, &pair.original] {
        fs::write(file, vec![7; 1024 * 1024]).expect("big");
    }
    let original = Original {
        entry: &pair.original,
        file: &pair.original,
        stamp: None,
    };
    let stop = StopAfter(AtomicUsize::new(3));
    let state = &pair.yard.bench.state;
    take_away(state, &original, &pair.kept, &stop).expect_err("stopped");
    assert!(pair.original.is_file());
    assert_eq!(pair.slips(), 0);
}
