//! 便携软件的文件夹：认得出一件的，不把放东西的地方当成一件，主文件不乱换。

use serde_json::{json, Value};

use super::build::{program, Program};
use super::Library;

/// 主程序加自己的库；同一家的更新程序和卸载程序不碍事。
fn portable(library: &Library, folder: &str) {
    library.put(&format!("{folder}/Foo.exe"), program("Foo", "V", "2.0"));
    library.put(
        &format!("{folder}/updater.exe"),
        program("Foo Updater", "V", "2.0"),
    );
    library.put(
        &format!("{folder}/uninstall.exe"),
        program("Foo", "V", "2.0"),
    );
    library.touch(&[
        &format!("{folder}/core.dll"),
        &format!("{folder}/plugins/a/a.dll"),
        &format!("{folder}/readme.txt"),
    ]);
}

/// 没有一个文件写 `folderLevels`。
fn nothing_whole(library: &Library) {
    for (name, fields) in library.sync().as_object().expect("fields") {
        assert!(fields["folderLevels"].is_null(), "{name}: {fields}");
    }
}

#[test]
fn a_portable_program_is_one_thing() {
    let library = Library::new("portable");
    portable(&library, "软件/Foo 2.0 x64");
    let (lead, fields) = library.only();
    assert_eq!(lead, "软件/Foo 2.0 x64/Foo.exe");
    assert_eq!(
        fields,
        json!({
            "libraryKind": "software", "folderLevels": 1, "title": "Foo", "vendor": "V", "version": "2.0",
            "platform": "Windows", "architecture": "64 位", "installerType": "便携版",
            "requirement": "Windows 7 或更高", "releaseDate": "2024-01-02",
        })
    );
}

/// 有好几个互不相干的程序，合成一件会把别的藏起来。
#[test]
fn a_toolbox_is_not_one_program() {
    let library = Library::new("toolbox");
    for (name, product) in [
        ("cpuz", "CPU-Z"),
        ("rufus", "Rufus"),
        ("everything", "Everything"),
    ] {
        library.put(
            &format!("工具箱/{name}.exe"),
            program(product, product, "1.0"),
        );
    }
    library.touch(&["工具箱/x.dll"]);
    nothing_whole(&library);
    assert_eq!(library.fields("工具箱/rufus.exe")["title"], "Rufus");
    // 没写产品名的也一样。
    let library = Library::new("toolbox-plain");
    for name in ["a", "b", "c", "d", "e"] {
        library.put(&format!("小工具/{name}.exe"), program("", "", ""));
    }
    library.touch(&["小工具/x.dll"]);
    nothing_whole(&library);
    // 每个工具一个文件夹，外面放着启动器。
    let library = Library::new("toolbox-folders");
    library.put("tools2/menu.exe", program("Menu", "M", "1"));
    library.touch(&["tools2/menu.dll"]);
    for name in ["alpha", "beta"] {
        library.put(
            &format!("tools2/{name}/{name}.exe"),
            program(name, name, "1"),
        );
        library.touch(&[&format!("tools2/{name}/{name}.dll")]);
    }
    let all = library.sync();
    assert_eq!(all["tools2/menu.exe"]["folderLevels"], Value::Null);
    assert_eq!(all["tools2/alpha/alpha.exe"]["folderLevels"], 1);
}

#[test]
fn places_that_hold_things_are_not_one_thing() {
    let library = Library::new("downloads");
    let setup = Program {
        texts: vec![("ProductName", "Bar")],
        overlay: b"\xEF\xBE\xAD\xDENullsoftInst".to_vec(),
        ..Program::default()
    };
    library.put("下载/Bar.exe", setup.build());
    library.put("下载/Foo.exe", program("Foo", "V", "1.0"));
    library.touch(&["下载/x.dll"]);
    nothing_whole(&library);

    let library = Library::new("packages");
    library.put("Foo/Foo.exe", program("Foo", "V", "1.0"));
    library.touch(&["Foo/Foo.dll", "Foo/other.apk"]);
    nothing_whole(&library);

    let library = Library::new("media");
    library.put("照片/view.exe", program("View", "V", "1.0"));
    library.touch(&["照片/view.dll"]);
    for index in 0..12 {
        library.put(&format!("照片/IMG_{index}.jpg"), "x");
    }
    nothing_whole(&library);

    // 只有一个程序，和文件夹对不上，又没有自己的东西。
    let library = Library::new("alone");
    library.put("杂物/Foo.exe", program("Foo", "V", "1.0"));
    library.touch(&["杂物/日记.txt"]);
    nothing_whole(&library);
}

/// 库的最外层摊着一个软件，也不能把整个库当成一件。
#[test]
fn the_top_of_a_library_is_never_one_thing() {
    let library = Library::new("top");
    library.put("Foo.exe", program("Foo", "V", "1.0"));
    library.touch(&[
        "Foo.dll",
        "Foo_Data/globalgamemanagers",
        "package.json",
        "src/a.js",
        "README.md",
    ]);
    let all = library.sync();
    assert_eq!(all["Foo.exe"]["title"], "Foo");
    nothing_whole(&library);
}

/// 问哪个文件、按什么顺序问，答案都一样；加进新文件主文件不换。
#[test]
fn the_main_file_stays_put() {
    let library = Library::new("stable");
    portable(&library, "Foo");
    assert_eq!(library.only().0, "Foo/Foo.exe");
    let written = json!({ "folderLevels": 1, "title": "Foo" });
    library.put("Foo/A Foo Tool.exe", program("Foo", "V", "2.0"));
    library.put("Foo/notes.md", "x");
    let all = library.sync_with(&[
        ("Foo/A Foo Tool.exe", json!({})),
        ("Foo/notes.md", json!({})),
        ("Foo/Foo.exe", written),
    ]);
    assert_eq!(all, json!({}), "已经有主文件，不再写");
}

