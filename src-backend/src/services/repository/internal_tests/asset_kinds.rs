//! 素材主类型在目录浏览、搜索和智能文件夹里的端到端行为。

use super::*;
use crate::services::repository::test_support::install_library_kind_plugin;

fn set_metadata(connection: &Connection, repo_id: &LibraryKey, path: &str, key: &str, value: &str) {
    let changed = connection
        .execute(
            r#"
            INSERT OR REPLACE INTO metadata (asset_id, key, value_type, value_json, version, updated_at)
            SELECT asset_id, ?3, 'string', ?4, 1, ?5 FROM assets WHERE repo_id = ?1 AND path = ?2
            "#,
            params![repo_id, path, key, value, now_rfc3339()],
        )
        .expect("metadata should be written");
    assert_eq!(changed, 1, "{path}");
}

fn browse(state: &RepositoryState, repo_id: &str) -> BTreeMap<String, Option<String>> {
    state
        .load_file_browser(FileBrowserRequest {
            repo_id: repo_id.to_string(),
            directory_path: None,
            include_tree: Some(false),
            special_location: None,
            offset: None,
            limit: None,
            sort: None,
        })
        .expect("browser should load")
        .entries
        .into_iter()
        .map(|entry| (entry.path, entry.asset_kind))
        .collect()
}

fn search(state: &RepositoryState, repo_id: &str, condition: serde_json::Value) -> Vec<String> {
    let request =
        serde_json::json!({ "repoId": repo_id, "query": { "version": 2, "where": condition } });
    let mut paths = state
        .search_assets(serde_json::from_value(request).expect("request should parse"))
        .expect("search should complete")
        .results
        .into_iter()
        .map(|hit| hit.path)
        .collect::<Vec<_>>();
    paths.sort();
    paths
}

/// 同一个文件夹里混放几种素材：各自有类型，能按类型筛，智能文件夹也认。
#[test]
fn mixed_folder_gets_a_kind_per_asset_and_filters_by_it() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("asset-kinds");
    for name in ["cover.png", "clip.mkv", "episode.mkv", "notes.txt"] {
        fs::write(repo_root.join(name), name).expect("file should be written");
    }
    fs::create_dir_all(repo_root.join("Sub")).expect("directory should be created");
    let repo_id = create_repository_for_path(&state, &repo_root);
    install_library_kind_plugin(
        &state,
        "user.kind-image",
        serde_json::json!({ "id": "image", "match": [{ "extensions": ["png"] }] }),
    );
    install_library_kind_plugin(
        &state,
        "user.kind-video",
        serde_json::json!({ "id": "video", "match": [{ "extensions": ["mkv"] }] }),
    );
    install_library_kind_plugin(
        &state,
        "user.kind-anime",
        serde_json::json!({ "id": "anime", "match": [
            { "extensions": ["mkv"], "fields": ["episodeNumber"] }
        ] }),
    );
    let repo = state
        .load_repository_record(&repo_id)
        .expect("repository record should load");
    let connection = state
        .open_repository_connection(&repo)
        .expect("repository connection should open");
    set_metadata(
        &connection,
        &library_of(&state, &repo_id),
        "episode.mkv",
        "episodeNumber",
        "\"1\"",
    );

    let kinds = browse(&state, &repo_id);
    assert_eq!(kinds["cover.png"].as_deref(), Some("image"));
    assert_eq!(kinds["clip.mkv"].as_deref(), Some("video"));
    assert_eq!(kinds["episode.mkv"].as_deref(), Some("anime"));
    assert_eq!(kinds["notes.txt"], None);
    assert_eq!(kinds["Sub"], None);

    let by = |filter| search(&state, &repo_id, filter);
    assert_eq!(
        by(serde_json::json!({ "field": "asset.kind", "op": "is", "value": ["image", "anime"] })),
        ["cover.png", "episode.mkv"]
    );
    assert_eq!(
        by(
            serde_json::json!({ "none": [{ "field": "asset.kind", "op": "is", "value": "video" }] })
        ),
        ["cover.png", "episode.mkv", "notes.txt"]
    );
    assert_eq!(
        by(serde_json::json!({ "all": [] })),
        Vec::<String>::new(),
        "没有条件的搜索不返回全部"
    );

    state
        .create_smart_folder(SmartFolderMutationRequest {
            repo_id: repo_id.clone(),
            smart_folder_id: Some("smart-anime".to_string()),
            parent_id: None,
            name: "Anime".to_string(),
            query: EntryQuery::of(Condition::field("asset.kind", "is", "anime")),
            inherits: true,
        })
        .expect("smart folder should be created");
    let list = state
        .list_smart_folder(&repo_id, "smart-anime", None)
        .expect("smart folder should query")
        .list;
    let results = read_list(&state, &repo_id, &list);
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].asset_kind.as_deref(), Some("anime"));

    let queried = state
        .list_entries(
            &repo_id,
            EntryQuery::of(Condition::field("asset.kind", "is", "anime")),
            None,
        )
        .expect("unsaved filter should query");
    assert_eq!(queried.list.rows[0].path, "episode.mkv");
    assert_eq!(queried.list.total, 1);
    assert!(queried.unread.is_empty());

    // 用户写明的类型优先于规则，下一次读取就生效。
    set_metadata(
        &connection,
        &library_of(&state, &repo_id),
        "notes.txt",
        "libraryKind",
        "\"image\"",
    );
    assert_eq!(
        browse(&state, &repo_id)["notes.txt"].as_deref(),
        Some("image")
    );

    drop(connection);
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

