//! 在程序外改名或移动：认得准的素材编号不变，认不准的按删除加新增处理；文件夹编号跟着走。

use super::grouping::open;
use super::*;

pub(super) struct Library {
    pub(super) state: RepositoryState,
    root: PathBuf,
    pub(super) folder: PathBuf,
    pub(super) repo_id: String,
}

/// 内容够大，能按哈希认。
pub(super) fn body(seed: u8) -> Vec<u8> {
    vec![seed; 6000]
}

impl Library {
    pub(super) fn new(name: &str, files: &[(&str, Vec<u8>)]) -> Self {
        let (state, root, folder, _) = create_test_state(name);
        for (path, content) in files {
            let file = folder.join(path);
            fs::create_dir_all(file.parent().expect("parent")).expect("folder");
            fs::write(file, content).expect("file");
        }
        let repo_id = create_repository_for_path(&state, &folder);
        Self {
            state,
            root,
            folder,
            repo_id,
        }
    }

    pub(super) fn sync(&self) {
        self.state
            .sync_repository(SyncRequest {
                repo_id: self.repo_id.clone(),
            })
            .expect("sync");
    }

    pub(super) fn sync_paths(&self, paths: &[&str]) {
        self.state
            .sync_repository_changed_paths(&self.repo_id, &changed_paths(paths))
            .expect("changed paths");
    }

    pub(super) fn rename(&self, from: &str, to: &str) {
        let to = self.folder.join(to);
        fs::create_dir_all(to.parent().expect("parent")).expect("folder");
        fs::rename(self.folder.join(from), to).expect("rename");
    }

    /// 在用的素材编号。
    pub(super) fn asset(&self, path: &str) -> Option<String> {
        open(&self.state, &self.repo_id)
            .query_row(
                "SELECT asset_id FROM assets WHERE path = ?1 AND status != 'deleted'",
                [path],
                |row| row.get(0),
            )
            .optional()
            .expect("asset")
    }

    pub(super) fn folder_id(&self, path: &str) -> Option<String> {
        folders::folder_id_at(
            &open(&self.state, &self.repo_id),
            &library_of(&self.state, &self.repo_id),
            path,
        )
        .expect("folder id")
    }

    pub(super) fn finish(self) {
        fs::remove_dir_all(self.root).expect("cleanup");
    }
}

#[test]
fn a_renamed_file_keeps_its_asset() {
    let library = Library::new("moved-file", &[("a.png", body(1)), ("b.png", body(2))]);
    let asset = library.asset("a.png").expect("asset");
    put_test_metadata(
        &open(&library.state, &library.repo_id),
        &asset,
        "rating",
        &serde_json::json!(5),
    )
    .expect("rating");

    library.rename("a.png", "kept/改名.png");
    library.sync();
    assert_eq!(library.asset("kept/改名.png"), Some(asset.clone()));
    assert_eq!(library.asset("a.png"), None);

    library.rename("kept/改名.png", "again.png");
    library.sync_paths(&["kept/改名.png", "again.png"]);
    assert_eq!(library.asset("again.png"), Some(asset));
    library.finish();
}

/// 旧路径先报来、新路径下一批才到。
#[test]
fn a_move_split_across_batches_is_recognized() {
    let library = Library::new("moved-split", &[("a.png", body(1))]);
    let asset = library.asset("a.png").expect("asset");
    library.rename("a.png", "b.png");
    library.sync_paths(&["a.png"]);
    assert_eq!(library.asset("a.png"), None);
    library.sync_paths(&["b.png"]);
    assert_eq!(library.asset("b.png"), Some(asset.clone()));

    // 不见了很久才出现的不算。
    library.rename("b.png", "c.png");
    library.sync_paths(&["b.png"]);
    open(&library.state, &library.repo_id)
        .execute(
            "UPDATE assets SET missing_since = '2020-01-01T00:00:00Z'",
            [],
        )
        .expect("age");
    library.sync_paths(&["c.png"]);
    assert_ne!(library.asset("c.png"), Some(asset));
    library.finish();
}

