//! 文件自己没变，旁边多了或少了文件、或者自己换了地方：看旁边和路径认资料的插件要重新问，用真的子进程。

use super::*;

const TRACK: &str = "作品/看旁边.mp3";

fn album(label: &str) -> Library {
    let defaults = json!({ "action": "metadata.defaults.batch", "sameFolder": true });
    let plugin = defaults_plugin(PLUGIN_ID, defaults);
    let library = Library::with_plugin(label, &plugin, &[(TRACK, b"track")]);
    library.rewrite("作品/别的.txt", b"other", 0);
    library.sync();
    library
}

impl Library {
    pub(super) fn lyrics(&self, path: &str) -> bool {
        let mut fields = self.fields(path);
        fields.remove("lyricStatus") == Some(by_plugin(json!("local")))
    }

    fn column(&self, path: &str, column: &str) -> Option<String> {
        let sql = format!("SELECT {column} FROM assets WHERE path = ?1");
        let database = self.database();
        database
            .query_row(&sql, [path], |row| row.get(0))
            .expect("记录")
    }

    pub(super) fn count(&self, table: &str) -> i64 {
        let sql = format!("SELECT COUNT(*) FROM {table}");
        let database = self.database();
        database
            .query_row(&sql, [], |row| row.get(0))
            .expect("数目")
    }

    fn rename(&self, path: &str, name: &str) {
        let request = FileRenameRequest {
            repo_id: self.fixture.repo_id.clone(),
            path: path.to_string(),
            new_name: name.to_string(),
            expected: Vec::new(),
        };
        let state = &self.fixture.runtime.repository_state;
        state.rename_entry(request).expect("改名");
    }
}

/// 旁边放进歌词，整库同步当场补上；监听报来的先记下，下次整库同步补。答得一样的邻居一个字也不写。
#[test]
fn lyrics_put_beside_a_track_are_noticed() {
    let library = album("neighbours-lyrics");
    assert!(!library.lyrics(TRACK));
    let quiet = |library: &Library| {
        ["updated_at", "version", "defaults_from"].map(|column| {
            let sql = format!("CAST({column} AS TEXT)");
            library.column("作品/别的.txt", &sql)
        })
    };
    let before = quiet(&library);
    let queued = "asset_index_queue WHERE asset_id =
        (SELECT asset_id FROM assets WHERE path = '作品/别的.txt')";
    let clear = "DELETE FROM asset_index_queue";
    library.database().execute(clear, []).expect("清队列");
    library.rewrite("作品/看旁边.lrc", b"[00:00]a", 0);
    library.sync();
    assert!(library.lyrics(TRACK));
    assert_eq!(quiet(&library), before);
    assert_eq!(library.count(queued), 0, "没变的邻居不重新索引");
    assert_eq!(library.count("folders_to_reask"), 0);
    let watching = library.database();
    let version = || -> i64 {
        watching
            .query_row("PRAGMA data_version", [], |row| row.get(0))
            .expect("data version")
    };
    let settled = version();
    library.sync();
    assert_eq!(version(), settled, "问完以后又什么都不写");
    drop(watching);

    library.rewrite("另外/看旁边.mp3", b"track two", 0);
    library.sync();
    library.rewrite("另外/看旁边.lrc", b"[00:00]b", 0);
    library.sync_path("另外/看旁边.lrc");
    assert!(!library.lyrics("另外/看旁边.mp3"));
    assert_eq!(library.count("folders_to_reask"), 1);
    library.sync();
    assert!(library.lyrics("另外/看旁边.mp3"));
}

/// 在程序里改名：旁边的歌词改成了同名的，或者音轨自己改到了歌词旁边，都要补上。
#[test]
fn renames_inside_the_program_are_noticed() {
    let library = album("neighbours-rename");
    library.rewrite("作品/歌词.lrc", b"[00:00]a", 0);
    library.sync();
    assert!(!library.lyrics(TRACK));
    library.rename("作品/歌词.lrc", "看旁边.lrc");
    assert_eq!(library.column("作品/看旁边.lrc", "defaults_from"), None);
    library.sync();
    assert!(library.lyrics(TRACK));

    library.rewrite("作品/看旁边二.lrc", b"[00:00]b", 0);
    library.rewrite("作品/原来.mp3", b"third track", 0);
    library.sync();
    library.rename("作品/原来.mp3", "看旁边二.mp3");
    library.sync();
    assert!(library.lyrics("作品/看旁边二.mp3"));
}

/// 不管断在哪一段，再来一次都补得上。
#[test]
fn an_interrupted_sync_still_asks_the_neighbours() {
    let library = album("neighbours-interrupted");
    let mut at = 1;
    loop {
        let track = format!("第{at}次/看旁边.mp3");
        library.rewrite(&track, format!("track {at}").as_bytes(), 0);
        library.sync();
        library.rewrite(&format!("第{at}次/看旁边.lrc"), b"[00:00]a", 0);
        let steps = std::cell::Cell::new(0);
        let locked = |work: &mut dyn FnMut() -> Result<(), String>| {
            steps.set(steps.get() + 1);
            if steps.get() == at {
                return Err("断电了".to_string());
            }
            work()
        };
        let request = SyncRequest {
            repo_id: library.fixture.repo_id.clone(),
        };
        let state = &library.fixture.runtime.repository_state;
        let result = state.sync_repository_in_steps(request, &locked, &NeverCancelled);
        assert_eq!(result.is_err(), at <= steps.get());
        library.sync();
        assert!(library.lyrics(&track), "断在第 {at} 段");
        if result.is_ok() {
            break;
        }
        at += 1;
    }
    assert!(at > 3, "分段太少，没有试到：{at}");
}

/// 在程序里移进、删掉、放回一个歌词，都要重新问旁边的音轨。
#[test]
fn moving_deleting_and_restoring_are_noticed() {
    let library = album("neighbours-trash");
    library.rewrite("别处/看旁边.lrc", b"[00:00]a", 0);
    library.sync();
    assert!(!library.lyrics(TRACK));
    let state = &library.fixture.runtime.repository_state;
    let repo_id = &library.fixture.repo_id;
    let noted = || library.count("folders_to_reask WHERE path = '作品'") == 1;

    let request = json!({
        "repoId": repo_id, "sourcePaths": ["别处/看旁边.lrc"], "parentPath": "作品",
    });
    let request = serde_json::from_value(request).expect("请求");
    let moved = state.move_entries_cancellable(request, &NeverCancelled);
    moved.expect("移动");
    assert!(noted());
    library.sync();
    assert!(!noted() && library.lyrics(TRACK));

    let request = json!({ "repoId": repo_id, "path": "作品/看旁边.lrc", "mode": "trash" });
    let request = serde_json::from_value(request).expect("请求");
    state.delete_entry(request).expect("删除");
    assert!(noted());
    let forget = "DELETE FROM metadata WHERE key = 'lyricStatus'";
    library.database().execute(forget, []).expect("删字段");
    library.sync();
    assert!(!noted() && !library.lyrics(TRACK));

    let request = json!({ "repoId": repo_id, "action": "restoreAll" });
    let request = serde_json::from_value(request).expect("请求");
    state.mutate_trash(request).expect("放回");
    // 放回以后程序自己跟着做了一次整库同步，已经补上了。
    assert!(!noted() && library.lyrics(TRACK));
}
