//! 文件夹里增减了文件以后只重新问声明了 `metadataDefaults.sameFolder` 的插件，用真的子进程。

use super::*;
use crate::services::repository::PluginEnabledRequest;

const TRACK: &str = "作品/看旁边.mp3";
const OTHER: &str = "作品/别的.txt";
const LYRICS: &str = "作品/看旁边.lrc";

/// 看旁边的插件和它的方法，另一个只看文件自己的是 [`PLUGIN_ID`]。
const BESIDE: &str = "metadata.defaults.beside";
const BESIDE_ID: &str = "user.beside";

/// 装着只看自己的插件的资源库，已经同步过。
fn album(label: &str) -> Library {
    let library = library(label, TRACK, b"track");
    library.rewrite(OTHER, b"other", 0);
    library.sync();
    fs::write(library.folder.join(".momo/asked"), "").expect("记录");
    library
}

impl Library {
    /// 装上看旁边的插件。
    fn install_beside(&self, version: &str, defaults: Value) {
        let mut plugin = defaults_plugin(BESIDE_ID, defaults);
        plugin["version"] = json!(version);
        self.fixture.install(&plugin);
    }

    /// 从上次到现在哪个方法被问过哪些文件，已经在库里的才算。
    fn asked(&self) -> Vec<(String, String)> {
        let log = self.folder.join(".momo/asked");
        let text = fs::read_to_string(&log).expect("记录");
        fs::write(log, "").expect("清空");
        let lines = text.lines().filter_map(|line| line.split_once(' '));
        let mut asked = lines
            .filter(|(_, path)| [TRACK, OTHER].contains(path))
            .map(|(method, path)| (method.to_string(), path.to_string()))
            .collect::<Vec<_>>();
        asked.sort();
        asked
    }

    fn lyrics_from(&self, plugin_id: &str) -> bool {
        let fields = self.fields(TRACK);
        fields.get("lyricStatus") == Some(&(json!("local"), Some(plugin_id.to_string())))
    }

    fn enable_beside(&self, enabled: bool) {
        let state = &self.fixture.runtime.repository_state;
        let request = PluginEnabledRequest {
            plugin_id: BESIDE_ID.to_string(),
            enabled,
        };
        state.set_plugin_enabled(request).expect("启停");
        self.fixture.host.reload().expect("重新加载");
    }
}

fn both_files(method: &str) -> Vec<(String, String)> {
    [OTHER, TRACK]
        .map(|path| (method.to_string(), path.to_string()))
        .to_vec()
}

fn beside() -> Value {
    json!({ "action": BESIDE, "sameFolder": true })
}

fn alone() -> Value {
    json!({ "action": BESIDE })
}

/// 没有一个插件看旁边时不重新问，记号直接划掉；明写 `false` 也一样。
#[test]
fn nobody_is_asked_when_no_plugin_looks_beside() {
    let library = album("same-folder-nobody");
    library.install_beside("0.1.0", json!({ "action": BESIDE, "sameFolder": false }));
    library.sync();
    assert_eq!(library.asked(), both_files(BESIDE), "新装的要问一遍");
    library.rewrite(LYRICS, b"[00:00]a", 0);
    library.sync();
    assert_eq!(library.asked(), []);
    assert_eq!(library.count("folders_to_reask"), 0);
    assert!(!library.lyrics(TRACK));
}

/// 只重新问声明了的。它没答上来时记号照样划掉，下次只补问它；没断在半路的不用整个文件夹重来。
#[test]
fn only_the_declaring_plugin_is_asked_and_retried() {
    let library = album("same-folder-only");
    library.install_beside("0.1.0", beside());
    library.sync();
    assert_eq!(library.asked(), both_files(BESIDE));

    let refuse = library.folder.join(".momo").join(BESIDE);
    fs::write(&refuse, "").expect("让它答不上来");
    library.rewrite(LYRICS, b"[00:00]a", 0);
    library.sync();
    assert!(library.asked().iter().all(|(method, _)| method == BESIDE));
    assert_eq!(library.count("folders_to_reask"), 0);
    assert!(!library.lyrics(TRACK));

    fs::remove_file(refuse).expect("好了");
    library.sync();
    assert_eq!(library.asked(), both_files(BESIDE));
    assert!(library.lyrics_from(BESIDE_ID));
    library.sync();
    assert_eq!(library.asked(), []);
}

/// 停用期间旁边增减过的，启用以后补问；中间隔着几次同步、别的插件都没有要问的也不漏。
#[test]
fn a_plugin_switched_off_meanwhile_is_asked_later() {
    let library = album("same-folder-off");
    library.install_beside("0.1.0", beside());
    library.sync();
    library.enable_beside(false);
    library.rewrite(LYRICS, b"[00:00]a", 0);
    library.asked();
    library.sync();
    library.sync();
    assert_eq!(library.asked(), []);
    assert_eq!(library.count("folders_to_reask"), 0);
    library.enable_beside(true);
    library.sync();
    assert_eq!(library.asked(), both_files(BESIDE));
}

/// 清单从不声明改成声明，版本没变也拿旧素材补问；升级照旧补问。都只问它自己。
#[test]
fn a_new_declaration_or_version_asks_about_the_old_files() {
    let library = album("same-folder-changed");
    library.install_beside("0.1.0", alone());
    library.sync();
    library.rewrite(LYRICS, b"[00:00]a", 0);
    library.sync();
    library.asked();
    for (version, defaults) in [("0.1.0", beside()), ("0.2.0", beside())] {
        // 升级就是删掉旧的再装新的。
        let state = &library.fixture.runtime.repository_state;
        let deleted = state.delete_plugin(BESIDE_ID.to_string());
        deleted.expect("删掉旧的");
        library.install_beside(version, defaults);
        library.sync();
        assert_eq!(library.asked(), both_files(BESIDE), "{version}");
        library.sync();
        assert_eq!(library.asked(), []);
    }
}

/// 移进来、移走、删掉和放回都只重新问它。
#[test]
fn every_coming_and_going_asks_only_the_declaring_plugin() {
    let library = album("same-folder-moves");
    library.install_beside("0.1.0", beside());
    library.rewrite("别处/看旁边.lrc", b"[00:00]a", 0);
    library.sync();
    library.asked();
    let state = &library.fixture.runtime.repository_state;
    let repo_id = &library.fixture.repo_id;
    let relocate = |from: &str, to: &str| {
        let request = json!({ "repoId": repo_id, "sourcePaths": [from], "parentPath": to });
        let request = serde_json::from_value(request).expect("请求");
        let moved = state.move_entries_cancellable(request, &NeverCancelled);
        moved.expect("移动");
        library.sync();
        assert_eq!(library.asked(), both_files(BESIDE), "{from}");
    };
    relocate("别处/看旁边.lrc", "作品");
    assert!(library.lyrics_from(BESIDE_ID));
    relocate(LYRICS, "别处");
    relocate("别处/看旁边.lrc", "作品");

    let request = json!({ "repoId": repo_id, "path": LYRICS, "mode": "trash" });
    let request = serde_json::from_value(request).expect("请求");
    state.delete_entry(request).expect("删除");
    library.sync();
    assert_eq!(library.asked(), both_files(BESIDE));
    // 拿走歌词不撤掉已经填上的：默认值只补缺的，不覆盖。
    assert!(library.lyrics_from(BESIDE_ID));

    let request = json!({ "repoId": repo_id, "action": "restoreAll" });
    let request = serde_json::from_value(request).expect("请求");
    state.mutate_trash(request).expect("放回");
    library.sync();
    assert_eq!(library.asked(), both_files(BESIDE));
}