/// 相同的内容有两份时分不清是哪一份，不认；很小的文件也不认。
#[test]
fn ambiguous_or_tiny_files_are_not_matched() {
    let library = Library::new(
        "moved-ambiguous",
        &[
            ("a.png", body(1)),
            ("b.png", body(1)),
            ("tiny.txt", b"x".to_vec()),
        ],
    );
    let known = [
        library.asset("a.png"),
        library.asset("b.png"),
        library.asset("tiny.txt"),
    ];
    library.rename("a.png", "c.png");
    library.rename("b.png", "d.png");
    library.rename("tiny.txt", "small.txt");
    library.sync();
    for path in ["c.png", "d.png", "small.txt"] {
        assert!(!known.contains(&library.asset(path)), "{path}");
    }
    library.finish();
}

/// 在程序里删掉的还在回收站，再收进同一份文件不能把它的编号拿走。
#[test]
fn a_trashed_asset_is_not_taken_over() {
    let library = Library::new("moved-trash", &[("a.png", body(1))]);
    let asset = library.asset("a.png");
    library
        .state
        .delete_entry(FileDeleteRequest {
            repo_id: library.repo_id.clone(),
            path: "a.png".into(),
            mode: None,
        })
        .expect("delete");
    fs::write(library.folder.join("b.png"), body(1)).expect("file");
    library.sync();
    assert!(library.asset("b.png").is_some());
    assert_ne!(library.asset("b.png"), asset);
    library.finish();
}

/// 整个文件夹换了地方：编号跟过去，里面的小文件和重复文件也认得出来。
#[test]
fn a_moved_folder_keeps_its_id_and_everything_inside() {
    let library = Library::new(
        "moved-folder",
        &[
            ("art/one.png", body(1)),
            ("art/two.png", body(2)),
            ("art/sub/three.png", body(3)),
            ("art/copy.png", body(3)),
            ("art/note.txt", b"note".to_vec()),
        ],
    );
    let folder = library.folder_id("art").expect("folder id");
    let inner = library.folder_id("art/sub").expect("inner id");
    let names = [
        "one.png",
        "two.png",
        "sub/three.png",
        "copy.png",
        "note.txt",
    ];
    let assets = names.map(|name| library.asset(&format!("art/{name}")));

    library.rename("art", "2026/画");
    library.sync();
    assert_eq!(library.folder_id("2026/画"), Some(folder.clone()));
    assert_eq!(library.folder_id("2026/画/sub"), Some(inner));
    assert_eq!(library.folder_id("art"), None);
    assert_eq!(
        names.map(|name| library.asset(&format!("2026/画/{name}"))),
        assets
    );

    // 在程序里改名同样跟着走；全量同步重写目录表以后还在。
    library
        .state
        .rename_entry(FileRenameRequest {
            repo_id: library.repo_id.clone(),
            path: "2026/画".into(),
            new_name: "Art".into(),
            expected: Vec::new(),
        })
        .expect("rename");
    library.sync();
    assert_eq!(library.folder_id("2026/Art"), Some(folder.clone()));

    // 文件夹暂时不在，回来以后还是它。
    let away = library.root.join("away");
    fs::rename(library.folder.join("2026/Art"), &away).expect("away");
    library.sync();
    assert_eq!(library.folder_id("2026/Art"), None);
    fs::rename(&away, library.folder.join("2026/Art")).expect("back");
    library.sync();
    assert_eq!(library.folder_id("2026/Art"), Some(folder));
    library.finish();
}

/// 只搬走几个文件不算文件夹搬家。
#[test]
fn moving_some_files_out_leaves_the_folder_id() {
    let library = Library::new(
        "moved-some",
        &[
            ("a/1.png", body(1)),
            ("a/2.png", body(2)),
            ("a/3.png", body(3)),
        ],
    );
    let folder = library.folder_id("a");
    library.rename("a/1.png", "b/1.png");
    library.rename("a/2.png", "b/2.png");
    library.sync();
    assert_eq!(library.folder_id("a"), folder);
    assert_ne!(library.folder_id("b"), folder);
    library.finish();
}

/// 改名到以前删掉的同名文件那里，不会因为旧记录占着路径而失败。
#[test]
fn renaming_a_folder_over_deleted_records_works() {
    let library = Library::new("moved-over", &[("a/x.png", body(1)), ("b/x.png", body(2))]);
    let asset = library.asset("b/x.png");
    fs::remove_dir_all(library.folder.join("a")).expect("remove");
    library.sync();
    library
        .state
        .rename_entry(FileRenameRequest {
            repo_id: library.repo_id.clone(),
            path: "b".into(),
            new_name: "a".into(),
            expected: Vec::new(),
        })
        .expect("rename");
    assert_eq!(library.asset("a/x.png"), asset);
    library.finish();
}

