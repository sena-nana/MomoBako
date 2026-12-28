//! 各引擎的游戏文件夹。

use serde_json::json;

use super::build::{program, Program};
use super::Library;

fn exe() -> Vec<u8> {
    program("", "", "")
}

#[test]
fn a_unity_game_is_one_thing() {
    let library = Library::new("unity");
    library.put("游戏/某某 v1.2/Star.exe", exe());
    library.put("游戏/某某 v1.2/Star_Data/app.info", "小工作室\n星星物语");
    library.touch(&[
        "游戏/某某 v1.2/UnityCrashHandler64.exe",
        "游戏/某某 v1.2/UnityPlayer.dll",
        "游戏/某某 v1.2/Star_Data/globalgamemanagers",
        "游戏/某某 v1.2/Star_Data/Managed/Assembly-CSharp.dll",
        "游戏/某某 v1.2/Star_Data/StreamingAssets/a.png",
    ]);
    let (lead, fields) = library.only();
    assert_eq!(lead, "游戏/某某 v1.2/Star.exe");
    assert_eq!(
        fields,
        json!({
            "libraryKind": "game", "folderLevels": 1, "title": "星星物语", "developer": "小工作室", "version": "1.2",
            "platform": "Windows", "architecture": "64 位", "engine": "Unity", "requirement": "Windows 7 或更高",
            "releaseDate": "2024-01-02",
        })
    );
    let opened = library.open(&lead, Some("游戏/某某 v1.2"));
    assert_eq!(
        library.inners(&opened["launch"]),
        ["游戏/某某 v1.2/Star.exe"]
    );
    assert_eq!(opened["pictures"], json!([]), "游戏自己的素材不是截图");
}

#[test]
fn every_engine_is_told_by_its_own_files() {
    let samples: &[(&str, &str, &[&str])] = &[
        (
            "Unreal Engine",
            "Shoot.exe",
            &[
                "Engine/Binaries/ThirdParty/x.dll",
                "Shoot/Content/Paks/Shoot.pak",
                "Shoot/Binaries/Win64/Shoot-Win64-Shipping.exe",
            ],
        ),
        (
            "RPG Maker 2000/2003",
            "RPG_RT.exe",
            &["RPG_RT.ldb", "RPG_RT.lmt", "Map0001.lmu"],
        ),
        ("RPG Maker XP", "Game.exe", &["Game.rgssad", "Game.ini"]),
        ("RPG Maker VX", "Game.exe", &["Game.rgss2a"]),
        ("RPG Maker VX Ace", "Game.exe", &["Game.rgss3a"]),
        (
            "RPG Maker MV",
            "Game.exe",
            &[
                "www/js/rpg_core.js",
                "www/index.html",
                "nw.dll",
                "package.json",
            ],
        ),
        (
            "RPG Maker MZ",
            "Game.exe",
            &[
                "js/rmmz_core.js",
                "index.html",
                "package.json",
                "data/System.json",
            ],
        ),
        (
            "Ren'Py",
            "Love.exe",
            &[
                "renpy/common/x.rpyc",
                "game/script.rpyc",
                "lib/x.dll",
                "Love.py",
                "Love.sh",
            ],
        ),
        ("KiriKiri", "tale.exe", &["data.xp3", "plugin/x.dll"]),
        (
            "TyranoBuilder",
            "tale.exe",
            &[
                "resources/app/index.html",
                "resources/app/tyrano/plugins/kag/kag.js",
                "resources/app/data/scenario/first.ks",
            ],
        ),
        (
            "GameMaker",
            "gm.exe",
            &["data.win", "options.ini", "audiogroup1.dat"],
        ),
        ("NScripter", "nscr.exe", &["nscript.dat", "arc.nsa"]),
        (
            "SiglusEngine",
            "SiglusEngine.exe",
            &["Scene.pck", "Gameexe.dat"],
        ),
        (
            "BGI",
            "BGI.exe",
            &["data01000.arc", "data02000.arc", "sysgrp.arc"],
        ),
        ("WOLF RPG Editor", "Game.exe", &["Data.wolf", "Config.exe"]),
        ("CatSystem2", "cs2.exe", &["scene.int", "config.int"]),
    ];
    for (index, (engine, main, files)) in samples.iter().enumerate() {
        let library = Library::new(&format!("engine{index}"));
        library.put(&format!("g/作品/{main}"), exe());
        for file in *files {
            library.put(&format!("g/作品/{file}"), "{}");
        }
        library.touch(&["g/作品/uninstall.exe", "g/别的.txt"]);
        let (lead, fields) = library.only();
        assert_eq!(lead, format!("g/作品/{main}"), "{engine}");
        assert_eq!(
            (&fields["engine"], &fields["title"]),
            (&json!(engine), &json!("作品")),
            "{engine}"
        );
        assert_eq!(
            (&fields["libraryKind"], &fields["platform"]),
            (&json!("game"), &json!("Windows"))
        );
    }
}

