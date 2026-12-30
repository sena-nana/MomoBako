//! 谁用着一份：读得出引用的按写着的路径认，读不了的才看放在一起的有谁。

use super::super::test_support::*;
use super::library_tests::Shelf;
use super::references::Sight;
use super::*;
use crate::services::repository::background;
use serde_json::json;
use std::time::Instant;

/// 照解析模型的插件那样声明：glTF、OBJ 和 MTL 读得出引用，FBX 读不了。
pub(super) fn install_model_reader(shelf: &Shelf) {
    install_contributing_plugin(
        &shelf.state,
        "test.parser.model",
        json!({ "nearbyFiles": {
            "extensions": ["fbx"],
            "references": [
                { "extensions": ["gltf"], "jsonPointers": ["/buffers/*/uri", "/images/*/uri"] },
                { "extensions": ["obj"], "lineWords": ["mtllib"] },
                { "extensions": ["mtl"], "lineWords": ["map_Kd", "map_Bump"] }
            ]
        } }),
    );
}

/// 每份用着它的是谁，按路径排。没有的不列。
fn users(shelf: &Shelf) -> Vec<(String, String)> {
    let same = shelf.state.list_same(&shelf.repo_id).expect("一样的");
    let copies = same.groups.into_iter().flat_map(|group| group.copies);
    let mut found: Vec<_> = copies
        .filter_map(|copy| Some((copy.picture.path, copy.picture.part_of?.name)))
        .collect();
    found.sort();
    found
}

fn pairs(found: &[(&str, &str)]) -> Vec<(String, String)> {
    let owned = |(path, user): &(&str, &str)| (path.to_string(), user.to_string());
    found.iter().map(owned).collect()
}

/// 模型和贴图放在并列的两个文件夹里，照写着的路径认得出；没写到的那份不算。
#[test]
fn a_model_finds_its_texture_in_the_folder_beside() {
    let gltf = r#"{ "images": [{ "uri": "../textures/%E6%9C%A8%20%E7%BA%B9.png" }, { "uri": "data:image/png;base64,AA" }] }"#;
    let shelf = Shelf::new(
        "references-model",
        &[
            ("甲/scenes/甲.gltf", gltf),
            ("甲/textures/木 纹.png", "木纹"),
            ("甲/别的/木 纹.png", "木纹"),
        ],
    );
    install_model_reader(&shelf);
    assert_eq!(
        users(&shelf),
        pairs(&[("甲/textures/木 纹.png", "甲.gltf")])
    );
}

/// 没写到它的说明文件不挡着；写到它的说得出是哪个。
#[test]
fn a_page_without_references_does_not_stand_in_the_way() {
    let page = "<p title='x'>封面</p><img src=\"img/%E5%B0%81%E9%9D%A2.png?v=2#a\">";
    let shelf = Shelf::new(
        "references-page",
        &[
            ("甲/README.md", "# 说明\n没有图，也没有链接。"),
            ("甲/图.png", "图"),
            ("乙/README.md", "[官网](https://example.com/图.png)"),
            ("乙/图.png", "图"),
            ("丙/index.html", page),
            ("丙/img/封面.png", "封面"),
            ("丁/封面.png", "封面"),
        ],
    );
    assert_eq!(users(&shelf), pairs(&[("丙/img/封面.png", "index.html")]));
}

/// OBJ 写着材质库，材质库写着贴图，各说各的。
#[test]
fn a_material_library_is_read_line_by_line() {
    let shelf = Shelf::new(
        "references-obj",
        &[
            ("甲/甲.obj", "mtllib 甲.mtl\nv 0 0 0\n"),
            ("甲/甲.mtl", "newmtl a\nmap_Kd -s 1 1 1 图/木.png\n"),
            ("甲/图/木.png", "木纹"),
            ("乙/甲.mtl", "newmtl a\nmap_Kd -s 1 1 1 图/木.png\n"),
            ("乙/木.png", "木纹"),
        ],
    );
    install_model_reader(&shelf);
    assert_eq!(
        users(&shelf),
        pairs(&[
            // 写着的去处没有这个文件，旁边有同名的，可能挪过地方。
            ("乙/木.png", "甲.mtl"),
            ("甲/图/木.png", "甲.mtl"),
            ("甲/甲.mtl", "甲.obj"),
        ])
    );
}

/// 读不出引用的（格式认不得、写坏了）才看放在一起的有谁，并列的文件夹也算；说得出是猜的。
#[test]
fn unreadable_files_are_only_guessed() {
    let shelf = Shelf::new(
        "references-guess",
        &[
            ("甲/scenes/甲.fbx", "二进制"),
            ("甲/textures/木.png", "木纹"),
            ("乙/乙.gltf", "{ 写坏了"),
            ("乙/木.png", "木纹"),
            ("丁/丁.gltf", "{}"),
            ("丁/木.png", "木纹"),
            // 最外层什么都放，并列的不猜。
            ("戊/木.png", "木纹"),
            ("己/己.fbx", "另一个"),
        ],
    );
    install_model_reader(&shelf);
    let guessed = [("乙/木.png", "乙.gltf"), ("甲/textures/木.png", "甲.fbx")];
    assert_eq!(users(&shelf), pairs(&guessed));
    let same = shelf.state.list_same(&shelf.repo_id).expect("一样的");
    let copies = same.groups.iter().flat_map(|group| &group.copies);
    let mut links = copies.filter_map(|copy| copy.picture.part_of.as_ref());
    assert!(links.all(|part_of| part_of.link == PartLink::Beside));
}

