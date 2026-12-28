//! 作品文件夹的写法、不该认的和每次同步再来一遍的情形。

use std::fs;

use super::*;

/// 不在本地的一批，交回各路径的字段。
fn batch(entries: Value) -> Value {
    let answer = defaults_batch(json!({ "entries": entries })).expect("一批");
    answer["defaultsByPath"].clone()
}

fn file(path: &str) -> Value {
    let extension = path.rsplit_once('.').map_or("", |(_, extension)| extension);
    json!({ "path": path, "extension": extension, "kind": "file" })
}

/// 常见的文件夹写法：标题、社团、声优。
#[test]
fn folder_names() {
    for (folder, title, circle, voices) in [
        ("RJ01234567", "RJ01234567", "", ""),
        ("RJ01234567 雨夜书店", "雨夜书店", "", ""),
        ("rj01234567_雨夜书店", "雨夜书店", "", ""),
        ("雨夜书店 (RJ01234567)", "雨夜书店", "", ""),
        (
            "[RJ01234567][檐角工房] 雨夜书店",
            "雨夜书店",
            "檐角工房",
            "",
        ),
        (
            "[檐角工房] 雨夜书店 (CV.林屿、沈禾) [RJ01234567]",
            "雨夜书店",
            "檐角工房",
            "林屿|沈禾",
        ),
        (
            "[261003][檐角工房][ASMR] 雨夜书店 【RJ01234567】",
            "雨夜书店",
            "檐角工房",
            "",
        ),
        (
            "[檐角工房][RJ01234567][雨夜书店]",
            "雨夜书店",
            "檐角工房",
            "",
        ),
        (
            "RJ01234567 【バイノーラル】雨夜书店（CV：林屿＆沈禾）",
            "【バイノーラル】雨夜书店",
            "",
            "林屿|沈禾",
        ),
        (
            "[ASMR][中文字幕] RJ01234567 雨夜书店[特典]",
            "雨夜书店[特典]",
            "",
            "",
        ),
        (
            "(同人音声)[261003][檐角工房] 雨夜书店 [RJ01234567]",
            "雨夜书店",
            "檐角工房",
            "",
        ),
        ("[檐角工房] RJ01234567", "RJ01234567", "檐角工房", ""),
        (
            "[简中][檐角工房] 雨夜书店 [RJ01234567]",
            "雨夜书店",
            "檐角工房",
            "",
        ),
        ("RJ01234567 [MP3+WAV] 雨夜书店", "雨夜书店", "", ""),
        ("[RJ01234567 雨夜书店]", "雨夜书店", "", ""),
        ("RJ01234567 (雨夜)书店", "(雨夜)书店", "", ""),
        (
            "雨夜书店 (CV.林屿(特别出演)) [RJ01234567]",
            "雨夜书店",
            "",
            "林屿(特别出演)",
        ),
        ("RJ01234567 [未闭合 雨夜", "[未闭合 雨夜", "", ""),
        ("RJ01234567 CVnew (cv)", "CVnew (cv)", "", ""),
    ] {
        let path = format!("音声/{folder}/mp3/01 推门.mp3");
        let found = &batch(json!([file(&path)]))[&path];
        let list = |key: &str| {
            let names = found[key].as_array().into_iter().flatten();
            names
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("|")
        };
        assert_eq!(found["workTitle"], title, "{folder}");
        assert_eq!(found["circle"].as_str().unwrap_or(""), circle, "{folder}");
        assert_eq!(list("voiceActors"), voices, "{folder}");
        assert_eq!(found["workId"], "RJ01234567", "{folder}");
        assert_eq!(found["workRoot"], format!("音声/{folder}"));
        assert_eq!(found["trackTitle"], "01 推门");
        assert_eq!(found["libraryKind"], "asmr");
    }
}

/// 编号写在文件自己身上时，只认能放的；位数不对和别的扩展名都不认。
#[test]
fn single_files() {
    let found = batch(json!([
        file("RJ01234567 雨夜书店.mp3"),
        file("RJ01234567 雨夜书店.jpg"),
        file("RJ01234567.zip"),
        file("RJ0123456789/01.mp3"),
        file("RJ12345/01.mp3"),
        file("ABRJ123456/01.mp3"),
        file("雨夜书店/01.mp3"),
    ]));
    assert_eq!(found.as_object().expect("字段").len(), 1);
    assert_eq!(found["RJ01234567 雨夜书店.mp3"]["workTitle"], "雨夜书店");
}

/// 看作品文件夹里有什么：有歌词的音轨才标歌词，封面和说明书跟着作品走，游戏和画集不认。
#[test]
fn looks_inside_the_work() {
    let root = std::env::temp_dir().join(format!("momobako-asmr-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let put = |path: &str| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().expect("文件夹")).expect("建文件夹");
        fs::write(path, b"").expect("放文件");
    };
    let work = [
        "RJ111111 书店/mp3/01.mp3",
        "RJ111111 书店/mp3/01.lrc",
        "RJ111111 书店/mp3/02.mp3",
        "RJ111111 书店/mp3/02.mp3.vtt",
        "RJ111111 书店/mp3/03.mp3",
        "RJ111111 书店/cover.jpg",
    ];
    let others = [
        "RJ222222 游戏/Game.exe",
        "RJ222222 游戏/bgm/01.ogg",
        "RJ222222 游戏/img/a.png",
        "RJ333333 画集/001.jpg",
    ];
    work.iter().chain(&others).for_each(|path| put(path));
    let local = |path: &str, metadata: Value| {
        let mut entry = file(path);
        entry["absolutePath"] = json!(root.join(path));
        entry["metadata"] = metadata;
        entry
    };
    let all: Vec<_> = work.iter().chain(&others).collect();
    let found = batch(json!(all
        .iter()
        .map(|path| local(path, Value::Null))
        .collect::<Vec<_>>()));
    let found = found.as_object().expect("字段");
    let mut paths: Vec<_> = found.keys().map(String::as_str).collect();
    paths.sort_unstable();
    let mut wanted = work.to_vec();
    wanted.sort_unstable();
    assert_eq!(paths, wanted);
    let lyrics: Vec<_> = work
        .iter()
        .filter(|path| found[**path].get("lyricStatus").is_some())
        .collect();
    assert_eq!(lyrics, [&work[0], &work[2]]);
    assert_eq!(found[work[1]]["asmrEntryKind"], "lyric");
    assert_eq!(found[work[5]]["asmrEntryKind"], "companion");

    // 再同步一次：认过的不再填，后放进来的歌词补上。
    let parsed = json!({ "workId": "RJ111111", "circle": null });
    let again = batch(json!([
        local(work[0], parsed.clone()),
        local(work[4], parsed),
        local(
            work[2],
            json!({ "workId": "RJ111111", "lyricStatus": null })
        ),
    ]));
    let missing = json!({ "asmrEntryKind": "audio", "lyricStatus": "local" });
    assert_eq!(again, json!({ work[0]: missing }));
    let _ = fs::remove_dir_all(root);
}
