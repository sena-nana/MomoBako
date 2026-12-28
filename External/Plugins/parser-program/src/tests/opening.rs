//! 打开一件时交回的内容。

use serde_json::{json, Value};

use super::build::{png, program};
use super::Library;
use crate::folder::look::Look;
use crate::save::{place, Homes};

/// 一个 RPG Maker 游戏，旁边有封面、截图、说明、特典和卸载程序。
fn game(library: &Library) {
    library.put("g/Game.exe", program("", "", ""));
    library.put("g/Config.exe", program("", "", ""));
    library.touch(&[
        "g/js/rmmz_core.js",
        "g/index.html",
        "g/img/pictures/actor.png",
        "g/unins000.exe",
        "g/UnityCrashHandler64.exe",
        "g/vcredist_x64.exe",
        "g/説明書.pdf",
        "g/更新日志.txt",
        "g/原声带/1.mp3",
        "g/原声带/cd2/2.mp3",
        "g/汉化补丁.zip",
        "g/save/file1.rmmzsave",
    ]);
    library.put("g/readme.txt", "说明");
    for name in [
        "g/cover.jpg",
        "g/截图/1.png",
        "g/截图/2.png",
        "g/screenshot_3.png",
    ] {
        library.put(name, png(4, [1, 2, 3, 255]));
    }
}

#[test]
fn a_game_answers_with_everything_beside_it() {
    let library = Library::new("open-game");
    game(&library);
    let opened = library.open("g/Game.exe", Some("g"));
    assert_eq!(
        library.inners(&opened["pictures"]),
        ["g/截图/1.png", "g/截图/2.png", "g/screenshot_3.png"]
    );
    assert_eq!(library.inner(&opened["cover"]), "g/cover.jpg");
    assert_eq!(library.inner(&opened["readme"]["path"]), "g/readme.txt");
    assert_eq!(opened["readme"]["format"], "text");
    let documents = library.inners(&opened["documents"]);
    assert_eq!(
        documents,
        [
            "g/説明書.pdf",
            "g/更新日志.txt",
            "g/原声带",
            "g/汉化补丁.zip"
        ]
    );
    assert_eq!(opened["documents"][2]["count"], 2);
    let launch = library.inners(&opened["launch"]);
    assert_eq!(launch[0], "g/Game.exe");
    assert!(
        launch.iter().all(|name| !["unins", "Crash", "vcredist"]
            .iter()
            .any(|word| name.contains(word))),
        "{launch:?}"
    );
    assert_eq!(library.inner(&opened["save"]["path"]), "g/save");
    assert_eq!(opened["requirement"], "Windows 7 或更高");
    assert_eq!(
        (&opened["languages"], &opened["commit"]),
        (&json!([]), &Value::Null)
    );
}

/// 说明里引用的本地图算图片；网上的、走出文件夹的不算。
#[test]
fn a_project_shows_the_pictures_its_readme_uses() {
    let library = Library::new("open-project");
    library.put("p/Cargo.toml", "[package]\nname='x'\n");
    let page = "# x\n![a](./assets/a.png)\n<img src=\"docs/b.png\" width=10>\n![c](https://example.com/c.png)\n![d](../outside.png)\n![e](missing.png)";
    library.put("p/README.md", page);
    library.touch(&[
        "p/assets/a.png",
        "p/assets/other.png",
        "p/docs/b.png",
        "p/docs/guide.md",
        "p/LICENSE",
        "p/CHANGELOG.md",
        "outside.png",
    ]);
    let opened = library.open("p/Cargo.toml", Some("p"));
    assert_eq!(
        library.inners(&opened["pictures"]),
        ["p/assets/a.png", "p/docs/b.png"]
    );
    assert_eq!(
        library.inners(&opened["documents"]),
        ["p/CHANGELOG.md", "p/LICENSE", "p/docs"]
    );
    assert_eq!(opened["readme"]["format"], "markdown");
    assert_eq!(
        (&opened["launch"], &opened["cover"]),
        (&json!([]), &Value::Null)
    );
}

#[test]
fn lists_have_an_end() {
    let library = Library::new("open-many");
    game(&library);
    for index in 0..40 {
        library.put(&format!("g/screenshots/{index}.png"), "x");
        library.put(&format!("g/手册{index}.pdf"), "x");
        library.put(&format!("g/tool{index}.exe"), "x");
    }
    let opened = library.open("g/Game.exe", Some("g"));
    let count = |key: &str| opened[key].as_array().map(Vec::len);
    assert_eq!(
        (count("pictures"), count("documents")),
        (Some(24), Some(12))
    );
    assert!(count("launch").is_some_and(|count| count <= 12));
}

/// 存档在用户的文件夹里的，只有真有才说；名字从游戏里读来，不能让它指到别处。
#[test]
fn saves_outside_the_game_must_exist() {
    let library = Library::new("save");
    library.put("g/Star.exe", program("", "", ""));
    library.touch(&["g/Star_Data/globalgamemanagers"]);
    library.put("g/Star_Data/app.info", "公司\n星星");
    let homes = Homes {
        low: Some(library.0.join("LocalLow")),
        ..Homes::default()
    };
    let find = || {
        let look = Look::new(&library.0.join("g"));
        let found = crate::folder::classify(&look).expect("game");
        place(&look, &found, &homes)
    };
    assert_eq!(find(), None);
    library.touch(&["LocalLow/公司/星星/save.dat"]);
    let found = find().expect("save");
    assert_eq!(library.inner(&found["path"]), "LocalLow/公司/星星");
    assert_eq!(found["label"], "LocalLow/公司/星星");
    library.put("g/Star_Data/app.info", "..\n..");
    assert_eq!(find(), None);
}

/// 用户自己把认不出的文件夹说成一件时，照样能打开。
#[test]
fn a_folder_made_whole_by_hand_opens() {
    let library = Library::new("by-hand");
    library.put("x/sub/run.exe", program("Run", "V", "1.0"));
    library.touch(&["x/a.txt"]);
    let opened = library.open("x/sub/run.exe", Some("x"));
    assert_eq!(library.inners(&opened["launch"])[0], "x/sub/run.exe");
}

#[test]
fn a_missing_folder_or_file_is_an_error() {
    let library = Library::new("missing");
    assert!(library
        .call("work.open", "x/a.exe", Some("x"), json!({}))
        .is_err());
    assert!(library.call("work.open", "a.exe", None, json!({})).is_err());
    assert!(library
        .call("work.other", "a.exe", None, json!({}))
        .is_err());
}