/// 引用改了、同步过了，照新的算；没变的不再读磁盘。
#[test]
fn references_are_remembered_until_the_file_changes() {
    let page = "<img src='a.png'>";
    let shelf = Shelf::new(
        "references-kept",
        &[
            ("甲/index.html", page),
            ("甲/a.png", "图"),
            ("乙/a.png", "图"),
        ],
    );
    let expected = pairs(&[("甲/a.png", "index.html")]);
    assert_eq!(users(&shelf), expected);
    let file = shelf.repo_root.join("甲/index.html");
    fs::write(&file, "<p>没有图了</p>").expect("改写");
    assert_eq!(users(&shelf), expected, "还没同步，照记着的");
    shelf.sync();
    assert_eq!(users(&shelf), []);
}

/// 最外层的说明写到的认得出，没写到的那份不算。
#[test]
fn the_outermost_page_is_followed() {
    let shelf = Shelf::new(
        "references-outermost",
        &[
            ("README.md", "![](截图/封面.png)"),
            ("截图/封面.png", "封面"),
            ("别处/封面.png", "封面"),
        ],
    );
    assert_eq!(users(&shelf), pairs(&[("截图/封面.png", "README.md")]));
}

/// 等不及读完的先按读不出算，后台接着读，下次就全了；有操作要独占这个库时不读，也不耽误它。
#[test]
fn reading_is_bounded_and_can_be_stopped() {
    let pages: Vec<_> = (0..40)
        .map(|at| (format!("甲/{at}.html"), format!("<img src='{at}.png'>")))
        .collect();
    let files: Vec<_> = pages
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let shelf = Shelf::new("references-wait", &files);
    let repo = shelf
        .state
        .load_repository_record(&shelf.repo_id)
        .expect("资源库");
    let connection = shelf.open();
    let readers: Vec<_> = pages
        .iter()
        .map(|(path, _)| references::Reader {
            asset_id: shelf.id(path),
            path: path.clone(),
            reading: references::Reading::Page,
        })
        .collect();
    let names = (0..40).map(|at| format!("{at}.png")).collect();
    let read = |wait| references::read_all(&repo, &connection, &readers, &names, wait).expect("读");
    let paused = background::pause(&shelf.repo_root).expect("独占");
    let began = Instant::now();
    let stopped = read(Duration::from_secs(60));
    assert!(began.elapsed() < Duration::from_secs(5), "不等");
    assert!(
        !stopped.complete
            && stopped
                .sights
                .iter()
                .all(|one| matches!(one, Sight::Waiting))
    );
    drop(paused);
    // 一点不等：开了个头就交回来。
    assert!(read(Duration::ZERO).sights.len() == 40);
    let whole = read(Duration::from_secs(60));
    assert!(whole.complete && whole.sights.iter().all(|one| matches!(one, Sight::Seen(_))));
    assert!(read(Duration::ZERO).complete, "读过的不用等");
}

/// 一个有几千个属性的大网页只留文件名的散列；要找的换了只重读写到它的；换了资源库就清空，正在读的也停。
#[test]
fn large_pages_take_little_memory() {
    const PAGES: usize = 60;
    let page = |at: usize| {
        let mut text = String::from("<html><body>");
        for line in 0..2_000 {
            text.push_str(&format!(
                "<div class=\"box box--{line} wide\" id=\"part-{at}-{line}\" data-key=\"{line}\" title=\"第 {line} 段\">\
                 <a href=\"https://example.com/{at}/{line}.html\" rel=\"next\">x</a>\
                 <img src=\"img/{}.png\" width=\"{line}\"></div>",
                line % 80
            ));
        }
        text
    };
    let pages: Vec<_> = (0..PAGES)
        .map(|at| (format!("站/{at}.html"), page(at)))
        .collect();
    let mut files: Vec<_> = pages
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    files.extend([("站/img/1.png", "一"), ("别处/1.png", "一")]);
    let shelf = Shelf::new("references-memory", &files);
    let same = shelf.state.list_same(&shelf.repo_id).expect("一样的");
    let mut same = same;
    while same.reading {
        same = shelf.state.list_same(&shelf.repo_id).expect("一样的");
    }
    assert_eq!(users(&shelf).len(), 1);
    let each = references::kept_bytes(&shelf.repo_id) / PAGES;
    println!("{} 字节的网页每个记着 {each} 字节", pages[0].1.len());
    assert!(each < 5_000, "每个网页占 {each} 字节");

    let repo = shelf.state.load_repository_record(&shelf.repo_id);
    let (repo, connection) = (repo.expect("资源库"), shelf.open());
    let readers = [references::Reader {
        asset_id: shelf.id("站/0.html"),
        path: "站/0.html".into(),
        reading: references::Reading::Page,
    }];
    let read = |name: &str| {
        let names = [name.to_string()].into();
        let read = references::read_all(
            &repo,
            &connection,
            &readers,
            &names,
            Duration::from_secs(60),
        );
        match read.expect("读").sights.remove(0) {
            Sight::Seen(found) => Some(found.references.ids().count()),
            _ => None,
        }
    };
    // 记着名字就不再碰磁盘，对得上的才重读。
    fs::write(shelf.repo_root.join("站/0.html"), "<img src='换过.png'>").expect("改写");
    assert_eq!(read("没写到.png"), Some(1), "先前要找的还留着");
    assert_eq!(read("2.png"), Some(0), "对得上名字，重读了");

    references::forget(&shelf.repo_id);
    assert_eq!(references::kept_bytes(&shelf.repo_id), 0);
}

