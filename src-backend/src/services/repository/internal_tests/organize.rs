//! 按模板整理的测试：预览分类、执行、断在半路以后的继续和退回、整批退回。

use super::grouping::{library, open};
use super::*;
use crate::services::repository::test_support::set_operation_crash;
use serde_json::json;
use std::panic::{catch_unwind, AssertUnwindSafe};

const TEMPLATE: &str = "音乐/{artist}/{album}/{trackNumber} {title}";

/// 一个装着几首歌的资源库，测完自己删掉。
struct Library {
    state: RepositoryState,
    root: PathBuf,
    folder: PathBuf,
    repo_id: String,
    ids: BTreeMap<String, String>,
}

impl Drop for Library {
    fn drop(&mut self) {
        set_operation_crash(None);
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn song(artist: &str, track: i64, title: &str) -> serde_json::Value {
    json!({"artist": artist, "album": "夜航", "trackNumber": track, "title": title})
}

impl Library {
    fn new(name: &str, files: &[(&str, serde_json::Value)]) -> Self {
        let (state, root, repo_id, ids) = library(name, files);
        let folder = PathBuf::from(
            &state
                .load_repository_record(&repo_id)
                .expect("record")
                .summary
                .path,
        );
        Self {
            state,
            root,
            folder,
            repo_id,
            ids,
        }
    }

    /// 三首能整理的歌。
    fn songs(name: &str) -> Self {
        Self::new(
            name,
            &[
                ("下载/a.flac", song("林间", 1, "出港")),
                ("下载/b.flac", song("林间", 2, "夜航")),
                ("下载/c.flac", song("北纬", 3, "灯塔")),
            ],
        )
    }

    fn preview(&self, template: &str, paths: &[&str]) -> Vec<OrganizePreviewItem> {
        self.state
            .preview_organize(OrganizePreviewRequest {
                repo_id: self.repo_id.clone(),
                paths: paths.iter().map(|path| path.to_string()).collect(),
                template: template.to_string(),
                expected: Vec::new(),
            })
            .expect("preview")
            .items
    }

    /// 预览全部文件里会移动的那些，照用户点了确认的样子交回去。
    fn confirmed(&self, template: &str, paths: &[&str]) -> OrganizeRunRequest {
        OrganizeRunRequest {
            repo_id: self.repo_id.clone(),
            template: template.to_string(),
            items: self
                .preview(template, paths)
                .into_iter()
                .filter(|item| item.status == OrganizePreviewStatus::Move)
                .map(|item| OrganizeConfirmedItem {
                    path: item.path,
                    to_path: item.to_path.expect("新位置"),
                    size_bytes: item.size_bytes,
                    modified_at: item.modified_at,
                })
                .collect(),
        }
    }

    fn run(&self, request: OrganizeRunRequest) -> Result<OrganizeResult, String> {
        self.state
            .run_organize(request, &NeverCancelled, &mut |_| Ok(()))
    }

    fn organize(&self, template: &str, paths: &[&str]) -> OrganizeResult {
        self.run(self.confirmed(template, paths)).expect("organize")
    }

    fn act(&self, plan_id: &str, action: OrganizePlanAction) -> Result<OrganizeResult, String> {
        self.state.run_organize_plan(
            OrganizePlanRequest {
                repo_id: self.repo_id.clone(),
                plan_id: plan_id.to_string(),
                action,
            },
            &NeverCancelled,
            &mut |_| Ok(()),
        )
    }

    fn undo(&self, plan_id: &str) -> OrganizeResult {
        self.act(plan_id, OrganizePlanAction::Undo).expect("undo")
    }

    fn plans(&self) -> Vec<OrganizePlanSummary> {
        self.state
            .list_organize_plans(&self.repo_id)
            .expect("plans")
    }

    fn sync(&self) -> SyncResult {
        self.state
            .sync_repository(SyncRequest {
                repo_id: self.repo_id.clone(),
            })
            .expect("sync")
    }

    /// 磁盘上的全部文件和内容。测试夹具把原路径写成内容，内容没丢、没互相盖掉一看便知。
    fn files(&self) -> BTreeMap<String, String> {
        fn walk(root: &Path, folder: &Path, files: &mut BTreeMap<String, String>) {
            for entry in fs::read_dir(folder).expect("folder").flatten() {
                let path = entry.path();
                if entry.file_name() == ".momo" {
                    continue;
                }
                if path.is_dir() {
                    walk(root, &path, files);
                } else {
                    let relative = path.strip_prefix(root).expect("relative");
                    files.insert(
                        relative.to_string_lossy().replace('\\', "/"),
                        fs::read_to_string(&path).expect("text"),
                    );
                }
            }
        }
        let mut files = BTreeMap::new();
        walk(&self.folder, &self.folder, &mut files);
        files
    }

    /// 素材编号现在记着的路径，不算已经删除的。
    fn path_of(&self, asset_id: &str) -> Option<String> {
        open(&self.state, &self.repo_id)
            .query_row(
                "SELECT path FROM assets WHERE asset_id = ?1 AND status != 'deleted'",
                [asset_id],
                |row| row.get(0),
            )
            .optional()
            .expect("asset")
    }

    /// 库里的路径和磁盘上的对得上，每个文件仍是原来那个素材。
    fn assert_consistent(&self) {
        let files = self.files();
        for (original, asset_id) in &self.ids {
            let path = self
                .path_of(asset_id)
                .unwrap_or_else(|| panic!("{original} 的素材没了"));
            assert_eq!(files.get(&path), Some(original), "{original} 记在 {path}");
        }
    }

    fn write(&self, path: &str, content: &str) {
        let path = self.folder.join(path);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(path, content).expect("write");
    }

    fn exists(&self, path: &str) -> bool {
        self.folder.join(path).exists()
    }
}

const SONGS: &[&str] = &["下载/a.flac", "下载/b.flac", "下载/c.flac"];

fn pairs(items: &[FileRenamed]) -> Vec<(&str, &str)> {
    items
        .iter()
        .map(|item| (item.path.as_str(), item.new_path.as_str()))
        .collect()
}

/// 每一类各给一个：会移动、目标被占（只差大小写也算）、两个文件撞到一处、缺字段、已经在位置上、
/// 等着别人让位而那个人不走。
#[test]
fn preview_sorts_files_into_groups() {
    let library = Library::new(
        "organize-preview",
        &[
            ("下载/a.flac", song("林间", 1, "出港")),
            ("下载/taken.flac", song("林间", 2, "Tide")),
            ("音乐/林间/夜航/02 TIDE.flac", json!({})),
            ("下载/x.flac", song("北纬", 3, "同名")),
            ("下载/y.flac", song("北纬", 3, "同名")),
            ("下载/录音 7.m4a", json!({"title": "录音"})),
            ("音乐/北纬/夜航/09 在位.flac", song("北纬", 9, "在位")),
            ("音乐/北纬/夜航/04 等位.flac", json!({"title": "无"})),
            ("下载/w.flac", song("北纬", 4, "等位")),
            (
                "下载/没标题.flac",
                json!({"artist": "甲", "album": "乙", "trackNumber": "3/12"}),
            ),
        ],
    );
    let paths = library.ids.keys().map(String::as_str).collect::<Vec<_>>();
    let mut asked = paths.clone();
    asked.push("下载/不存在.flac");
    let items = library.preview(TEMPLATE, &asked);
    let of = |path: &str| {
        let item = items.iter().find(|item| item.path == path).expect(path);
        (
            item.status,
            item.to_path.clone().unwrap_or_default(),
            item.reason.clone().unwrap_or_default(),
        )
    };
    use OrganizePreviewStatus::*;
    assert_eq!(
        of("下载/a.flac"),
        (Move, "音乐/林间/夜航/01 出港.flac".into(), String::new())
    );
    let taken = "目标位置已有同名文件".to_string();
    assert_eq!(
        of("下载/taken.flac"),
        (
            Conflict,
            "音乐/林间/夜航/02 Tide.flac".into(),
            taken.clone()
        )
    );
    assert_eq!(of("下载/x.flac").2, "和「下载/y.flac」移到同一个位置");
    assert_eq!(of("下载/y.flac").2, "和「下载/x.flac」移到同一个位置");
    assert_eq!(of("音乐/北纬/夜航/09 在位.flac").0, Unchanged);
    assert_eq!(of("下载/w.flac").2, taken, "占着位置的那个缺字段、不会走");
    assert_eq!(of("下载/没标题.flac").1, "音乐/甲/乙/03 没标题.flac");
    assert_eq!(of("下载/不存在.flac").0, Conflict);
    let missing = items
        .iter()
        .find(|item| item.path == "下载/录音 7.m4a")
        .expect("缺字段");
    assert_eq!(missing.status, Missing);
    assert_eq!(missing.missing_fields, ["artist", "album", "trackNumber"]);
    assert_eq!(library.files().len(), library.ids.len(), "预览不动磁盘");
}

/// 字段值里的分隔符和 `..` 走完整条链路也出不了资源库，也不会多出文件夹。
#[test]
fn hostile_metadata_stays_inside_the_repository() {
    let library = Library::new(
        "organize-hostile",
        &[
            ("a.flac", song("../../外面", 1, "AC/DC")),
            ("b.flac", song(r"..\..", 2, ".momo")),
            ("c.flac", song("..", 3, "x")),
        ],
    );
    let result = library.organize("音乐/{artist}/{title}", &["a.flac", "b.flac", "c.flac"]);
    assert_eq!(
        pairs(&result.moved),
        [
            ("a.flac", "音乐/_.._外面/AC_DC.flac"),
            ("b.flac", "音乐/_/momo.flac")
        ]
    );
    assert!(library.exists("c.flac"), "只剩点的歌手名等于没有");
    library.assert_consistent();
}

/// 路上的文件夹是指到外面的链接时不往里放。
#[cfg(unix)]
#[test]
fn linked_folders_cannot_lead_outside() {
    let library = Library::songs("organize-link");
    let outside = library.root.join("外面");
    fs::create_dir_all(&outside).expect("outside");
    std::os::unix::fs::symlink(&outside, library.folder.join("音乐")).expect("link");
    let items = library.preview(TEMPLATE, SONGS);
    assert!(items
        .iter()
        .all(|item| item.status == OrganizePreviewStatus::Conflict));
    assert!(items[0].reason.as_deref().expect("reason").contains("外面"));
}

/// 移完以后标签、播放集、进度、历史、缩略图和硬链接组都还认得这个文件；退回以后也一样，
/// 新建的空文件夹没了，原来就有的留着。
#[test]
fn everything_follows_the_file_and_comes_back() {
    let library = Library::songs("organize-follow");
    fs::create_dir_all(library.folder.join("音乐")).expect("已有的文件夹");
    let repo_id = library.repo_id.clone();
    let id = library.ids["下载/a.flac"].clone();
    let playlist = library
        .state
        .create_playlist(PlaylistMutationRequest {
            repo_id: repo_id.clone(),
            name: "常听".into(),
            player_type_id: "momobako.player-media".into(),
            playlist_id: None,
        })
        .ok()
        .and_then(|response| response.playlist);
    let connection = open(&library.state, &repo_id);
    let now = now_rfc3339();
    let written = library_of(&library.state, &repo_id).as_str().to_string();
    connection
        .execute_batch(&format!(
            "INSERT INTO tags VALUES ('{id}', '夜晚', '夜晚');
             INSERT INTO asset_progress VALUES ('{id}', '{written}', 'playing', 40, 1000, 2500, NULL, '{now}');
             INSERT INTO revisions VALUES ('rev-1', '{written}', '{id}', '{now}', 'metadata.update', NULL, NULL, 'user', NULL);
             INSERT INTO entry_thumbnails VALUES ('{written}', '下载/a.flac', 'file', '/thumb.png', 1, '{now}');
             INSERT INTO hardlink_groups VALUES ('g', '{written}', 'h', 1, '{now}', '{now}');
             INSERT INTO hardlink_members VALUES ('g', '{written}', '{id}', '下载/a.flac', 'linked', '{now}', '{now}');"
        ))
        .expect("关联");
    if let Some(playlist) = &playlist {
        connection
            .execute(
                "INSERT INTO playlist_items VALUES ('item', ?1, ?2, ?3, 0, ?4)",
                params![written, playlist.playlist_id, id, now],
            )
            .expect("播放集");
    }
    drop(connection);
    let check = |path: &str| {
        library.assert_consistent();
        let connection = open(&library.state, &repo_id);
        for (table, expected) in [
            ("tags", 1),
            ("asset_progress", 1),
            ("revisions", 1),
            ("playlist_items", i64::from(playlist.is_some())),
        ] {
            let count: i64 = connection
                .query_row(
                    &format!("SELECT COUNT(*) FROM {table} t JOIN assets a USING(asset_id) WHERE a.path = ?1"),
                    [path],
                    |row| row.get(0),
                )
                .expect(table);
            assert_eq!(count, expected, "{table}");
        }
        for table in ["entry_thumbnails", "hardlink_members"] {
            let found: String = connection
                .query_row(&format!("SELECT path FROM {table}"), [], |row| row.get(0))
                .expect(table);
            assert_eq!(found, path, "{table}");
        }
    };
    let result = library.organize(TEMPLATE, SONGS);
    assert_eq!(result.moved.len(), 3);
    assert!(result.failures.is_empty());
    assert_eq!(result.status, OrganizePlanStatus::Done);
    check("音乐/林间/夜航/01 出港.flac");
    let folders = library
        .state
        .load_repository_tree(&repo_id)
        .expect("tree")
        .tree;
    assert!(
        serde_json::to_string(&folders)
            .expect("json")
            .contains("音乐/林间/夜航"),
        "新文件夹马上进目录树"
    );
    library.sync();
    check("音乐/林间/夜航/01 出港.flac");
    let plans = library.plans();
    assert_eq!((plans[0].total, plans[0].moved), (3, 3));

    let undone = library.undo(&result.plan_id);
    assert_eq!(undone.moved.len(), 3);
    assert_eq!(undone.status, OrganizePlanStatus::Undone);
    check("下载/a.flac");
    assert!(library.exists("音乐") && !library.exists("音乐/林间"));
    assert!(library
        .act(&result.plan_id, OrganizePlanAction::Undo)
        .is_err());
}

/// 两个位置各断一次：记了没移，移了没记。每种再分继续和退回，中间都先跑一次同步，
/// 和应用重新打开时一样。
#[test]
fn interrupted_plans_can_continue_or_go_back() {
    let everything = |library: &Library| library.files();
    for point in ["recorded", "moved"] {
        for after in 0..3 {
            for action in [OrganizePlanAction::Continue, OrganizePlanAction::Undo] {
                for syncs in [false, true] {
                    let case = format!("{point}-{after}-{action:?}-{syncs}");
                    let library = Library::songs("organize-crash");
                    let before = everything(&library);
                    let request = library.confirmed(TEMPLATE, SONGS);
                    set_operation_crash(Some((point, after)));
                    assert!(
                        catch_unwind(AssertUnwindSafe(|| library.run(request))).is_err(),
                        "{case}"
                    );
                    assert_eq!(library.files().len(), 3, "{case}");
                    if syncs {
                        let result = library.sync();
                        assert_eq!(
                            (result.created_assets, result.deleted_assets),
                            (0, 0),
                            "{case}"
                        );
                        library.assert_consistent();
                    }
                    let plans = library.plans();
                    assert_eq!(plans[0].status, OrganizePlanStatus::Running, "{case}");
                    let result = library.act(&plans[0].plan_id, action).expect(&case);
                    assert!(result.failures.is_empty(), "{case}: {:?}", result.failures);
                    library.assert_consistent();
                    if action == OrganizePlanAction::Undo {
                        assert_eq!(everything(&library), before, "{case}");
                        assert!(!library.exists("音乐"), "{case}：新建的文件夹收走了");
                        assert_eq!(result.status, OrganizePlanStatus::Undone);
                    } else {
                        assert_eq!(result.moved.len(), 3, "{case}");
                        assert!(library.exists("音乐/北纬/夜航/03 灯塔.flac"), "{case}");
                    }
                }
            }
        }
    }
}

/// 退回也会断。停在退回中的计划，选继续还是退回都是接着退。
#[test]
fn an_interrupted_undo_finishes_going_back() {
    for point in ["recorded", "moved"] {
        for action in [OrganizePlanAction::Continue, OrganizePlanAction::Undo] {
            let library = Library::songs("organize-undo-crash");
            let before = library.files();
            let plan_id = library.organize(TEMPLATE, SONGS).plan_id;
            set_operation_crash(Some((point, 1)));
            assert!(catch_unwind(AssertUnwindSafe(|| library.undo(&plan_id))).is_err());
            assert_eq!(library.plans()[0].status, OrganizePlanStatus::Undoing);
            library.sync();
            let result = library.act(&plan_id, action).expect("back");
            assert_eq!(result.moved.len(), 3);
            assert_eq!(library.files(), before);
            library.assert_consistent();
        }
    }
}

/// 断电可能让后写的记录丢掉：文件移了，步骤却还是「没开始」。靠内容认出来，不当成文件没了。
#[test]
fn lost_records_are_rebuilt_from_the_disk() {
    let library = Library::songs("organize-lost");
    let request = library.confirmed(TEMPLATE, SONGS);
    set_operation_crash(Some(("moved", 0)));
    assert!(catch_unwind(AssertUnwindSafe(|| library.run(request))).is_err());
    let connection = open(&library.state, &library.repo_id);
    connection
        .execute("UPDATE operation_items SET state = 'pending'", [])
        .expect("丢记录");
    drop(connection);
    let result = library
        .act(&library.plans()[0].plan_id, OrganizePlanAction::Continue)
        .expect("continue");
    assert_eq!((result.moved.len(), result.failures.len()), (3, 0));
    library.assert_consistent();

    // 反过来，也可能记着完成、文件却还在原处。
    let library = Library::songs("organize-lost-move");
    let request = library.confirmed(TEMPLATE, SONGS);
    set_operation_crash(Some(("recorded", 1)));
    assert!(catch_unwind(AssertUnwindSafe(|| library.run(request))).is_err());
    fs::rename(
        library.folder.join("音乐/林间/夜航/01 出港.flac"),
        library.folder.join("下载/a.flac"),
    )
    .expect("改名没落盘");
    let result = library
        .act(&library.plans()[0].plan_id, OrganizePlanAction::Continue)
        .expect("continue");
    assert_eq!((result.moved.len(), result.failures.len()), (3, 0));
    library.assert_consistent();
}

/// 预览以后目标被别的程序占了、文件被改过、文件没了：各自报告，别的照移，占着的文件不动。
#[test]
fn changes_after_the_preview_are_reported() {
    let library = Library::songs("organize-changed");
    let request = library.confirmed(TEMPLATE, SONGS);
    library.write("音乐/林间/夜航/01 出港.flac", "别人的");
    library.write("下载/b.flac", "改过的内容");
    let result = library.run(request).expect("run");
    assert_eq!(
        pairs(&result.moved),
        [("下载/c.flac", "音乐/北纬/夜航/03 灯塔.flac")]
    );
    let failures = result
        .failures
        .iter()
        .map(|failure| (failure.path.as_str(), failure.error.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        failures,
        [
            ("下载/a.flac", "目标位置已有同名文件"),
            ("下载/b.flac", "文件在预览以后变了，没有移动"),
        ]
    );
    let files = library.files();
    assert_eq!(files["音乐/林间/夜航/01 出港.flac"], "别人的");
    assert_eq!(files["下载/a.flac"], "下载/a.flac");
}

/// 中断以后目标才被占：继续时那一项报冲突，两个文件都在。
#[test]
fn a_target_taken_during_the_break_is_not_replaced() {
    let library = Library::songs("organize-break");
    let request = library.confirmed(TEMPLATE, SONGS);
    set_operation_crash(Some(("recorded", 0)));
    assert!(catch_unwind(AssertUnwindSafe(|| library.run(request))).is_err());
    library.write("音乐/林间/夜航/01 出港.flac", "别人的");
    let result = library
        .act(&library.plans()[0].plan_id, OrganizePlanAction::Continue)
        .expect("continue");
    assert_eq!(result.moved.len(), 2);
    assert_eq!(result.failures[0].path, "下载/a.flac");
    let files = library.files();
    assert_eq!(files["音乐/林间/夜航/01 出港.flac"], "别人的");
    assert_eq!(files["下载/a.flac"], "下载/a.flac");
}

/// 退回时原位置被占：那一项留在新位置并报告，其余退回；位置让出来以后能再退一次。
#[test]
fn undo_reports_a_taken_original_place() {
    let library = Library::songs("organize-undo-taken");
    let plan_id = library.organize(TEMPLATE, SONGS).plan_id;
    library.write("下载/b.flac", "新下载的");
    library.sync();
    let result = library.undo(&plan_id);
    assert_eq!(result.moved.len(), 2);
    assert_eq!(result.status, OrganizePlanStatus::Done);
    assert_eq!(result.failures.len(), 1);
    assert_eq!(result.failures[0].path, "音乐/林间/夜航/02 夜航.flac");
    assert_eq!(result.failures[0].error, "原来的位置已有同名文件");
    let files = library.files();
    assert_eq!(files["下载/b.flac"], "新下载的");
    assert_eq!(files["音乐/林间/夜航/02 夜航.flac"], "下载/b.flac");
    assert!(!library.exists("音乐/北纬"), "空了的收走，还有文件的留着");

    fs::remove_file(library.folder.join("下载/b.flac")).expect("让位");
    library.sync();
    let result = library.undo(&plan_id);
    assert_eq!(result.status, OrganizePlanStatus::Undone);
    assert!(result.failures.is_empty());
    library.assert_consistent();
    assert!(!library.exists("音乐"));
}

/// 甲换乙、乙换甲，再加一条接龙和一个只改大小写的：都到位，不留临时名字；断在中间也能继续和退回。
#[test]
fn swapped_names_reach_their_places() {
    let files = [
        ("a.txt", json!({"title": "b"})),
        ("b.txt", json!({"title": "a"})),
        ("c.txt", json!({"title": "d"})),
        ("d.txt", json!({"title": "e"})),
        ("f.txt", json!({"title": "F"})),
    ];
    let paths = files.iter().map(|(path, _)| *path).collect::<Vec<_>>();
    let targets = [
        ("a.txt", "b.txt"),
        ("b.txt", "a.txt"),
        ("c.txt", "d.txt"),
        ("d.txt", "e.txt"),
        ("f.txt", "F.txt"),
    ];
    let library = Library::new("organize-swap", &files);
    let before = library.files();
    let result = library.organize("{title}", &paths);
    let mut moved = pairs(&result.moved);
    moved.sort();
    assert_eq!(moved, targets);
    library.assert_consistent();
    assert_eq!(library.undo(&result.plan_id).moved.len(), 5);
    assert_eq!(library.files(), before);
    library.assert_consistent();

    for (point, after) in (0..7).flat_map(|after| [("recorded", after), ("moved", after)]) {
        for action in [OrganizePlanAction::Continue, OrganizePlanAction::Undo] {
            let library = Library::new("organize-swap-crash", &files);
            let request = library.confirmed("{title}", &paths);
            set_operation_crash(Some((point, after)));
            assert!(catch_unwind(AssertUnwindSafe(|| library.run(request))).is_err());
            library.sync();
            let result = library
                .act(&library.plans()[0].plan_id, action)
                .expect("resume");
            assert!(
                result.failures.is_empty(),
                "{point} {after}: {:?}",
                result.failures
            );
            library.assert_consistent();
            if action == OrganizePlanAction::Undo {
                assert_eq!(library.files(), before);
            } else {
                assert_eq!(library.files()["b.txt"], "a.txt");
            }
        }
    }
}

/// 换位置换到一半，位置被外来的文件占了：借了临时名字的文件放到原处旁边，不留临时名字，也还能退回。
#[test]
fn a_parked_file_is_never_left_with_a_temporary_name() {
    let library = Library::new(
        "organize-parked",
        &[
            ("a.txt", json!({"title": "b"})),
            ("b.txt", json!({"title": "a"})),
        ],
    );
    let request = library.confirmed("{title}", &["a.txt", "b.txt"]);
    // 第一步借名、第二步 b→a 都做完，停在第三步动手之前，这时 b 的位置空着。
    set_operation_crash(Some(("recorded", 2)));
    assert!(catch_unwind(AssertUnwindSafe(|| library.run(request))).is_err());
    library.write("b.txt", "外来的");
    let plan_id = library.plans()[0].plan_id.clone();
    let result = library
        .act(&plan_id, OrganizePlanAction::Continue)
        .expect("continue");
    assert_eq!(pairs(&result.moved), [("b.txt", "a.txt")]);
    assert!(result.failures[0].error.contains("a (2).txt"));
    let files = library.files();
    assert_eq!(files["a (2).txt"], "a.txt");
    assert_eq!(files["b.txt"], "外来的");
    library.assert_consistent();

    fs::remove_file(library.folder.join("b.txt")).expect("让位");
    let result = library.undo(&plan_id);
    assert!(result.failures.is_empty(), "{:?}", result.failures);
    assert_eq!(result.status, OrganizePlanStatus::Undone);
    assert_eq!(
        library.files(),
        BTreeMap::from([
            ("a.txt".to_string(), "a.txt".to_string()),
            ("b.txt".to_string(), "b.txt".to_string())
        ])
    );
}

/// 库里没记上时文件放回原处，别的文件照移。
#[test]
fn a_failed_record_puts_the_file_back() {
    let library = Library::songs("organize-record-fails");
    let request = library.confirmed(TEMPLATE, SONGS);
    open(&library.state, &library.repo_id)
        .execute_batch(
            "CREATE TRIGGER broken BEFORE UPDATE OF path ON assets WHEN OLD.path = '下载/b.flac'
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .expect("trigger");
    let result = library.run(request).expect("run");
    assert_eq!(result.moved.len(), 2);
    assert_eq!(result.failures[0].path, "下载/b.flac");
    assert!(library.exists("下载/b.flac"));
    library.assert_consistent();
}

/// 移走以后原处又来了同名的新文件，同步照常收下它；目标位置留着已删文件的记录时也能移进去，
/// 文件离开以后那条旧记录还在。
#[test]
fn old_records_do_not_block_paths() {
    let library = Library::new(
        "organize-reuse",
        &[
            ("下载/a.flac", song("林间", 1, "出港")),
            ("音乐/林间/夜航/01 出港.flac", json!({"comment": "旧的"})),
        ],
    );
    let target = "音乐/林间/夜航/01 出港.flac";
    fs::remove_file(library.folder.join(target)).expect("删掉旧文件");
    library.sync();
    let result = library.organize(TEMPLATE, &["下载/a.flac"]);
    assert_eq!(result.moved.len(), 1);
    let moved = library.ids["下载/a.flac"].clone();
    assert_eq!(library.path_of(&moved).as_deref(), Some(target));

    library.write("下载/a.flac", "又下载了一个");
    let synced = library.sync();
    assert_eq!((synced.created_assets, synced.deleted_assets), (1, 0));
    assert_eq!(library.path_of(&moved).as_deref(), Some(target));

    fs::remove_file(library.folder.join("下载/a.flac")).expect("让位");
    library.sync();
    library.undo(&result.plan_id);
    assert_eq!(library.path_of(&moved).as_deref(), Some("下载/a.flac"));
    let old: String = open(&library.state, &library.repo_id)
        .query_row(
            "SELECT path FROM assets WHERE asset_id = ?1 AND status = 'deleted'",
            [&library.ids[target]],
            |row| row.get(0),
        )
        .expect("旧记录");
    assert_eq!(old, target);
}

/// 中途取消：停在两步之间，计划留着，可以继续。
#[test]
fn cancelling_leaves_an_unfinished_plan() {
    struct After(std::sync::atomic::AtomicUsize);
    impl CancellationCheck for After {
        fn is_cancelled(&self) -> bool {
            use std::sync::atomic::Ordering::Relaxed;
            self.0
                .fetch_update(Relaxed, Relaxed, |left| left.checked_sub(1))
                .is_err()
        }
    }
    let library = Library::songs("organize-cancel");
    let mut seen = Vec::new();
    let error = library
        .state
        .run_organize(
            library.confirmed(TEMPLATE, SONGS),
            &After(4.into()),
            &mut |progress| {
                seen.push(progress.current);
                Ok(())
            },
        )
        .expect_err("取消");
    assert_eq!(error, "repository operation cancelled");
    assert_eq!(seen, [0, 1, 2, 3]);
    library.assert_consistent();
    let plan = &library.plans()[0];
    assert_eq!(plan.status, OrganizePlanStatus::Running);
    assert_eq!((plan.total, plan.moved), (3, 1));
    let result = library
        .act(&plan.plan_id, OrganizePlanAction::Continue)
        .expect("continue");
    assert_eq!(result.moved.len(), 3);
}

/// 几千个文件：预览、移动、退回都要在能等的时间里做完。
#[test]
fn thousands_of_files_finish_in_time() {
    let names = (0..3000)
        .map(|index| (format!("下载/{index}.txt"), index))
        .collect::<Vec<_>>();
    let files = names
        .iter()
        .map(|(path, index)| {
            let metadata = json!({
                "artist": format!("歌手 {}", index % 40),
                "album": format!("专辑 {}", index % 300),
                "trackNumber": index % 10,
                "title": format!("曲目 {index}"),
            });
            (path.as_str(), metadata)
        })
        .collect::<Vec<_>>();
    let library = Library::new("organize-bulk", &files);
    let paths = files.iter().map(|(path, _)| *path).collect::<Vec<_>>();
    let started = std::time::Instant::now();
    let request = library.confirmed(TEMPLATE, &paths);
    let previewed = started.elapsed();
    assert_eq!(request.items.len(), 3000);
    let result = library.run(request).expect("run");
    let moved = started.elapsed() - previewed;
    assert_eq!((result.moved.len(), result.failures.len()), (3000, 0));
    let undone = library.undo(&result.plan_id);
    let returned = started.elapsed() - previewed - moved;
    assert_eq!(undone.moved.len(), 3000);
    println!("3000 个文件：预览 {previewed:?}，移动 {moved:?}，退回 {returned:?}");
    assert!(previewed < Duration::from_secs(5), "{previewed:?}");
    // 防的是步数一多就成倍变慢。共用的 Windows CI 机器打开文件慢几十倍，又和别的测试抢磁盘，实测 30 到 70 秒。
    let limit = Duration::from_secs(if cfg!(windows) { 180 } else { 60 });
    assert!(moved < limit, "{moved:?}");
    assert!(returned < limit, "{returned:?}");
}
