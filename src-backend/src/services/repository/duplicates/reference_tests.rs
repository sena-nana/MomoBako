//! 谁用着一份：读得出引用的按写着的路径认，读不了的才看放在一起的有谁。

use super::super::test_support::*;
use super::library_tests::Shelf;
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

/// 读不出引用的（格式认不得、写坏了、太大）才看放在一起的有谁，并列的文件夹也算；说得出是猜的。
#[test]
fn unreadable_files_are_only_guessed() {
    let large = " ".repeat((8 << 20) + 1);
    let shelf = Shelf::new(
        "references-guess",
        &[
            ("甲/scenes/甲.fbx", "二进制"),
            ("甲/textures/木.png", "木纹"),
            ("乙/乙.gltf", "{ 写坏了"),
            ("乙/木.png", "木纹"),
            ("丙/丙.gltf", &large),
            ("丙/木.png", "木纹"),
            ("丁/丁.gltf", "{}"),
            ("丁/木.png", "木纹"),
            // 最外层什么都放，并列的不猜。
            ("戊/木.png", "木纹"),
            ("己/己.fbx", "另一个"),
        ],
    );
    install_model_reader(&shelf);
    let guessed = [
        ("丙/木.png", "丙.gltf"),
        ("乙/木.png", "乙.gltf"),
        ("甲/textures/木.png", "甲.fbx"),
    ];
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
    assert!(!stopped.complete && stopped.found.iter().all(Option::is_none));
    drop(paused);
    // 一点不等：开了个头就交回来。
    assert!(read(Duration::ZERO).found.len() == 40);
    let whole = read(Duration::from_secs(60));
    assert!(whole.complete && whole.found.iter().all(Option::is_some));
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
    assert!(each < 2_000, "每个网页占 {each} 字节");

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
        let read = read.expect("读").found.remove(0);
        read.map(|read| read.references.len())
    };
    // 记着名字就不再碰磁盘，对得上的才重读。
    fs::write(shelf.repo_root.join("站/0.html"), "<img src='换过.png'>").expect("改写");
    assert_eq!(read("没写到.png"), Some(1), "先前要找的还留着");
    assert_eq!(read("2.png"), Some(0), "对得上名字，重读了");

    references::forget(&shelf.repo_id);
    assert_eq!(references::kept_bytes(&shelf.repo_id), 0);
}
