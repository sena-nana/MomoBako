//! 在真的资源库里找一样的。

use super::super::test_support::*;
use super::*;

/// 一个同步过的资源库。
pub(super) struct Shelf {
    pub(super) state: RepositoryState,
    pub(super) root: PathBuf,
    pub(super) repo_root: PathBuf,
    pub(super) repo_id: String,
}

impl Shelf {
    pub(super) fn new(label: &str, files: &[(&str, &str)]) -> Self {
        let (state, root, repo_root, _) = create_test_state(label);
        for (path, content) in files {
            let path = repo_root.join(path);
            fs::create_dir_all(path.parent().expect("上一层")).expect("建文件夹");
            fs::write(path, content).expect("写文件");
        }
        let repo_id = create_repository_without_initial_sync(&state, &repo_root);
        let shelf = Self {
            state,
            root,
            repo_root,
            repo_id,
        };
        shelf.sync();
        shelf
    }

    pub(super) fn sync(&self) {
        let request = SyncRequest {
            repo_id: self.repo_id.clone(),
        };
        self.state.sync_repository(request).expect("同步");
    }

    pub(super) fn open(&self) -> Connection {
        let repo = self.state.load_repository_record(&self.repo_id);
        self.state
            .open_repository_connection(&repo.expect("资源库"))
            .expect("打开")
    }

    pub(super) fn id(&self, path: &str) -> String {
        self.open()
            .query_row(
                "SELECT asset_id FROM assets WHERE path = ?1",
                [path],
                |row| row.get(0),
            )
            .expect("素材")
    }

    pub(super) fn describe(&self, path: &str, key: &str, value: serde_json::Value) {
        put_test_metadata(&self.open(), &self.id(path), key, &value).expect("写元数据");
    }

    /// 每组的路径，和是磁盘上的第几个文件。
    fn same(&self) -> (Vec<Vec<(String, usize)>>, i64) {
        let same = self.state.list_same(&self.repo_id).expect("找一样的");
        for group in &same.groups {
            assert_eq!(group.kept, group.copies[0].picture.asset_id);
        }
        let groups = same.groups.into_iter().map(|group| {
            let copies = group.copies.into_iter();
            copies
                .map(|copy| (copy.picture.path, copy.disk_file))
                .collect()
        });
        (groups.collect(), same.freeable)
    }
}