/// 分页读目录和一次读完，组的总数和次序一致；别的目录和已删除的不算进来。
#[test]
fn album_count_covers_the_whole_directory_when_paged() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("asset-groups");
    fs::create_dir_all(repo_root.join("Mix/Other")).expect("directory should be created");
    for name in [
        "Mix/1.mp3",
        "Mix/2.mp3",
        "Mix/3.mp3",
        "Mix/Other/4.mp3",
        "Mix/cover.png",
    ] {
        fs::write(repo_root.join(name), name).expect("file should be written");
    }
    let repo_id = create_repository_for_path(&state, &repo_root);
    install_library_kind_plugin(
        &state,
        "user.kind-audio",
        serde_json::json!({
            "id": "audio",
            "match": [{ "extensions": ["mp3"] }],
            "group": { "label": "专辑", "by": ["album"], "title": "album", "order": ["trackNumber"] }
        }),
    );
    let repo = state
        .load_repository_record(&repo_id)
        .expect("repository record should load");
    let connection = state
        .open_repository_connection(&repo)
        .expect("repository connection should open");
    for (path, track) in [
        ("Mix/1.mp3", "3"),
        ("Mix/2.mp3", "2"),
        ("Mix/3.mp3", "1"),
        ("Mix/Other/4.mp3", "4"),
    ] {
        set_metadata(
            &connection,
            &library_of(&state, &repo_id),
            path,
            "album",
            "\"Night\"",
        );
        set_metadata(
            &connection,
            &library_of(&state, &repo_id),
            path,
            "trackNumber",
            track,
        );
    }
    let page = |offset, limit| {
        state
            .load_file_browser(FileBrowserRequest {
                repo_id: repo_id.clone(),
                directory_path: Some("Mix".to_string()),
                include_tree: Some(false),
                special_location: None,
                offset: Some(offset),
                limit,
                sort: None,
            })
            .expect("browser should load")
            .entries
    };
    let whole = page(0, None);
    let paged = (0..whole.len())
        .flat_map(|offset| page(offset, Some(1)))
        .collect::<Vec<_>>();
    let groups = |entries: &[FileBrowserEntry]| {
        entries
            .iter()
            .map(|entry| (entry.path.clone(), entry.asset_group.clone()))
            .collect::<BTreeMap<_, _>>()
    };
    assert_eq!(groups(&whole), groups(&paged));
    let group = |path: &str| groups(&paged)[path].clone();
    let first = group("Mix/1.mp3").expect("track should be grouped");
    assert_eq!(
        (first.title.as_str(), first.count, first.position),
        ("Night", 3, 3)
    );
    assert_eq!(group("Mix/3.mp3").unwrap().position, 1);
    assert_eq!(group("Mix/cover.png"), None);

    drop(connection);
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