#[test]
fn godot_data_may_lie_beside_or_inside_the_program() {
    let library = Library::new("godot");
    library.put("a/g.exe", exe());
    library.put("a/g.pck", b"GDPC\x02\0\0\0");
    assert_eq!(library.only().1["engine"], "Godot");
    let library = Library::new("godot-inside");
    let packed = Program {
        overlay: b"....GDPC".to_vec(),
        ..Program::default()
    };
    library.put("a/g.exe", packed.build());
    assert_eq!(library.only().1["engine"], "Godot");
}

/// 引擎自己的配置里写着标题、语言和版本，比文件夹名准。
#[test]
fn titles_come_from_the_engines_own_settings() {
    let library = Library::new("settings");
    library.put("mz/Game.exe", program("RPG Maker MZ", "KADOKAWA", "9.9"));
    library.touch(&["mz/js/rmmz_core.js"]);
    library.put("mz/index.html", "");
    library.put(
        "mz/package.json",
        r#"{"name":"rmmz-game","window":{"title":"","icon":"icon/icon.png"}}"#,
    );
    library.put(
        "mz/data/System.json",
        r#"{"gameTitle":"勇者の旅","locale":"ja_JP"}"#,
    );
    let fields = library.fields("mz/Game.exe");
    assert_eq!(
        (&fields["title"], &fields["language"]),
        (&json!("勇者の旅"), &json!("日文"))
    );
    assert_eq!(
        (&fields["version"], &fields["developer"]),
        (&json!(null), &json!(null)),
        "程序是引擎的，不是游戏的"
    );

    library.put("vx [汉化] v1.05/Game.exe", exe());
    library.touch(&["vx [汉化] v1.05/Game.rgss3a"]);
    let (title, _, _) =
        encoding_rs::GBK.encode("[Game]\r\nLibrary=RGSS301.dll\r\nTitle=勇者的故事\r\n");
    library.put("vx [汉化] v1.05/Game.ini", title);
    let fields = library.fields("vx [汉化] v1.05/Game.exe");
    assert_eq!(fields["title"], "勇者的故事");
    assert_eq!(
        (&fields["language"], &fields["version"]),
        (&json!("中文"), &json!("1.05"))
    );

    library.put("rp/Love.exe", exe());
    library.touch(&["rp/renpy/x.rpyc"]);
    library.put(
        "rp/game/options.rpy",
        "define config.name = _(\"花の名前\")\ndefine config.version = \"2.1\"\n",
    );
    let fields = library.fields("rp/Love.exe");
    assert_eq!(
        (&fields["title"], &fields["version"]),
        (&json!("花の名前"), &json!("2.1"))
    );

    library.put("ns/nscr.exe", exe());
    let (script, _, _) =
        encoding_rs::SHIFT_JIS.encode("*define\r\ncaption \"ひぐらしの声\"\r\ngame\r\n");
    library.put(
        "ns/nscript.dat",
        script.iter().map(|byte| byte ^ 0x84).collect::<Vec<_>>(),
    );
    assert_eq!(library.fields("ns/nscr.exe")["title"], "ひぐらしの声");

    library.put("gog/play.exe", exe());
    library.put(
        "gog/goggame-123.info",
        r#"{"gameId":"123","name":"Old Classic"}"#,
    );
    assert_eq!(library.fields("gog/play.exe")["title"], "Old Classic");
}

