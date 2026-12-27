//! 两个文件夹写着同一个编号：一起打开、各用各的，文件夹里写着的编号不改，别的电脑照原编号打开同一份记录。

use super::operation::{redo, undo};
use super::*;
use std::collections::BTreeSet;

/// 复制出来的两个库里都有的文件，素材编号也一样。
const COVER: &str = "图/封面.png";

fn attach(state: &RepositoryState, folder: &Path) -> String {
    let request = RepositoryFolderRequest {
        path: folder.to_string_lossy().to_string(),
    };
    let opened = state.attach_repository_folder(request);
    opened.expect("加入").repository.repo_id
}

fn copy_folder(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        match entry.file_type().unwrap().is_dir() {
            true => copy_folder(&entry.path(), &target),
            false => drop(fs::copy(entry.path(), target).unwrap()),
        }
    }
}

/// `repository.json` 和 `metadata.db` 里写着的编号，每张表都看，应该只有一个。
fn written_ids(folder: &Path) -> BTreeSet<String> {
    let folder = repository_meta_dir(folder);
    let metadata = read_repository_metadata(&folder).unwrap().unwrap();
    let mut ids = BTreeSet::from([metadata.repo_id.as_str().to_string()]);
    let connection = Connection::open(folder.join(REPO_DB_FILE_NAME)).unwrap();
    let texts = |sql: &str| {
        let mut query = connection.prepare(sql).unwrap();
        let rows = query.query_map([], |row| row.get::<_, String>(0)).unwrap();
        rows.collect::<Result<Vec<_>, _>>().unwrap()
    };
    let tables = texts(
        "SELECT m.name FROM sqlite_master m JOIN pragma_table_info(m.name) c
         WHERE m.type = 'table' AND c.name = 'repo_id'",
    );
    assert!(tables.len() > 5, "{tables:?}");
    for table in tables {
        ids.extend(texts(&format!("SELECT DISTINCT repo_id FROM \"{table}\"")));
    }
    ids
}

/// 改标签和评分，像检视器里改的一样。
fn describe(state: &RepositoryState, repo_id: &str, tag: &str, rating: i64) {
    let asset_id = asset_id_for_test_path(state, repo_id, COVER);
    let version = state.load_asset_detail(repo_id, &asset_id).unwrap();
    let response = state.update_asset_metadata(MetadataUpdateRequest {
        repo_id: repo_id.to_string(),
        asset_id,
        expected_version: version.summary.version,
        metadata: BTreeMap::from([
            ("tagGroups".to_string(), serde_json::json!([tag])),
            ("rating".to_string(), serde_json::json!(rating)),
        ]),
        source: None,
    });
    let asset = response.unwrap().asset;
    assert_eq!(asset.summary.repo_id, repo_id);
}

fn described(state: &RepositoryState, repo_id: &str) -> (Option<String>, Option<i64>) {
    let metadata = metadata_for_asset_path(state, repo_id, COVER);
    let tag = metadata.get("tagGroups").and_then(|tags| tags[0].as_str());
    let rating = metadata.get("rating").and_then(|rating| rating.as_i64());
    (tag.map(str::to_string), rating)
}

fn is(tag: &str, rating: i64) -> (Option<String>, Option<i64>) {
    (Some(tag.to_string()), Some(rating))
}

/// 搜标签命中的（资源库, 路径）。`repo_id` 空着时搜全部。
fn search(state: &RepositoryState, repo_id: Option<&str>, tag: &str) -> Vec<(String, String)> {
    let condition = serde_json::json!({ "field": "tags", "op": "is", "value": [tag] });
    let request =
        serde_json::json!({ "repoId": repo_id, "query": { "version": 2, "where": condition } });
    let found = state.search_assets(serde_json::from_value(request).unwrap());
    let hits = found.unwrap().results.into_iter();
    hits.map(|hit| (hit.repo_id, hit.path)).collect()
}

fn thumbnail(state: &RepositoryState, repo_id: &str) -> PathBuf {
    let response = state.ensure_thumbnail(ThumbnailRequest {
        repo_id: repo_id.to_string(),
        path: COVER.to_string(),
        action: None,
        source_path: None,
        source_url: None,
        image_bytes: None,
        media_type: None,
    });
    let response = response.unwrap();
    assert_eq!(response.repo_id, repo_id);
    PathBuf::from(response.thumbnail_path.unwrap())
}

