//! 移走原文件：分不清是不是同一个文件的不删，断在哪一步都不会让用户的文件藏在临时名字底下。

use super::watch::Post;
use super::*;
use std::sync::atomic::AtomicUsize;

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
            kept: self.kept.clone(),
            rule_id: Some("规则"),
        };
        take_away(&self.yard.bench.state, &[original], &NeverCancelled).remove(0)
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
        let whose = source.map_or(Whose::Others(&[]), |source| Whose::Rule("规则", source));
        settle_left(&self.yard.bench.state, &whose)
    }

    /// 断电以后还叫着临时名字的那个。
    fn aside(&self, folder: &str) -> PathBuf {
        let names = self.names(folder).into_iter();
        let mut names = names.filter(|name| name.starts_with(".momobako-moved-"));
        let name = names.next().expect("renamed aside");
        self.yard.outside.join(folder).join(name)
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

    // 没写完的条子，那时什么也没动过；坏了的留在一边，不删。
    let folder = pair.yard.bench.state.root_path().join("taking-away");
    fs::write(folder.join("x.part"), "{\"orig").expect("torn");
    fs::write(folder.join("y.json"), "坏了").expect("damaged");
    assert_eq!(pair.settle(None), HashMap::new());
    assert_eq!(pair.settle(None), HashMap::new());
    assert!(!folder.join("x.part").exists() && folder.join("y.unreadable").is_file());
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

/// 写了核对过了以后断电，用户又改过那个临时名字的文件：改回来，不删。
#[test]
fn what_was_edited_after_a_crash_is_not_removed() {
    let pair = Pair::new("away-edited");
    pair.crash("take-away-confirmed", &pair.original);
    fs::write(pair.aside("夹"), "用户改过的").expect("edit");
    assert_eq!(pair.settle(None), HashMap::new());
    let edited = fs::read_to_string(&pair.original).expect("given back");
    assert_eq!((edited.as_str(), pair.slips()), ("用户改过的", 0));

    // 文件夹里哪一个变了、多了都不删；只是少了的，是上次删到一半。
    let entry = pair.yard.outside.join("夹");
    fs::copy(&pair.kept, &pair.original).expect("copy");
    fs::create_dir(entry.join("里")).expect("inner");
    let note = Path::new("里/metadata.json");
    fs::write(entry.join(note), "{}").expect("metadata");
    for (path, removed) in [(note, false), (Path::new("新的.txt"), false), (note, true)] {
        pair.crash("take-away-confirmed", &entry);
        let path = pair.aside("").join(path);
        match removed {
            true => fs::remove_file(path).expect("half removed"),
            false => fs::write(path, "改过").expect("edit"),
        }
        assert_eq!(pair.settle(None), HashMap::new());
        assert_eq!((entry.exists(), pair.slips()), (!removed, 0));
    }
    assert!(pair.kept.is_file());
}

/// 没核对过，用户自己把改了名的拿走了、文件夹还好好的：说一次，不再找。
#[test]
fn a_file_the_user_took_is_reported_once() {
    let pair = Pair::new("away-taken");
    pair.crash("take-away-renamed", &pair.original);
    fs::remove_file(pair.aside("夹")).expect("taken");
    let told = pair.settle(Some(&pair.yard.outside));
    assert!(told[&pair.original].contains("不再找"), "{told:?}");
    assert_eq!(pair.slips(), 0);
    assert_eq!(pair.settle(None), HashMap::new());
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
    // 失败过几次，隔得久了。
    post.look(60 * 60);
    post.look(60 * 60);
    assert_eq!(post.rule().problem, None);
    assert!(!original.exists() && post.has("图/搬.png"));
    assert_eq!(fs::read_dir(&post.yard.outside).expect("list").count(), 0);
}

/// 退出时不等大文件读完：每块看一眼，停了就不动它。
#[test]
fn stopping_leaves_the_original_alone() {
    let pair = Pair::new("away-stop");
    for file in [&pair.kept, &pair.original] {
        fs::write(file, vec![7; 1024 * 1024]).expect("big");
    }
    let original = Original {
        entry: &pair.original,
        file: &pair.original,
        stamp: None,
        kept: pair.kept.clone(),
        rule_id: None,
    };
    let stop = StopAfter(AtomicUsize::new(3));
    let stopped = take_away(&pair.yard.bench.state, &[original], &stop).remove(0);
    stopped.expect_err("stopped");
    assert!(pair.original.is_file());
    assert_eq!(pair.slips(), 0);
}

/// 网络盘说改名没成，其实成了：改回来，条子不留；连改回来也没成的条子留着。
#[test]
fn a_rename_that_reports_failure_but_happened_is_undone() {
    let pair = Pair::new("away-rename-lies");
    test_support::set_rename_aside_reports(true);
    let first = pair.take(&pair.original, &pair.original);
    assert!(pair.original.is_file() && pair.slips() == 0);
    test_support::set_put_back_fails(true);
    let second = pair.take(&pair.original, &pair.original);
    test_support::set_put_back_fails(false);
    test_support::set_rename_aside_reports(false);
    first.expect_err("reported");
    let second = second.expect_err("reported");
    assert!(second.contains("现在叫"), "{second}");
    assert_eq!(pair.slips(), 1);
    assert_eq!(pair.settle(None), HashMap::new());
    assert!(pair.original.is_file() && pair.slips() == 0);
}

/// 挂载点空着、换成了别的盘、连文件夹一起挪到外面：条子都留着并说明，回来以后接着改回原名。
#[test]
fn a_slip_outlives_a_missing_drive() {
    let pair = Pair::new("away-drive");
    let drive = pair.yard.outside.join("夹");
    let unplugged = pair.yard.bench.root.join("拔下来的");
    pair.crash("take-away-renamed", &pair.original);
    fs::rename(&drive, &unplugged).expect("unplug");
    fs::create_dir(&drive).expect("empty mount point");
    test_support::set_other_volume(Some(drive.clone()));
    for source in [None, Some(pair.yard.outside.as_path())] {
        let stuck = pair.settle(source);
        assert!(stuck[&pair.original].contains("都看不到"), "{stuck:?}");
    }
    // 另一个盘上正好有同名的，也不当成改回来了。
    fs::write(&pair.original, "别的盘上的").expect("other");
    let stuck = pair.settle(None);
    test_support::set_other_volume(None);
    assert_eq!(stuck.len(), 1);
    fs::remove_dir_all(&drive).expect("unmount");
    fs::rename(&unplugged, &drive).expect("plug in");
    assert_eq!(pair.settle(None), HashMap::new());
    assert_eq!(pair.names("夹"), ["a.png"]);
    assert_eq!(pair.slips(), 0);

    // 写着核对过了的，还是那个盘才算删好了。
    pair.crash("take-away-confirmed", &pair.original);
    test_support::set_other_volume(Some(drive.clone()));
    for entry in fs::read_dir(&drive).expect("list").flatten() {
        fs::remove_file(entry.path()).expect("gone");
    }
    let stuck = pair.settle(None);
    test_support::set_other_volume(None);
    assert_eq!(stuck.len(), 1);
    assert_eq!(pair.settle(None), HashMap::new());
    assert_eq!(pair.slips(), 0);
}

/// 不归哪条规则管的（Eagle 那边的），盘没接上时后台过一阵再试，不用重开程序。
#[test]
fn what_no_rule_covers_is_tried_again() {
    let mut post = Post::new("away-others", |_| {});
    let elsewhere = post.yard.bench.root.join("别的盘");
    let entry = elsewhere.join("一件.info");
    fs::create_dir_all(&entry).expect("folder");
    let file = entry.join("a.png");
    let kept = post.yard.bench.folder.join("图/a.png");
    fs::copy(&kept, &file).expect("copy");
    let original = Original {
        entry: &entry,
        file: &file,
        stamp: None,
        kept,
        rule_id: None,
    };
    test_support::set_operation_crash(Some(("take-away-renamed", 0)));
    let state = &post.yard.bench.state;
    let crashed = catch_unwind(AssertUnwindSafe(|| {
        take_away(state, &[original], &NeverCancelled)
    }));
    test_support::set_operation_crash(None);
    assert!(crashed.is_err());
    let unplugged = post.yard.bench.root.join("拔下来的");
    fs::rename(&elsewhere, &unplugged).expect("unplug");
    post.look(0);
    assert_eq!(post.rule().problem, None, "和这条规则无关");
    let wait = post.next.expect("next") - post.at;
    assert!(wait <= Duration::from_secs(60), "{wait:?}");
    fs::rename(&unplugged, &elsewhere).expect("plug in");
    post.look(60);
    assert!(file.is_file());
}

/// 一大批一起移：都移走了，库里每个文件夹一批只列一次也认得出对不上的。
#[test]
fn a_large_batch_is_moved_together() {
    let pair = Pair::new("away-batch");
    let files = (0..150).map(|number| pair.yard.outside.join(format!("{number}.png")));
    let files = files.collect::<Vec<_>>();
    for file in &files {
        fs::copy(&pair.kept, file).expect("copy");
    }
    fs::write(&files[70], "别的内容").expect("different");
    let originals = files.iter().map(|file| Original {
        entry: file,
        file,
        stamp: None,
        kept: pair.kept.clone(),
        rule_id: None,
    });
    let originals = originals.collect::<Vec<_>>();
    let results = take_away(&pair.yard.bench.state, &originals, &NeverCancelled);
    let left = results.iter().enumerate().filter(|(_, one)| one.is_err());
    assert_eq!(left.map(|(at, _)| at).collect::<Vec<_>>(), [70]);
    assert_eq!(pair.names(""), ["70.png", "夹"]);
    assert_eq!(pair.slips(), 0);
}