/// 原来的主文件排到了后面，也还是它：素材上写着就不换人，写了 0 的整个文件夹不再合。
#[test]
fn what_the_user_has_is_kept() {
    let library = Library::new("kept");
    portable(&library, "Foo");
    let ask = |lead: &str, metadata: Value| {
        library.sync_with(&[
            ("Foo/Foo.exe", json!({})),
            (lead, metadata),
            ("Foo/readme.txt", json!({})),
        ])
    };
    assert_eq!(
        ask(
            "Foo/updater.exe",
            json!({ "folderLevels": 1, "title": "x" })
        ),
        json!({})
    );
    assert_eq!(
        ask("Foo/updater.exe", json!({ "folderLevels": 0 })),
        json!({})
    );
    assert_eq!(
        ask(
            "Foo/updater.exe",
            json!({ "folderLevels": -1, "title": "x" })
        ),
        json!({}),
        "从右键恢复的写成负数"
    );
    // 用户清掉以后重新认。
    assert_eq!(
        ask("Foo/updater.exe", json!({}))["Foo/Foo.exe"]["folderLevels"],
        1
    );
    // 原来的主文件删掉了，换一个。
    ask(
        "Foo/updater.exe",
        json!({ "folderLevels": 1, "title": "x" }),
    );
    std::fs::remove_file(library.0.join("Foo/updater.exe")).expect("removed");
    assert_eq!(library.fields("Foo/Foo.exe")["folderLevels"], 1);
}

/// 内容变了的主文件重读：还是它代表整个文件夹；用户恢复成普通文件夹的不再合起来，只当它自己。
#[test]
fn a_changed_main_file_respects_what_the_user_chose() {
    let library = Library::new("reread");
    portable(&library, "Foo");
    library.put("Foo/Foo.exe", program("Foo", "V", "3.0"));
    let filled = json!({ "folderLevels": 1, "title": "Foo", "version": "2.0" });
    let whole = library.sync_changed(&[("Foo/Foo.exe", json!({ "rating": 0 }), Some(filled))]);
    assert_eq!(whole["Foo/Foo.exe"]["folderLevels"], 1);
    assert_eq!(whole["Foo/Foo.exe"]["version"], "3.0");
    let filled = json!({ "title": "Foo", "version": "2.0" });
    let plain =
        library.sync_changed(&[("Foo/Foo.exe", json!({ "folderLevels": -1 }), Some(filled))]);
    assert_eq!(plain["Foo/Foo.exe"]["folderLevels"], Value::Null);
    assert_eq!(plain["Foo/Foo.exe"]["version"], "3.0");
}

/// 记着的答案在文件夹变了以后作废。
#[test]
fn a_changed_folder_is_looked_at_again() {
    let library = Library::new("changed");
    library.put("Foo2/Foo.exe", program("Foo", "V", "1.0"));
    library.touch(&["Foo2/日记.doc"]);
    // 日子往回拨，让答案记得住。
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let age = |name: &str| {
        let file = std::fs::File::open(library.0.join(name)).expect("open");
        file.set_modified(old).expect("aged");
    };
    age("Foo2/Foo.exe");
    age("Foo2");
    assert_eq!(library.fields("Foo2/Foo.exe")["folderLevels"], Value::Null);
    library.touch(&["Foo2/Foo.dll"]);
    assert_eq!(library.fields("Foo2/Foo.exe")["folderLevels"], 1);
    std::fs::remove_file(library.0.join("Foo2/Foo.dll")).expect("removed");
    assert_eq!(library.fields("Foo2/Foo.exe")["folderLevels"], Value::Null);
}

/// 部件的文件夹里有程序有库，也不单独算一件。
#[test]
fn a_part_of_a_program_is_not_a_program() {
    let library = Library::new("parts");
    library.put("杂/updater/Gup.exe", program("WinGup", "V", "5.0"));
    library.touch(&[
        "杂/updater/libcurl.dll",
        "杂/node_modules/x/package.json",
        "杂/node_modules/x/README.md",
    ]);
    nothing_whole(&library);
}

/// 文件夹里有总是断开的文件：同一批里只看一遍，别的文件接着用那个结论，也都算断开；下一批重新看。
#[cfg(unix)]
#[test]
fn a_folder_with_a_break_is_looked_at_once_per_batch() {
    use crate::folder::{new_batch, work_of};
    use momobako_mutsuki_plugin_sdk::disk;
    let library = Library::new("lost-verdict");
    let first = library.put("Foo/a.txt", "x");
    let second = library.put("Foo/b.txt", "x");
    let around = library.0.join("绕");
    std::os::unix::fs::symlink(&around, &around).expect("链接");
    disk::forget();
    new_batch();
    assert!(!disk::is_file(&around) && !disk::breaks().is_empty());
    assert!(work_of("Foo/a.txt", &first).is_none());

    // 换成一个软件也看不出来：这一批里没有再看。
    portable(&library, "Foo");
    disk::forget();
    assert!(work_of("Foo/b.txt", &second).is_none());
    assert!(!disk::breaks().is_empty(), "断开要记到这个文件上");

    disk::forget();
    new_batch();
    let found = work_of("Foo/b.txt", &second).expect("重新看");
    assert_eq!(found.1.lead, "Foo.exe");
    assert!(disk::breaks().is_empty());
}