/// 大文件一段一段读，引用写在最后、正好断在两段中间的都找得到；写坏了的 JSON 照引号挑，说不准的再猜。
#[test]
fn large_and_broken_files_are_still_followed() {
    let link = |name: &str| format!("<img src='../深/的/地方/{name}.png'>");
    let piece = 8 << 20;
    let mut page = " ".repeat(piece - 20);
    page.push_str(&link("断开"));
    page.push_str(&"字 ".repeat(piece / 2));
    page.push_str(&link("最后"));
    let data = "A".repeat(piece + 100);
    let gltf = format!(
        r#"{{"images":[{{"uri":"data:image/png;base64,{data}"}},{{"uri":"..\/深\/的\/地方\/\u6728.png"}}]}}"#
    );
    let broken = r#"{"images":[{"uri":"../深/的/地方/坏.png"},"#;
    let mut files = vec![
        ("站/大.html", page.as_str()),
        ("站/大.gltf", gltf.as_str()),
        ("站/坏.gltf", broken),
    ];
    let names = ["断开", "最后", "木", "坏"];
    let copies: Vec<_> = names
        .iter()
        .flat_map(|name| {
            ["深/的/地方", "别处/很/远"].map(|folder| (format!("{folder}/{name}.png"), *name))
        })
        .collect();
    files.extend(copies.iter().map(|(path, text)| (path.as_str(), *text)));
    let shelf = Shelf::new("references-large", &files);
    install_model_reader(&shelf);
    let mut same = shelf.state.list_same(&shelf.repo_id).expect("一样的");
    while same.reading {
        same = shelf.state.list_same(&shelf.repo_id).expect("一样的");
    }
    assert_eq!(same.unseen, None);
    assert_eq!(
        users(&shelf),
        pairs(&[
            ("深/的/地方/坏.png", "坏.gltf"),
            ("深/的/地方/断开.png", "大.html"),
            ("深/的/地方/最后.png", "大.html"),
            ("深/的/地方/木.png", "大.gltf"),
        ])
    );
}

/// 装不下时「一样的」「看着像的」轮着列，各看过一遍以后不再读，也不说还在读。
#[test]
fn both_lists_settle_when_memory_is_full() {
    let pages: Vec<_> = (0..30)
        .map(|at| {
            let links = (0..600).map(|link| format!("<img src='图/{at}-{link}.png'>"));
            let own = format!("<img src='图/{}.png'>", at % 4);
            (
                format!("站/{at}.html"),
                links.chain([own]).collect::<String>(),
            )
        })
        .collect();
    let files: Vec<_> = pages
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let shelf = Shelf::new("references-turns", &files);
    references::limit(&shelf.repo_id, 200 << 10);
    let repo = shelf.state.load_repository_record(&shelf.repo_id);
    let (repo, connection) = (repo.expect("资源库"), shelf.open());
    let readers: Vec<_> = pages
        .iter()
        .map(|(path, _)| references::Reader {
            asset_id: shelf.id(path),
            path: path.clone(),
            reading: references::Reading::Page,
        })
        .collect();
    let read = |names: &[&str], wait| {
        let names = names.iter().map(|name| name.to_string()).collect();
        let read = references::read_all(&repo, &connection, &readers, &names, wait).expect("读");
        let hits = read
            .sights
            .iter()
            .filter(|one| matches!(one, Sight::Seen(found) if found.references.ids().count() > 0));
        (read.complete, hits.count())
    };
    let (same, near) = (["0.png", "1.png"], ["1.png", "2.png"]);
    let long = Duration::from_secs(60);
    assert_eq!(read(&same, long), (true, 16));
    assert_eq!(read(&near, long), (true, 23));
    for names in [&same[..], &near, &same[..1], &near] {
        assert_eq!(read(names, Duration::ZERO), (true, 23), "{names:?}");
    }
}