/// 缺号按整个资源库算：列表收窄了、同一季分在两个目录，都不会把没列出来的说成缺。
#[test]
fn gaps_are_counted_over_the_whole_library() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("asset-group-gaps");
    fs::create_dir_all(repo_root.join("Rest")).expect("directory should be created");
    let files = ["1.mkv", "2.mp4", "3.mkv", "6.mkv", "Rest/4.mkv"];
    for name in files {
        fs::write(repo_root.join(name), name).expect("file should be written");
    }
    let repo_id = create_repository_for_path(&state, &repo_root);
    install_library_kind_plugin(
        &state,
        "user.kind-anime",
        serde_json::json!({
            "id": "anime",
            "match": [{ "extensions": ["mkv", "mp4"] }],
            "group": {
                "label": "系列", "by": ["title"], "title": "title",
                "order": ["episodeNumber"], "unit": "集"
            }
        }),
    );
    let repo = state
        .load_repository_record(&repo_id)
        .expect("repository record should load");
    let connection = state
        .open_repository_connection(&repo)
        .expect("repository connection should open");
    for path in files {
        let number = &path[path.len() - 5..path.len() - 4];
        set_metadata(
            &connection,
            &library_of(&state, &repo_id),
            path,
            "title",
            "\"A\"",
        );
        set_metadata(
            &connection,
            &library_of(&state, &repo_id),
            path,
            "episodeNumber",
            number,
        );
    }
    let gaps = |entries: Vec<FileBrowserEntry>| {
        let group = entries.iter().find_map(|entry| entry.asset_group.clone());
        let group = group.expect("episodes should be grouped");
        (group.count, group.missing)
    };
    let query = EntryQuery::of(Condition::field("asset.extension", "is", "mkv"));
    let narrowed = listed_entries(&state, &repo_id, query);
    assert_eq!(gaps(narrowed), (4, vec![5]), "总数按列表，缺号按全库");

    let directory = |limit| {
        state
            .load_file_browser(FileBrowserRequest {
                repo_id: repo_id.clone(),
                directory_path: None,
                include_tree: Some(false),
                special_location: None,
                offset: None,
                limit,
                sort: None,
            })
            .expect("browser should load")
            .entries
    };
    assert_eq!(gaps(directory(None)), (4, vec![5]));
    assert_eq!(gaps(directory(Some(2))), (4, vec![5]), "分页也一样");

    let asset_id = directory(None)
        .into_iter()
        .find_map(|entry| entry.asset_id)
        .expect("file should have an asset");
    let detail = state
        .load_asset_detail(&repo_id, &asset_id)
        .expect("detail should load");
    assert_eq!(detail.asset_kind.as_deref(), Some("anime"));

    // 从任何一集问，都是整季按集号排，另一个目录里的也在。
    let listed = state
        .list_group_members(&repo_id, &asset_id)
        .expect("members should load")
        .expect("episode should be grouped");
    let rows = listed
        .members
        .iter()
        .map(|member| (member.path.as_str(), member.title.as_str(), member.number))
        .collect::<Vec<_>>();
    assert_eq!(
        rows,
        [
            ("1.mkv", "1", Some(1)),
            ("2.mp4", "2", Some(2)),
            ("3.mkv", "3", Some(3)),
            ("Rest/4.mkv", "4", Some(4)),
            ("6.mkv", "6", Some(6)),
        ]
    );
    let own = &listed.members[listed.group.position - 1];
    assert_eq!(own.asset_id, asset_id);
    assert_eq!((listed.group.count, listed.group.missing), (5, vec![5]));

    drop(connection);
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