/// Electron 套着的：目录在 `app.asar` 里。看不出是游戏的归软件。
#[test]
fn electron_wrappers_are_looked_into() {
    fn asar(table: &str, content: &str) -> Vec<u8> {
        let len = table.len() as u32;
        let size = len.next_multiple_of(4) + 8;
        let mut bytes: Vec<u8> = [4, size, size - 4, len]
            .iter()
            .flat_map(|number| number.to_le_bytes())
            .collect();
        bytes.extend(table.bytes());
        bytes.resize(8 + size as usize, 0);
        bytes.extend(content.bytes());
        bytes
    }
    let package = r#"{"productName":"迷宫"}"#;
    let table = |inner: &str| {
        format!(
            r#"{{"files":{{"package.json":{{"size":{},"offset":"0"}},{inner}}}}}"#,
            package.len()
        )
    };
    let library = Library::new("electron");
    library.put("game/Maze.exe", exe());
    let game = r#""node_modules":{"files":{"greenworks":{"files":{}}}}"#;
    library.put("game/resources/app.asar", asar(&table(game), package));
    library.put("tool/Maze.exe", program("Maze", "V", "1.0"));
    library.touch(&["tool/ffmpeg.dll"]);
    library.put(
        "tool/resources/app.asar",
        asar(&table(r#""a.js":{"size":1,"offset":"0"}"#), package),
    );
    let fields = library.fields("game/Maze.exe");
    assert_eq!(
        (&fields["libraryKind"], &fields["engine"], &fields["title"]),
        (&json!("game"), &json!("Electron"), &json!("迷宫"))
    );
    assert_eq!(library.fields("tool/Maze.exe")["libraryKind"], "software");
}

/// 引擎认不出，但带着商店的文件；主程序不在最外面。
#[test]
fn store_files_mark_a_game() {
    let library = Library::new("steam");
    library.touch(&["g/steam_appid.txt", "g/data/a.pak"]);
    library.put("g/bin/x64/thing.exe", program("Thing", "Studio", "1.0"));
    library.touch(&["g/bin/x64/steam_api64.dll"]);
    let (lead, fields) = library.only();
    assert_eq!(
        (lead.as_str(), &fields["folderLevels"]),
        ("g/bin/x64/thing.exe", &json!(3))
    );
    assert_eq!(
        (&fields["libraryKind"], &fields["engine"]),
        (&json!("game"), &json!(null))
    );
}

/// 没有程序的网页游戏用网页当主文件。
#[test]
fn a_game_without_a_program_leads_with_its_page() {
    let library = Library::new("web");
    library.touch(&["g/index.html", "g/js/rmmz_core.js", "g/img/a.png"]);
    let (lead, fields) = library.only();
    assert_eq!(
        (lead.as_str(), &fields["platform"]),
        ("g/index.html", &json!("网页"))
    );
}

/// 两个完整的游戏摊在一起，说不清是哪一个，不算一件。
#[test]
fn two_games_poured_together_are_not_one() {
    let library = Library::new("two");
    for name in ["A", "B"] {
        library.put(&format!("g/{name}.exe"), program(name, name, "1.0"));
        library.touch(&[&format!("g/{name}_Data/globalgamemanagers")]);
    }
    let all = library.sync();
    assert!(all
        .as_object()
        .expect("fields")
        .values()
        .all(|fields| fields["folderLevels"].is_null()));
}

#[test]
fn a_mac_bundle_is_one_thing() {
    let library = Library::new("bundle");
    let info = r#"<?xml version="1.0"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
      <plist version="1.0"><dict><key>CFBundleName</key><string>画板</string><key>CFBundleExecutable</key><string>paint</string>
      <key>CFBundleShortVersionString</key><string>3.2</string><key>LSMinimumSystemVersion</key><string>11.0</string></dict></plist>"#;
    library.put("mac/Paint.app/Contents/Info.plist", info);
    library.put(
        "mac/Paint.app/Contents/MacOS/paint",
        [0xCF, 0xFA, 0xED, 0xFE, 0x0C, 0, 0, 1],
    );
    library.touch(&["mac/Paint.app/Contents/Resources/a.png"]);
    let (lead, fields) = library.only();
    assert_eq!(lead, "mac/Paint.app/Contents/MacOS/paint");
    assert_eq!(
        fields,
        json!({
            "libraryKind": "software", "folderLevels": 3, "title": "画板", "version": "3.2", "platform": "macOS",
            "architecture": "ARM64", "installerType": "便携版", "requirement": "macOS 11.0 或更高",
        })
    );
}
