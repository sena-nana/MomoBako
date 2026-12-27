//! 代码项目：清单、说明、语言和提交。

use serde_json::{json, Value};

use super::build::program;
use super::Library;

#[test]
fn manifests_name_the_project() {
    let samples: &[(&str, &str, &str, &str, &str)] = &[
        ("Cargo.toml", "[package]\nname='kit'\nversion='0.3.0'\ndescription='一个小工具'\nlicense='MIT'\n", "src/main.rs", "Rust", "Cargo"),
        ("package.json", r#"{"name":"kit","version":"0.3.0","description":"一个小工具","license":"MIT"}"#, "index.js", "JavaScript", "npm"),
        ("pyproject.toml", "[project]\nname='kit'\nversion='0.3.0'\ndescription='一个小工具'\nlicense='MIT'\n", "kit.py", "Python", "pip"),
        ("composer.json", r#"{"name":"me/kit","version":"0.3.0","description":"一个小工具","license":"MIT"}"#, "a.php", "PHP", "Composer"),
        ("pubspec.yaml", "name: kit\nversion: 0.3.0\ndescription: 一个小工具\n", "lib/a.dart", "Dart", "Pub"),
        (
            "pom.xml",
            "<project><parent><artifactId>no</artifactId></parent><artifactId>kit</artifactId><version>0.3.0</version><description>一个小工具</description></project>",
            "src/A.java",
            "Java",
            "Maven",
        ),
    ];
    for (index, (manifest, text, source, language, manager)) in samples.iter().enumerate() {
        let library = Library::new(&format!("manifest{index}"));
        library.put(&format!("code/{manifest}"), text);
        library.put(&format!("code/{source}"), "int a; // 一行\n".repeat(20));
        library.put("code/LICENSE", "MIT License\n\nPermission is hereby granted, free of charge, to any person obtaining a copy");
        let (lead, fields) = library.only();
        assert_eq!(lead, format!("code/{manifest}"));
        assert_eq!(
            (&fields["libraryKind"], &fields["folderLevels"]),
            (&json!("project"), &json!(1))
        );
        assert_eq!(
            (&fields["title"], &fields["summary"]),
            (&json!("kit"), &json!("一个小工具")),
            "{manifest}"
        );
        assert_eq!(
            (&fields["language"], &fields["license"]),
            (&json!(language), &json!("MIT")),
            "{manifest}"
        );
        assert_eq!(
            (&fields["version"], &fields["packageManager"]),
            (&json!("0.3.0"), &json!(manager)),
            "{manifest}"
        );
        assert_eq!(fields["languages"][0]["name"], *language);
        assert_eq!(fields["languages"][0]["percent"], 100.0);
        assert!(fields["languages"][0]["color"]
            .as_str()
            .is_some_and(|color| color.starts_with('#')));
    }
}

/// 单仓多包：最外层说了算，里面各个包和自带的程序都不另算。
#[test]
fn nested_projects_are_one_project() {
    let library = Library::new("nested");
    library.put(
        "代码/仓库/package.json",
        r#"{"name":"mono","private":true,"workspaces":["packages/*"]}"#,
    );
    library.touch(&["代码/仓库/pnpm-lock.yaml", "代码/仓库/packages/a/README.md"]);
    for name in ["a", "b"] {
        library.put(
            &format!("代码/仓库/packages/{name}/package.json"),
            r#"{"name":"x"}"#,
        );
        library.put(
            &format!("代码/仓库/packages/{name}/index.ts"),
            "export {}\n",
        );
    }
    library.put("代码/仓库/crates/c/Cargo.toml", "[package]\nname='c'\n");
    library.put("代码/仓库/dist/Foo.exe", program("Foo", "V", "1"));
    library.touch(&["代码/仓库/dist/Foo.dll", "代码/仓库/.git/HEAD"]);
    let (lead, fields) = library.only();
    assert_eq!(
        (lead.as_str(), &fields["folderLevels"]),
        ("代码/仓库/package.json", &json!(1))
    );
    assert_eq!(
        (&fields["title"], &fields["packageManager"]),
        (&json!("mono"), &json!("pnpm"))
    );
    assert_eq!(fields["language"], "TypeScript");
}

/// 没有清单的用说明当主文件，再没有就用头一个文件；`.git` 里的宿主看不见，不能选。
#[test]
fn a_bare_repository_leads_with_its_readme() {
    let library = Library::new("bare");
    library.touch(&["r/.git/HEAD", "r/.gitignore", "r/b.txt", "r/a.txt"]);
    assert_eq!(library.sync(), json!({}), "用 git 管着的笔记不是代码项目");
    library.touch(&["r/src/main.py"]);
    assert_eq!(library.only().0, "r/a.txt");
    library.put(
        "r/README.md",
        "# 某某\n\n[![x](y)](z)\n\n这是 **一个** [很好](http://x) 的库，做这件事用的。\n\n第二段",
    );
    let (lead, fields) = library.only();
    assert_eq!(lead, "r/README.md");
    assert_eq!(
        (&fields["title"], &fields["summary"]),
        (
            &json!("某某"),
            &json!("这是 一个 很好 的库，做这件事用的。")
        )
    );
}

#[test]
fn a_summary_is_short_plain_text() {
    let library = Library::new("summary");
    library.touch(&["r/.git/HEAD", "r/a.py"]);
    library.put(
        "r/README.md",
        format!(
            "# T\n\n<p align=center><img src=a.png></p>\n\n{}",
            "字".repeat(400)
        ),
    );
    let summary = library.fields("r/README.md")["summary"]
        .as_str()
        .expect("summary")
        .to_string();
    assert!(
        summary.chars().count() <= 160 && summary.starts_with("字字"),
        "{summary}"
    );
}

/// 网站、游戏引擎工程和 Qt 翻译各有各的认法。
#[test]
fn frameworks_and_engines_are_named() {
    let library = Library::new("frameworks");
    let vue = r#"{"name":"site","dependencies":{"vue":"3"},"devDependencies":{"vite":"5"}}"#;
    library.put("p/a/package.json", vue);
    library.put("p/a/src/App.vue", "<template/>");
    library.put(
        "p/b/ProjectSettings/ProjectVersion.txt",
        "m_EditorVersion: 2022.3.1f1\n",
    );
    library.put(
        "p/b/ProjectSettings/ProjectSettings.asset",
        "  productName: Star\n  bundleVersion: 1.4\n",
    );
    library.put("p/b/Assets/Main.cs", "class A {}");
    library.put(
        "p/c/Thing.uproject",
        r#"{"FileVersion":3,"Description":"射击"}"#,
    );
    library.put("p/c/Source/a.cpp", "int a;");
    library.put(
        "p/d/Cargo.toml",
        "[package]\nname='d'\n[dependencies]\ntauri='2'\n",
    );
    library.put("p/d/src/main.rs", "fn main() {}");
    library.put(
        "p/d/i18n/zh.ts",
        format!("<?xml version=\"1.0\"?><!DOCTYPE TS>{}", " ".repeat(5000)),
    );
    library.put("p/e/App.sln", "Microsoft Visual Studio Solution File\n");
    library.put("p/e/App/App.csproj", "<Project/>");
    library.put("p/e/App/a.cs", "class A {}");
    let all = library.sync();
    let all = all.as_object().expect("fields");
    let leads: Vec<_> = all.keys().map(String::as_str).collect();
    let field = |name: &str, key: &str| all[name][key].clone();
    assert_eq!(all.len(), 5, "{leads:?}");
    assert_eq!(field("p/a/package.json", "framework"), "Vue");
    assert_eq!(field("p/c/Thing.uproject", "framework"), "Unreal Engine");
    assert_eq!(field("p/d/Cargo.toml", "framework"), "Tauri");
    assert_eq!(field("p/d/Cargo.toml", "language"), "Rust");
    assert_eq!(field("p/e/App.sln", "language"), "C#");
    let unity = all
        .values()
        .find(|fields| fields["framework"] == "Unity")
        .expect("unity");
    assert_eq!(
        (&unity["title"], &unity["libraryKind"]),
        (&json!("Star"), &json!("project"))
    );
}

/// 编过的游戏和它的源码放在一起时，游戏在前。
#[test]
fn a_game_comes_before_a_project() {
    let library = Library::new("game-first");
    library.put("g/Game.exe", program("", "", ""));
    library.touch(&["g/js/rmmz_core.js", "g/index.html", "g/README.md"]);
    library.put("g/package.json", r#"{"name":"x"}"#);
    assert_eq!(library.only().1["libraryKind"], "game");
}

/// 生成的和第三方的不算进语言，名字和大小另外交回。
#[test]
fn generated_folders_are_skipped_and_weighed() {
    let library = Library::new("skipped");
    library.put("p/Cargo.toml", "[package]\nname='x'\n");
    library.put("p/src/a.rs", "a".repeat(300));
    library.put("p/tools/b.py", "b".repeat(100));
    library.put("p/target/debug/c.rs", "c".repeat(5000));
    library.put("p/target/node_modules/e.js", "e".repeat(50));
    library.put("p/web/node_modules/d/d.js", "d".repeat(700));
    let opened = library.open("p/Cargo.toml", Some("p"));
    assert_eq!(
        opened["skipped"],
        json!({
            "names": ["target", "node_modules"],
            "bytes": 5750,
            "files": 3,
            "listedBytes": 5000,
            "listedFiles": 1,
        }),
        "node_modules 宿主不收，在生成的文件夹里面也一样"
    );
    let shares: Vec<_> = opened["languages"]
        .as_array()
        .expect("languages")
        .iter()
        .map(|one| (&one["name"], &one["percent"]))
        .collect();
    assert_eq!(
        shares,
        [
            (&json!("Rust"), &json!(75.0)),
            (&json!("Python"), &json!(25.0))
        ]
    );
    assert_eq!(
        library.fields("p/Cargo.toml")["languages"],
        opened["languages"]
    );
    assert_eq!(opened["launch"], json!([]));
}

fn commit(library: &Library) -> Value {
    library.open("r/README.md", Some("r"))["commit"].clone()
}

/// 松散的、收进包里的（带差量）、分离的、附加工作区里的都读得到。
#[test]
fn the_last_commit_is_read_without_git() {
    let library = Library::new("git");
    library.put("r/README.md", "# r\n");
    library.git("r", &["init", "-q", "-b", "main"]);
    assert_eq!(commit(&library), Value::Null, "还没有提交");
    library.git("r", &["add", "."]);
    library.git("r", &["commit", "-qm", "第一次：放进说明\n\n正文"]);
    let first =
        json!({ "message": "第一次：放进说明", "branch": "main", "at": "2023-11-14T22:13:20Z" });
    assert_eq!(commit(&library), first);

    // 说明都很像的提交收进包时会存成差量。
    let body = "同样的正文，一行又一行。\n".repeat(80);
    for index in 0..30 {
        library.git(
            "r",
            &[
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                &format!("第 {index} 次\n\n{body}{index}"),
            ],
        );
    }
    library.git("r", &["checkout", "-q", "-b", "feat/包"]);
    library.git("r", &["repack", "-qadf", "--depth=50", "--window=50"]);
    library.git("r", &["pack-refs", "--all"]);
    assert!(!library.0.join("r/.git/refs/heads/main").exists());
    let last = json!({ "message": "第 29 次", "branch": "feat/包", "at": "2023-11-14T22:13:20Z" });
    assert_eq!(commit(&library), last);
    // 每一次都读得到，差量链多深都行。
    for back in [1, 7, 15, 28] {
        library.git(
            "r",
            &["checkout", "-q", "--detach", &format!("main~{back}")],
        );
        let found = commit(&library);
        assert_eq!(found["message"], format!("第 {} 次", 29 - back));
        assert_eq!(
            found["branch"].as_str().map(str::len),
            Some(7),
            "没在分支上时写提交号"
        );
    }
    library.git("r", &["worktree", "add", "-q", "../w", "main"]);
    let opened = library.open("w/README.md", Some("w"));
    assert_eq!(
        (&opened["commit"]["branch"], &opened["commit"]["message"]),
        (&json!("main"), &json!("第 29 次"))
    );
}

#[test]
fn a_damaged_repository_only_loses_the_commit() {
    let library = Library::new("git-broken");
    library.put("r/README.md", "# r\n");
    for head in [
        "ref: refs/heads/../../../x",
        "垃圾",
        "",
        "ref: refs/heads/main",
        &"a".repeat(40),
    ] {
        library.put("r/.git/HEAD", head);
        assert_eq!(commit(&library), Value::Null, "{head}");
    }
    library.put(&format!("r/.git/objects/aa/{}", "a".repeat(38)), "not zlib");
    library.put(
        "r/.git/objects/pack/pack-x.idx",
        [0xFF, b't', b'O', b'c', 0, 0, 0, 2],
    );
    library.put("r/.git/objects/pack/pack-x.pack", "PACK");
    assert_eq!(commit(&library), Value::Null);
}

/// 没有版本库的素材文件夹里留着一个 package.json，不能整个藏起来。
#[test]
fn pictures_beside_a_manifest_are_not_a_project() {
    let library = Library::new("material");
    library.put("素材/夏天/package.json", "{\"dependencies\":{}}");
    let pictures = (0..20).map(|at| format!("素材/夏天/{at}.png"));
    let pictures = pictures.collect::<Vec<_>>();
    library.touch(&pictures.iter().map(String::as_str).collect::<Vec<_>>());
    library.touch(&["素材/夏天/node_modules/a/index.js"]);
    let found = library.sync();
    assert_eq!(found, json!({}));
}

/// `.git` 写着网络共享时不能跟过去。
#[test]
fn a_repository_never_leads_to_a_network_share() {
    use crate::project::git::beside;
    let base = std::path::Path::new("库/项目");
    for share in ["\\\\host\\share", "//host/share", "\\/host", ""] {
        assert!(beside(base, share).is_none(), "{share}");
    }
    assert_eq!(
        beside(base, "../.git/modules/x"),
        Some(base.join("../.git/modules/x"))
    );
}

/// 游戏引擎的项目素材比脚本多得多，照样是项目。
#[test]
fn a_game_engine_project_may_be_mostly_pictures() {
    let library = Library::new("engine");
    library.put(
        "小游戏/project.godot",
        "[application]\nconfig/name=\"灯塔\"\n",
    );
    library.touch(&["小游戏/main.gd"]);
    for at in 0..30 {
        library.put(&format!("小游戏/art/{at}.png"), "");
    }
    let (_, fields) = library.only();
    assert_eq!(fields["title"], "灯塔", "{fields}");
}

/// 旁边的文件没有权限读：和没有它一样，别的照样填，不用每次同步都再问。
#[cfg(unix)]
#[test]
fn a_side_file_that_may_not_be_read_counts_as_missing() {
    use std::os::unix::fs::PermissionsExt;
    let library = Library::new("denied-readme");
    library.put("code/Cargo.toml", "[package]\nname='kit'\n");
    library.put("code/src/main.rs", "fn main() {}\n");
    let readme = library.put("code/README.md", "# 说明\n\n一个小工具\n");
    std::fs::set_permissions(&readme, std::fs::Permissions::from_mode(0)).expect("权限");
    if std::fs::read(&readme).is_ok() {
        eprintln!("skipped: this user can read everything");
        return;
    }
    let answer = library.answer(&[("code/Cargo.toml", json!({}), None)]);
    let fields = &answer["defaultsByPath"]["code/Cargo.toml"];
    assert_eq!(
        (&fields["title"], &fields["folderLevels"]),
        (&json!("kit"), &json!(1))
    );
    assert_eq!(answer["unreadPaths"], json!([]));
}

/// 旁边的断开了：读出的先填上，下次同步再读一遍。绕着自己转的链接打不开，也不是没有权限。
#[cfg(unix)]
#[test]
fn a_side_file_that_broke_off_is_read_again_later() {
    let library = Library::new("lost-side");
    library.put("code/src/main.rs", "fn main() {}\n");
    let manifest = library.put("code/Cargo.toml", "[package]\nname='kit'\n");
    let around = manifest.with_file_name("ProjectSettings");
    std::os::unix::fs::symlink(&around, &around).expect("链接");
    let answer = library.answer(&[("code/Cargo.toml", json!({}), None)]);
    assert_eq!(answer["defaultsByPath"]["code/Cargo.toml"]["title"], "kit");
    assert_eq!(answer["unreadPaths"], json!(["code/Cargo.toml"]));
}