/// 文字次序按自然序，成员标题取声明的字段；进度和时长跟着成员一起回来，已删除的不算。
#[test]
fn group_members_follow_natural_order_with_titles_and_progress() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("asset-group-members");
    fs::create_dir_all(repo_root.join("RJ1")).expect("directory should be created");
    let files = ["RJ1/10.mp3", "RJ1/2.mp3", "RJ1/1.mp3", "alone.mp3"];
    for name in files {
        fs::write(repo_root.join(name), name).expect("file should be written");
    }
    let repo_id = create_repository_for_path(&state, &repo_root);
    install_library_kind_plugin(
        &state,
        "user.kind-works",
        serde_json::json!({
            "id": "works",
            "match": [{ "extensions": ["mp3"] }],
            "group": {
                "label": "作品", "by": ["workId"], "title": "workTitle",
                "memberTitle": "trackTitle", "order": ["trackPath"],
                "memberNote": ["durationMs", "bitrate"], "noun": "轨"
            }
        }),
    );
    let repo = state
        .load_repository_record(&repo_id)
        .expect("repository record should load");
    let connection = state
        .open_repository_connection(&repo)
        .expect("repository connection should open");
    for path in files {
        set_metadata(
            &connection,
            &library_of(&state, &repo_id),
            path,
            "trackPath",
            &format!("\"{path}\""),
        );
    }
    for path in ["RJ1/10.mp3", "RJ1/2.mp3", "RJ1/1.mp3"] {
        set_metadata(
            &connection,
            &library_of(&state, &repo_id),
            path,
            "workId",
            "\"RJ1\"",
        );
    }
    set_metadata(
        &connection,
        &library_of(&state, &repo_id),
        "alone.mp3",
        "workId",
        "\"RJ2\"",
    );
    set_metadata(
        &connection,
        &library_of(&state, &repo_id),
        "RJ1/2.mp3",
        "trackTitle",
        "\"雨声\"",
    );
    set_metadata(
        &connection,
        &library_of(&state, &repo_id),
        "RJ1/2.mp3",
        "durationMs",
        "90000",
    );
    let id_of = |path: &str| {
        connection
            .query_row(
                "SELECT asset_id FROM assets WHERE path = ?1",
                [path],
                |row| row.get::<_, String>(0),
            )
            .expect("asset should exist")
    };
    state
        .record_progress(ProgressRecordRequest {
            repo_id: repo_id.clone(),
            asset_id: id_of("RJ1/1.mp3"),
            percent: 40.0,
            position_ms: Some(4_000),
            duration_ms: Some(10_000),
            position_label: None,
            finished: false,
        })
        .expect("progress should record");
    let members = |path: &str| {
        state
            .list_group_members(&repo_id, &id_of(path))
            .expect("members should load")
    };

    let picture = root.join("cover.png");
    fs::write(&picture, "png").expect("thumbnail should be written");
    let picture = picture.to_string_lossy().to_string();
    connection
        .execute(
            "UPDATE assets SET thumbnail_path = ?1 WHERE path = 'RJ1/2.mp3'",
            [&picture],
        )
        .expect("thumbnail should be set");

    let listed = members("RJ1/10.mp3").expect("track should be grouped");
    let rows = listed
        .members
        .iter()
        .map(|member| {
            let percent = member.progress.as_ref().map(|progress| progress.percent);
            (
                member.title.as_str(),
                member.number,
                member.duration_ms,
                percent,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rows,
        [
            ("1", None, Some(10_000), Some(40.0)),
            ("雨声", None, Some(90_000), None),
            ("10", None, None, None),
        ]
    );
    let pictures = listed
        .members
        .iter()
        .map(|member| member.thumbnail_path.is_some())
        .collect::<Vec<_>>();
    assert_eq!(pictures, [false, true, false], "缩略图跟着成员回来");
    assert_eq!(listed.group.noun.as_deref(), Some("轨"));
    let notes = listed.members.iter().map(|member| member.note.clone());
    let noted = vec![("durationMs".to_string(), serde_json::json!(90000))];
    assert_eq!(
        notes.collect::<Vec<_>>(),
        [vec![], noted, vec![]],
        "只列有值的字段"
    );
    assert!(listed.members.iter().all(|one| !one.modified_at.is_empty()));
    let sizes = listed.members.iter().map(|member| member.size_bytes);
    assert_eq!(sizes.collect::<Vec<_>>(), [9, 9, 10], "每个文件多大");
    assert_eq!(listed.group.position, 3);
    assert_eq!(members("alone.mp3"), None, "只有自己不成组");
    assert_eq!(
        state.list_group_members(&repo_id, "missing"),
        Ok(None),
        "素材已经不在"
    );

    drop(connection);
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

/// 写了 `sameFolder` 的组，别的文件夹里同名的不算进来。
#[test]
fn a_group_can_be_kept_inside_one_folder() {
    let draft = || serde_json::json!({ "draftTitle": "海报" });
    let (state, root, repo_id, ids) = super::grouping::library(
        "same-folder",
        &[
            ("甲/海报.dqq", draft()),
            ("甲/海报 2.dqq", draft()),
            ("乙/海报.dqq", draft()),
        ],
    );
    install_library_kind_plugin(
        &state,
        "user.kind-draft",
        serde_json::json!({
            "id": "draft",
            "match": [{ "extensions": ["dqq"] }],
            "group": {
                "label": "设计稿", "by": ["draftTitle"], "title": "draftTitle", "sameFolder": true
            }
        }),
    );
    let connection = super::grouping::open(&state, &repo_id);
    let kinds = AssetKinds::load(&state);
    let members = |path: &str| {
        let found = kinds.group_members(&connection, &library_of(&state, &repo_id), &ids[path]);
        found.expect("group").map(|group| group.members.len())
    };
    assert_eq!(members("甲/海报.dqq"), Some(2));
    assert_eq!(members("乙/海报.dqq"), None);
    drop(connection);
    let _ = fs::remove_dir_all(root);
}