struct Pair {
    state: RepositoryState,
    root: PathBuf,
    folders: [PathBuf; 2],
    ids: [String; 2],
    /// 文件夹里写着的编号。
    written: String,
}

impl Pair {
    /// 一个用过的资源库整个复制一份，两个都加入。
    fn new(label: &str) -> Self {
        let (state, root, _, _) = create_test_state(label);
        install_local_filesystem_test_plugin(&state);
        let folders = [root.join("原来的"), root.join("复制的")];
        fs::create_dir_all(folders[0].join("图")).unwrap();
        write_test_image(&folders[0].join(COVER));
        let first = attach(&state, &folders[0]);
        describe(&state, &first, "原有", 3);
        copy_folder(&folders[0], &folders[1]);
        let second = attach(&state, &folders[1]);
        assert_ne!(first, second);
        let written = first.clone();
        let ids = [first, second];
        Self {
            state,
            root,
            folders,
            ids,
            written,
        }
    }

    fn assert_ids_unchanged(&self, folder: &Path) {
        assert_eq!(written_ids(folder), BTreeSet::from([self.written.clone()]));
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// 复制出来的那份带着原来的标签评分加入，以后两边各改各的：详情、搜索、缩略图、撤销、智能文件夹都不串。
#[test]
fn two_folders_with_one_id_live_side_by_side() {
    let pair = Pair::new("same-id-side-by-side");
    let (state, [first, second]) = (&pair.state, &pair.ids);
    let asset = |repo_id: &str| asset_id_for_test_path(state, repo_id, COVER);
    assert_eq!(asset(first), asset(second), "素材编号本来就一样");
    assert_eq!(described(state, second), is("原有", 3));

    describe(state, first, "甲", 1);
    describe(state, second, "乙", 5);
    assert_eq!(described(state, first), is("甲", 1));
    assert_eq!(described(state, second), is("乙", 5));

    let hit = |repo_id: &str| vec![(repo_id.to_string(), COVER.to_string())];
    assert_eq!(search(state, None, "甲"), hit(first));
    assert_eq!(search(state, None, "乙"), hit(second));
    assert_eq!(search(state, Some(first), "乙"), []);
    assert_eq!(search(state, Some(second), "乙"), hit(second));

    // 缩略图各在各的文件夹里，换掉一个的封面，另一个还是原来的。
    let covers = [thumbnail(state, first), thumbnail(state, second)];
    for (cover, folder) in covers.iter().zip(&pair.folders) {
        assert!(cover.starts_with(repository_meta_dir(folder)), "{cover:?}");
    }

    // 撤销只撤自己的，另一个的撤销队伍也还在。
    undo(state, second);
    assert_eq!(described(state, second), is("原有", 3));
    assert_eq!(described(state, first), is("甲", 1));
    undo(state, first);
    assert_eq!(described(state, first), is("原有", 3));
    assert_eq!(described(state, second), is("原有", 3));
    redo(state, second);
    assert_eq!(described(state, second), is("乙", 5));
    assert_eq!(described(state, first), is("原有", 3));

    let created = state.create_smart_folder(SmartFolderMutationRequest {
        repo_id: second.clone(),
        smart_folder_id: None,
        parent_id: None,
        name: "常看".to_string(),
        query: EntryQuery::default(),
        inherits: true,
    });
    created.unwrap();
    assert_eq!(state.list_smart_folders(first).unwrap().len(), 0);
    let listed = state.list_smart_folders(second).unwrap();
    assert_eq!(listed[0].folder.repo_id, *second);

    for folder in &pair.folders {
        pair.assert_ids_unchanged(folder);
    }
}

/// 移除或连文件夹删掉其中一个，另一个的文件、记录和编号都不动。
#[test]
fn deleting_one_leaves_the_other_alone() {
    for mode in [
        RepositoryDeleteMode::RecordOnly,
        RepositoryDeleteMode::DeleteMetadata,
        RepositoryDeleteMode::DeleteFolder,
    ] {
        for (gone, kept) in [(0, 1), (1, 0)] {
            let pair = Pair::new("same-id-delete");
            describe(&pair.state, &pair.ids[kept], "留下", 4);
            let deleted = pair.state.delete_repository(RepositoryDeleteRequest {
                library: test_support::library_stamp(&pair.state, &pair.ids[gone]),
                repo_id: pair.ids[gone].clone(),
                mode,
            });
            deleted.unwrap();
            let left = pair.state.list_repositories().unwrap();
            assert_eq!(left.len(), 1);
            assert_eq!(left[0].repo_id, pair.ids[kept]);
            assert_eq!(described(&pair.state, &pair.ids[kept]), is("留下", 4));
            assert!(pair.folders[kept].join(COVER).is_file());
            pair.assert_ids_unchanged(&pair.folders[kept]);
        }
    }
}

/// 同一个位置加几次都是同一条；换一种写法指着它也一样，不会有两条登记写同一个数据库。
#[test]
fn one_place_is_registered_once() {
    let pair = Pair::new("same-id-one-place");
    for (folder, repo_id) in pair.folders.iter().zip(&pair.ids) {
        let around = pair.root.join("原来的").join("..");
        for spelling in [folder.clone(), around.join(folder.file_name().unwrap())] {
            assert_eq!(attach(&pair.state, &spelling), *repo_id);
        }
    }
    #[cfg(unix)]
    {
        let link = pair.root.join("快捷方式");
        std::os::unix::fs::symlink(&pair.folders[1], &link).unwrap();
        assert_eq!(attach(&pair.state, &link), pair.ids[1]);
    }
    assert_eq!(pair.state.list_repositories().unwrap().len(), 2);
}

/// 别的电脑按文件夹里的编号打开同一个库：记录只有一套，两边改的互相看得到，本机的编号不受影响。
#[test]
fn another_computer_reads_the_same_records() {
    let pair = Pair::new("same-id-elsewhere");
    let (shared, here) = (&pair.folders[1], &pair.ids[1]);
    describe(&pair.state, here, "这边改的", 5);

    let other = RepositoryState::from_root(pair.root.join("另一台电脑"));
    install_local_filesystem_test_plugin(&other);
    let there = attach(&other, shared);
    assert_eq!(there, pair.written, "别的电脑上没有撞，用文件夹里写着的");
    assert_ne!(there, *here);
    assert_eq!(described(&other, &there), is("这边改的", 5));
    describe(&other, &there, "那边改的", 2);
    assert_eq!(described(&pair.state, here), is("那边改的", 2));
    assert_eq!(pair.state.load_snapshot(here).unwrap().assets.len(), 1);
    pair.assert_ids_unchanged(shared);
}

/// 以前的登记表没有库内编号这一列：升级以后编号不变，照样打得开，再升级一次也没事。
#[test]
fn an_older_registry_keeps_its_ids() {
    let pair = Pair::new("same-id-upgrade");
    let (state, first) = (&pair.state, &pair.ids[0]);
    let registry = Connection::open(&state.registry_path).unwrap();
    registry
        .execute("DELETE FROM repositories WHERE repo_id != ?1", [first])
        .unwrap();
    registry
        .execute("ALTER TABLE repositories DROP COLUMN library_id", [])
        .unwrap();
    for _ in 0..2 {
        migrate_registry_schema(&registry).unwrap();
        let ids = registry.query_row("SELECT repo_id, library_id FROM repositories", [], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        });
        assert_eq!(ids.unwrap(), (first.clone(), first.clone()));
    }
    assert_eq!(described(state, first), is("原有", 3));
    assert_eq!(attach(state, &pair.folders[1]), pair.ids[1], "再加还是那个");
}

/// 登记的位置上换成了写着别的编号的资源库：它有自己的本机编号，看到的是它自己的内容，另一个同编号的不受影响。
#[test]
fn a_swapped_folder_gets_its_own_entry() {
    let pair = Pair::new("same-id-swapped");
    let (state, [first, second]) = (&pair.state, &pair.ids);
    let other = RepositoryState::from_root(pair.root.join("另一台电脑"));
    install_local_filesystem_test_plugin(&other);
    let newcomer = pair.root.join("新来的");
    fs::create_dir_all(newcomer.join("图")).unwrap();
    write_test_image(&newcomer.join(COVER));
    let written = attach(&other, &newcomer);
    assert_ne!(written, pair.written);
    describe(&other, &written, "新来的", 2);

    fs::remove_dir_all(&pair.folders[0]).unwrap();
    fs::rename(&newcomer, &pair.folders[0]).unwrap();
    let listed = state.list_repositories().unwrap();
    let here = listed
        .iter()
        .find(|one| Path::new(&one.path) == pair.folders[0])
        .expect("换上来的");
    assert!(here.repo_id != *first && here.repo_id != *second);
    assert!(listed.iter().all(|one| one.repo_id != *first));
    assert_eq!(described(state, &here.repo_id), is("新来的", 2));
    assert_eq!(described(state, second), is("原有", 3));
    assert_eq!(written_ids(&pair.folders[0]), BTreeSet::from([written]));
}

fn paint(folder: &Path, color: [u8; 3]) {
    let image = image::RgbImage::from_pixel(8, 8, image::Rgb(color));
    image.save(folder.join(COVER)).unwrap();
}

/// 缩略图中间那一点的颜色，压缩过，只看哪个分量最大。
fn strongest(thumbnail: &Path) -> usize {
    let bytes = fs::read(thumbnail).unwrap();
    let image = image::load_from_memory(&bytes).unwrap().to_rgb8();
    let pixel = image.get_pixel(image.width() / 2, image.height() / 2).0;
    (0..3).max_by_key(|index| pixel[*index]).unwrap()
}

/// 素材编号一样、图不一样：各出各的缩略图，一边换图重做，另一边的不变。
#[test]
fn thumbnails_of_one_asset_id_stay_apart() {
    let pair = Pair::new("same-id-thumbnails");
    let (state, [first, second]) = (&pair.state, &pair.ids);
    let sync = |repo_id: &str| {
        let repo_id = repo_id.to_string();
        state.sync_repository(SyncRequest { repo_id }).unwrap();
    };
    paint(&pair.folders[0], [220, 0, 0]);
    paint(&pair.folders[1], [0, 220, 0]);
    sync(first);
    sync(second);
    assert_eq!(
        asset_id_for_test_path(state, first, COVER),
        asset_id_for_test_path(state, second, COVER)
    );
    let covers = [thumbnail(state, first), thumbnail(state, second)];
    assert_eq!(covers.each_ref().map(|cover| strongest(cover)), [0, 1]);

    let kept = fs::read(&covers[1]).unwrap();
    paint(&pair.folders[0], [0, 0, 220]);
    // 修改时间只到秒的文件系统上也看得出变了。
    let later = std::time::SystemTime::now() + Duration::from_secs(5);
    let file = fs::File::options()
        .write(true)
        .open(pair.folders[0].join(COVER));
    file.unwrap().set_modified(later).unwrap();
    sync(first);
    assert_eq!(strongest(&thumbnail(state, first)), 2);
    assert_eq!(thumbnail(state, second), covers[1]);
    assert_eq!(fs::read(&covers[1]).unwrap(), kept);
}

/// 两边都改了同一件的名字，撤销和重做只动自己的文件和记录，另一边的撤销队伍也还在。
#[test]
fn undoing_in_one_leaves_the_files_of_the_other() {
    let pair = Pair::new("same-id-undo");
    let (state, [first, second]) = (&pair.state, &pair.ids);
    let renamed = "图/改了名.png";
    for repo_id in [first, second] {
        let request = FileRenameRequest {
            repo_id: repo_id.clone(),
            path: COVER.to_string(),
            new_name: "改了名.png".to_string(),
            expected: Vec::new(),
        };
        state.rename_entry(request).unwrap();
    }
    let has = |index: usize| {
        let folder = &pair.folders[index];
        [folder.join(COVER).is_file(), folder.join(renamed).is_file()]
    };
    assert_eq!([has(0), has(1)], [[false, true], [false, true]]);
    undo(state, second);
    assert_eq!([has(0), has(1)], [[false, true], [true, false]]);
    assert_eq!(described(state, second), is("原有", 3));
    let left = metadata_for_asset_path(state, first, renamed);
    assert_eq!(left["rating"], serde_json::json!(3));
    undo(state, first);
    redo(state, second);
    assert_eq!([has(0), has(1)], [[true, false], [false, true]]);
}
