//! 按内容找素材的索引：版本号一样、还是旧索引的库，打开时换掉。

use super::*;

#[test]
fn an_old_content_index_is_replaced_on_open() {
    let (state, root, repo_root, _) = create_test_state("content-index");
    let repo_id = create_repository_without_initial_sync(&state, &repo_root);
    let repo = state.load_repository_record(&repo_id).expect("repository");
    let open = || state.open_repository_connection(&repo).expect("open");
    let indexes = |connection: &Connection| {
        let mut statement = connection
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'index'
                   AND name IN ('idx_assets_repo_content', 'idx_assets_repo_hash')",
            )
            .expect("indexes");
        let names = statement.query_map([], |row| row.get::<_, String>(0));
        let names = names.expect("indexes").collect::<Result<Vec<_>, _>>();
        names.expect("indexes")
    };
    let connection = open();
    assert_eq!(indexes(&connection), ["idx_assets_repo_content"]);
    connection
        .execute_batch(
            "DROP INDEX idx_assets_repo_content;
             CREATE INDEX idx_assets_repo_hash ON assets(repo_id, hash);",
        )
        .expect("old index");
    drop(connection);
    assert_eq!(indexes(&open()), ["idx_assets_repo_content"]);
    drop(state);
    fs::remove_dir_all(root).expect("cleanup");
}
