//! 元数据来源的测试：谁写的记成谁，撤销、重做和恢复带得回来，旧库升级以后都算用户的。

use super::grouping::{library, open};
use super::operation::{redo, undo};
use super::revision::edit;
use super::*;
use serde_json::json;

const PARSER: &str = "test.parser";

/// 一个文件的资源库，歌手和专辑是解析器填的。返回状态、临时目录、资源库和素材编号。
fn parsed(name: &str) -> (RepositoryState, PathBuf, String, String) {
    let (state, root, repo_id, ids) = library(name, &[("a.txt", json!({}))]);
    let id = ids["a.txt"].clone();
    let connection = open(&state, &repo_id);
    for (key, value) in [("artist", "甲"), ("album", "专辑")] {
        asset_store::fill_metadata(&connection, &id, key, &json!(value), PARSER, &now_rfc3339())
            .expect("fill");
    }
    (state, root, repo_id, id)
}

/// 一个字段的来源，和是不是等着重读。
fn origin(
    state: &RepositoryState,
    repo_id: &str,
    asset_id: &str,
    key: &str,
) -> (Option<String>, bool) {
    open(state, repo_id)
        .query_row(
            "SELECT filled_by, stale FROM metadata WHERE asset_id = ?1 AND key = ?2",
            [asset_id, key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("field")
}

fn parser(stale: bool) -> (Option<String>, bool) {
    (Some(PARSER.to_string()), stale)
}

/// 用户改过的来源清空，没碰的不变；撤销带回来，重做又清空。恢复到某次修订也一样。
#[test]
fn edits_clear_the_origin_and_undo_brings_it_back() {
    let (state, root, repo_id, id) = parsed("origin-undo");
    let origin = |key: &str| origin(&state, &repo_id, &id, key);
    edit(&state, &repo_id, &id, "rating", json!(3));
    assert_eq!(origin("artist"), parser(false), "没碰的字段不变");
    edit(&state, &repo_id, &id, "artist", json!("甲"));
    assert_eq!(origin("artist"), parser(false), "存回原值不算改过");
    edit(&state, &repo_id, &id, "artist", json!("乙"));
    assert_eq!(
        (origin("artist"), origin("album")),
        ((None, false), parser(false))
    );

    undo(&state, &repo_id);
    assert_eq!(origin("artist"), parser(true), "换回来的下次同步核对一遍");
    assert_eq!(origin("album"), parser(false));
    redo(&state, &repo_id);
    assert_eq!(origin("artist"), (None, false));

    let revisions = state
        .load_asset_detail(&repo_id, &id)
        .expect("detail")
        .revisions;
    let first = revisions.last().expect("the first edit");
    state
        .restore_revision(RevisionRestoreRequest {
            repo_id: repo_id.clone(),
            asset_id: id.clone(),
            revision_id: first.revision_id.clone(),
        })
        .expect("restore");
    assert_eq!(origin("artist"), parser(true));
    drop(state);
    fs::remove_dir_all(root).expect("cleanup");
}

/// 值没变、只是填它的人不同，恢复到那次修订时来源也跟着回去；没有记过来源的旧修订不动现在的。
#[test]
fn restoring_a_revision_restores_who_filled_equal_values() {
    let (state, root, repo_id, id) = parsed("origin-restore");
    let restore = |revision_id: &str| {
        let restored = state.restore_revision(RevisionRestoreRequest {
            repo_id: repo_id.clone(),
            asset_id: id.clone(),
            revision_id: revision_id.to_string(),
        });
        restored.expect("restore");
        origin(&state, &repo_id, &id, "artist")
    };
    let latest = || {
        let detail = state.load_asset_detail(&repo_id, &id).expect("detail");
        detail.revisions[0].revision_id.clone()
    };
    edit(&state, &repo_id, &id, "rating", json!(3));
    let by_parser = latest();
    edit(&state, &repo_id, &id, "artist", json!("乙"));
    edit(&state, &repo_id, &id, "artist", json!("甲"));
    let by_user = latest();
    assert_eq!(origin(&state, &repo_id, &id, "artist"), (None, false));
    assert_eq!(restore(&by_parser), parser(true));
    assert_eq!(restore(&by_user), (None, false));
    assert_eq!(restore(&by_parser), parser(true));
    open(&state, &repo_id)
        .execute(
            "UPDATE revisions SET filled_by_json = NULL WHERE revision_id = ?1",
            [&by_user],
        )
        .expect("old revision");
    assert_eq!(restore(&by_user), parser(true));
    drop(state);
    fs::remove_dir_all(root).expect("cleanup");
}

/// 收进来时带着的名字是用户的：插件先填的标题让位，文字正好一样也改算用户的。拿文件名顶上的不盖插件读出来的。
#[test]
fn a_collected_name_replaces_the_title_a_parser_filled() {
    let (state, root, repo_id, id) = parsed("origin-collected");
    let mut connection = open(&state, &repo_id);
    let mut collect = |filled: &str, brought: &str, origins: Origins| {
        let tx = connection.transaction().expect("transaction");
        let at = now_rfc3339();
        asset_store::fill_metadata(&tx, &id, "title", &json!(filled), PARSER, &at).expect("fill");
        let metadata = BTreeMap::from([("title".to_string(), json!(brought))]);
        write_metadata_for_asset_in_transaction(
            &tx,
            &library_of(&state, &repo_id),
            &id,
            &metadata,
            &origins,
            "eagle",
        )
        .expect("collect");
        tx.commit().expect("commit");
        let title = metadata_for_asset_path(&state, &repo_id, "a.txt")["title"].clone();
        (title, origin(&state, &repo_id, &id, "title").0)
    };
    for name in ["起的名字", "读出来的"] {
        let named = collect("读出来的", name, Origins::new());
        assert_eq!(named, (json!(name), None));
    }
    let seeded = Origins::from([("title".to_string(), FILENAME_ORIGIN.to_string())]);
    let kept = (json!("读出来的"), Some(PARSER.to_string()));
    assert_eq!(collect("读出来的", "a", seeded), kept);
    drop(connection);
    drop(state);
    fs::remove_dir_all(root).expect("cleanup");
}

/// 给插件看的元数据里没有按文件名种的标题，用户照着文件名写的有。
#[test]
fn plugins_do_not_see_a_seeded_title() {
    let (state, root, repo_id, id) = parsed("origin-known");
    let known = || {
        let known = load_known_metadata(&open(&state, &repo_id), &[id.clone()]).expect("known");
        known[&id].clone()
    };
    assert!(!known().contains_key("title"));
    assert_eq!(known()["artist"], json!("甲"));
    edit(&state, &repo_id, &id, "title", json!("别的"));
    edit(&state, &repo_id, &id, "title", json!("a.txt"));
    assert_eq!(known()["title"], json!("a.txt"));
    drop(state);
    fs::remove_dir_all(root).expect("cleanup");
}

/// 旧库补上来源一列时，只有从没动过的文件名标题认成宿主种的。
#[test]
fn only_untouched_file_name_titles_are_claimed() {
    let files = ["新.txt", "写回.txt", "别的.txt"].map(|name| (name, json!({})));
    let (state, root, repo_id, ids) = library("origin-titles", &files);
    // 改过又撤销：版本回到第一版，文字也是文件名。
    edit(&state, &repo_id, &ids["写回.txt"], "title", json!("我的"));
    undo(&state, &repo_id);
    let connection = open(&state, &repo_id);
    connection
        .execute_batch(
            "UPDATE metadata SET filled_by = NULL;
             UPDATE metadata SET value_json = '\"起过的\"' WHERE key = 'title' AND asset_id =
               (SELECT asset_id FROM assets WHERE path = '别的.txt');",
        )
        .expect("old library");
    asset_store::claim_seeded_titles(&connection).expect("claim");
    let title = |name: &str| origin(&state, &repo_id, &ids[name], "title").0;
    assert_eq!(title("新.txt").as_deref(), Some("momobako.filename"));
    assert_eq!((title("写回.txt"), title("别的.txt")), (None, None));
    drop(connection);
    drop(state);
    fs::remove_dir_all(root).expect("cleanup");
}

/// 采纳候选是用户的决定。只空着的字段才会填，填上以后没有来源。
#[test]
fn adopted_candidates_belong_to_the_user() {
    let (state, root, repo_id, id) = parsed("origin-adopt");
    edit(
        &state,
        &repo_id,
        &id,
        "providerCandidates",
        json!([{ "source": "网站", "fields": { "genre": "民谣", "artist": "丙" } }]),
    );
    let adopted = state
        .update_metadata_batch(
            serde_json::from_value(json!({
                "repoId": repo_id, "assetIds": [id], "adoptCandidates": true,
            }))
            .expect("request"),
        )
        .expect("adopt");
    assert_eq!(adopted.updated.len(), 1);
    assert_eq!(origin(&state, &repo_id, &id, "genre"), (None, false));
    assert_eq!(origin(&state, &repo_id, &id, "artist"), parser(false));
    drop(state);
    fs::remove_dir_all(root).expect("cleanup");
}

/// 第 5 版的库升级以后，开发中缺列的第 6 版补上列以后，原来的值都说不清是谁填的：文件内容变了也不动它们，撤销以前的修改照样行。
#[test]
fn values_without_a_record_count_as_the_users() {
    for version in [5, 6] {
        without_origin_columns(version);
    }
}

fn without_origin_columns(version: i64) {
    let (state, root, repo_id, id) = parsed(&format!("origin-columns-{version}"));
    open(&state, &repo_id)
        .execute_batch(&format!(
            "DROP INDEX idx_metadata_stale;
             ALTER TABLE metadata DROP COLUMN filled_by;
             ALTER TABLE metadata DROP COLUMN stale;
             ALTER TABLE revisions DROP COLUMN filled_by_json;
             UPDATE schema_version SET version = {version} WHERE component = 'repository';"
        ))
        .expect("old layout");
    assert_eq!(origin(&state, &repo_id, &id, "artist"), (None, false));
    let seeded = (Some("momobako.filename".to_string()), false);
    assert_eq!(origin(&state, &repo_id, &id, "title"), seeded);
    let folder = state.load_repository_record(&repo_id).expect("record");
    fs::write(Path::new(&folder.summary.path).join("a.txt"), "换了内容").expect("file");
    state
        .sync_repository(SyncRequest {
            repo_id: repo_id.clone(),
        })
        .expect("sync");
    let fields = metadata_for_asset_path(&state, &repo_id, "a.txt");
    assert_eq!(
        (&fields["artist"], &fields["album"]),
        (&json!("甲"), &json!("专辑"))
    );
    edit(&state, &repo_id, &id, "artist", json!("乙"));
    undo(&state, &repo_id);
    assert_eq!(origin(&state, &repo_id, &id, "artist"), (None, false));
    drop(state);
    fs::remove_dir_all(root).expect("cleanup");
}

/// 找等着重读的字段走部分索引：每次同步都要问，十万件的库不能翻整张元数据表。
#[test]
fn fields_waiting_to_be_read_are_found_through_an_index() {
    let (state, root, repo_id, _) = parsed("origin-index");
    let plan: String = open(&state, &repo_id)
        .query_row(
            "EXPLAIN QUERY PLAN SELECT asset_id, filled_by FROM metadata
             WHERE stale = 1 AND filled_by IS NOT NULL",
            [],
            |row| row.get(3),
        )
        .expect("plan");
    assert!(plan.contains("idx_metadata_stale"), "{plan}");
    drop(state);
    fs::remove_dir_all(root).expect("cleanup");
}