/// 整个文件夹改名，旧的那半先报来：编号照样跟过去。
#[test]
fn a_folder_move_split_across_batches_keeps_its_id() {
    let library = Library::new(
        "moved-folder-split",
        &[("art/one.png", body(1)), ("art/sub/two.png", body(2))],
    );
    let (folder, inner) = (library.folder_id("art"), library.folder_id("art/sub"));
    library.rename("art", "画");
    library.sync_paths(&["art"]);
    assert_eq!(library.folder_id("art"), None);
    library.sync_paths(&["画"]);
    assert_eq!(library.folder_id("画"), folder);
    assert_eq!(library.folder_id("画/sub"), inner);
    library.finish();
}

/// 里层先搬去别处、外层又改了名：各认各的。
#[test]
fn an_inner_folder_moved_elsewhere_keeps_its_own_id() {
    let library = Library::new(
        "moved-inner",
        &[
            ("a/one.png", body(1)),
            ("a/two.png", body(2)),
            ("a/three.png", body(3)),
            ("a/in/four.png", body(4)),
        ],
    );
    let (outer, inner) = (library.folder_id("a"), library.folder_id("a/in"));
    library.rename("a/in", "elsewhere/in2");
    library.rename("a", "b");
    library.sync();
    assert_eq!(library.folder_id("b"), outer);
    assert_eq!(library.folder_id("elsewhere/in2"), inner);
    library.finish();
}

/// 新名字上还留着以前删掉的记录：照样认搬家，不会让旧记录带着旧标签回来。删掉的那个自己回来时还是它。
#[test]
fn a_deleted_record_at_the_new_name_does_not_get_in_the_way() {
    let library = Library::new(
        "moved-over-deleted",
        &[("final.psd", body(1)), ("final2.psd", body(2))],
    );
    let (old, kept) = (library.asset("final.psd"), library.asset("final2.psd"));
    fs::remove_file(library.folder.join("final.psd")).expect("remove");
    library.sync();
    library.rename("final2.psd", "final.psd");
    library.sync();
    assert_eq!(library.asset("final.psd"), kept);

    library.rename("final.psd", "other.psd");
    library.sync();
    assert_eq!(library.asset("other.psd"), kept);
    fs::write(library.folder.join("final.psd"), body(1)).expect("back");
    library.sync();
    assert_eq!(library.asset("final.psd"), old);
    library.finish();
}

/// 来源里同一份素材的几条路径搬过家以后，照编号重建关系，不按路径推编号。
#[test]
fn shared_assets_keep_their_relations_after_a_move() {
    let library = Library::new("moved-shared", &[("a.png", body(1)), ("b.png", body(2))]);
    let moved = library.asset("a.png");
    library.rename("a.png", "c.png");
    library.sync();
    assert_eq!(library.asset("c.png"), moved);
    let file = |path: &str| -> DiscoveredFile {
        serde_json::from_value(serde_json::json!({
            "relativePath": path, "filename": path, "extension": "png",
            "sizeBytes": 6000, "modifiedAt": "2026-06-14T00:00:00Z", "sharedAssetId": "S"
        }))
        .expect("discovered file")
    };
    let mut connection = open(&library.state, &library.repo_id);
    let tx = connection.transaction().expect("tx");
    // 没登记过的路径跳过，不让整次同步失败。
    let files = [file("b.png"), file("c.png"), file("nowhere.png")];
    sync_engine::rebuild_source_shared_asset_relations(
        &tx,
        &library_of(&library.state, &library.repo_id),
        &files,
        &now_rfc3339(),
    )
    .expect("relations");
    tx.commit().expect("commit");
    let members = connection
        .prepare("SELECT asset_id FROM asset_alias_members ORDER BY path")
        .expect("query")
        .query_map([], |row| row.get::<_, String>(0))
        .expect("rows")
        .collect::<Result<Vec<_>, _>>()
        .expect("members");
    assert_eq!(members, [library.asset("b.png"), moved].map(Option::unwrap));
    drop(connection);
    library.finish();
}