impl Drop for Shelf {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn copies(paths: &[(&str, usize)]) -> Vec<(String, usize)> {
    let owned = |(path, file): &(&str, usize)| (path.to_string(), *file);
    paths.iter().map(owned).collect()
}

/// 最早收的排第一，一样早的取路径最短的；空文件、只有一份的不算；占得多的组在前。
#[test]
fn copies_are_grouped_and_the_first_collected_is_kept() {
    let shelf = Shelf::new(
        "same-groups",
        &[
            ("甲/大的.txt", "一样的内容，长一点"),
            ("乙/大的 (1).txt", "一样的内容，长一点"),
            ("丙.txt", "短"),
            ("丁/丙.txt", "短"),
            ("单独.txt", "没有第二份"),
            ("空一.txt", ""),
            ("空二.txt", ""),
        ],
    );
    // 带时区的写法，按真的先后比：它比另一份早一小时。
    shelf.describe(
        "甲/大的.txt",
        "addedToLibraryAt",
        "2026-01-01T09:00:00Z".into(),
    );
    let earlier = "2026-01-01T16:00:00+08:00";
    shelf.describe("乙/大的 (1).txt", "addedToLibraryAt", earlier.into());
    for path in ["丙.txt", "丁/丙.txt"] {
        shelf.describe(path, "addedToLibraryAt", "2026-01-01T09:00:00Z".into());
    }
    let long = "一样的内容，长一点".len() as i64;
    let expected = vec![
        copies(&[("乙/大的 (1).txt", 0), ("甲/大的.txt", 1)]),
        copies(&[("丙.txt", 0), ("丁/丙.txt", 1)]),
    ];
    assert_eq!(shelf.same(), (expected, long + "短".len() as i64));

    shelf
        .open()
        .execute(
            "UPDATE assets SET status = 'deleted' WHERE path = '丙.txt'",
            [],
        )
        .expect("进回收站");
    assert_eq!(shelf.same().0.len(), 1);
}

/// 要留的那份是不是真的最早收：按真的先后，一样早的、说不准的都不算。
#[test]
fn the_kept_copy_is_the_earliest_only_when_it_really_is() {
    let shelf = Shelf::new("same-earliest", &[("甲.txt", "内容"), ("乙乙.txt", "内容")]);
    let earliest = |one: &str, two: &str| {
        shelf.describe("甲.txt", "addedToLibraryAt", one.into());
        shelf.describe("乙乙.txt", "addedToLibraryAt", two.into());
        let same = shelf.state.list_same(&shelf.repo_id).expect("一样的");
        same.groups[0].kept_is_earliest
    };
    assert!(earliest(
        "2026-01-01T16:00:00+08:00",
        "2026-01-01T09:00:00Z"
    ));
    assert!(!earliest(
        "2026-01-01T17:00:00+08:00",
        "2026-01-01T09:00:00Z"
    ));
    assert!(!earliest("2026-01-01T08:00:00Z", "说不准"));
    assert!(!earliest("说不准", "也说不准"));
}

/// 硬链接认得出是同一个文件，不算能省的；和要留的那份不是一个文件的照样算。
#[test]
fn a_hard_link_is_told_apart_and_frees_nothing() {
    let shelf = Shelf::new("same-links", &[("甲.txt", "内容"), ("丙/另存.txt", "内容")]);
    fs::create_dir_all(shelf.repo_root.join("乙乙")).expect("建文件夹");
    let link = shelf.repo_root.join("乙乙/甲.txt");
    fs::hard_link(shelf.repo_root.join("甲.txt"), link).expect("硬链接");
    shelf.sync();
    for path in ["甲.txt", "丙/另存.txt", "乙乙/甲.txt"] {
        shelf.describe(path, "addedToLibraryAt", "2026-01-01T09:00:00Z".into());
    }
    let expected = copies(&[("甲.txt", 0), ("丙/另存.txt", 1), ("乙乙/甲.txt", 0)]);
    assert_eq!(shelf.same(), (vec![expected], "内容".len() as i64));
}

/// 挂载的来源把一件素材列在几个文件夹里，那不是重复；以前导入时留下的硬链接和副本是。
#[test]
fn one_item_a_source_shows_in_several_folders_is_not_a_duplicate() {
    let shelf = Shelf::new("same-shared", &[("甲/图.txt", "图"), ("乙/图.txt", "图")]);
    let connection = shelf.open();
    let library = library_of(&shelf.state, &shelf.repo_id);
    let share = |source: &str| {
        connection
            .execute(
                "INSERT OR REPLACE INTO asset_alias_groups
                 (alias_group_id, repo_id, source, created_at, updated_at) VALUES ('g', ?1, ?2, '', '')",
                params![library, source],
            )
            .expect("组");
        for (path, role) in [("甲/图.txt", "primary"), ("乙/图.txt", "alias")] {
            connection
                .execute(
                    "INSERT OR REPLACE INTO asset_alias_members
                     (alias_group_id, repo_id, asset_id, path, role, created_at)
                     VALUES ('g', ?1, ?2, ?3, ?4, '')",
                    params![library, shelf.id(path), path, role],
                )
                .expect("成员");
        }
    };
    share("eagle-importer");
    assert_eq!(shelf.same().0.len(), 1);
    connection
        .execute("DELETE FROM asset_alias_members", [])
        .expect("清掉");
    share(SHARED_BY_SOURCE);
    assert_eq!(shelf.same(), (Vec::new(), 0));
}

/// 画面要写的那几样都读得到。
#[test]
fn a_copy_carries_what_the_page_shows() {
    let shelf = Shelf::new("same-described", &[("甲.PNG", "图"), ("乙/甲.PNG", "图")]);
    shelf.describe("甲.PNG", "rating", 4.into());
    shelf.describe("甲.PNG", "width", 3000.into());
    shelf.describe("甲.PNG", "height", 4000.into());
    let same = shelf.state.list_same(&shelf.repo_id).expect("找一样的");
    let copies = &same.groups[0].copies;
    let copy = copies.iter().find(|copy| copy.picture.path == "甲.PNG");
    let copy = copy.expect("这一份");
    assert_eq!(copy.rating, Some(4.0));
    assert!(copy.added_at.is_some());
    let picture = &copy.picture;
    assert_eq!(
        (picture.width, picture.height),
        (Some(3000.0), Some(4000.0))
    );
    assert_eq!(picture.filename, "甲.PNG");
    let written = serde_json::to_value(copy).expect("写成 JSON");
    assert_eq!(written["assetId"], serde_json::json!(picture.asset_id));
    assert_eq!(written["diskFile"], serde_json::json!(0));
}

/// 只有整张图缩小得来的缩略图才拿去比。
#[test]
fn only_whole_pictures_are_their_own_thumbnail() {
    for own in ["png", "JPG", "webp", "svg"] {
        assert!(picture::draws_itself(own), "{own}");
    }
    for cover in [
        "mp4", "mp3", "flac", "epub", "pdf", "zip", "txt", "glb", "ttf",
    ] {
        assert!(!picture::draws_itself(cover), "{cover}");
    }
}
