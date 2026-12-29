//! 一条本地引用没对上去处时，不能当成没有引用：对得上文件名的说「可能用着」，进不了「全部并好」。

use super::library_tests::Shelf;
use super::merge_tests::group;
use super::reference_tests::install_model_reader;
use super::*;

/// 每份是谁的、说得多肯定，按路径排。没有的不列。
fn links(shelf: &Shelf) -> Vec<(String, String, PartLink)> {
    let same = shelf.state.list_same(&shelf.repo_id).expect("一样的");
    let copies = same.groups.into_iter().flat_map(|group| group.copies);
    let mut found: Vec<_> = copies
        .filter_map(|copy| {
            let part_of = copy.picture.part_of?;
            Some((copy.picture.path, part_of.name, part_of.link))
        })
        .collect();
    found.sort();
    found
}

#[track_caller]
fn assert_links(shelf: &Shelf, wanted: &[(&str, &str, PartLink)]) {
    let owned =
        |(path, user, link): &(&str, &str, PartLink)| (path.to_string(), user.to_string(), *link);
    let wanted: Vec<_> = wanted.iter().map(owned).collect();
    assert_eq!(links(shelf), wanted);
}

use PartLink::{Beside, Uses};

/// 作者电脑上、网络盘上的完整路径不知道对着哪里：附近同名的可能就是它，照实说是猜的，也不算省得下的。
#[test]
fn a_full_path_is_matched_by_its_name() {
    for (label, path) in [
        ("posix", "/Users/me/甲/textures/wood.png"),
        ("unc", "\\\\nas\\p\\wood.png"),
        ("drive", "C:\\p\\textures\\wood.png"),
        ("file", "file:///C:/p/wood%2Epng"),
        ("lost", "../贴图/wood.png"),
    ] {
        let gltf = serde_json::json!({ "images": [{ "uri": path }] }).to_string();
        let shelf = Shelf::new(
            &format!("coverage-{label}"),
            &[
                ("甲/scenes/甲.gltf", &gltf),
                ("甲/textures/wood.png", "木纹"),
                ("很远/的/地方/wood.png", "木纹"),
                ("甲/textures/stone.png", "石头"),
                ("乙/stone.png", "石头"),
            ],
        );
        install_model_reader(&shelf);
        assert_links(&shelf, &[("甲/textures/wood.png", "甲.gltf", Beside)]);
        for path in ["很远/的/地方/wood.png", "甲/textures/wood.png"] {
            let first = path.starts_with('很');
            let at = if first { "2026-01-01" } else { "2026-02-01" };
            let at = serde_json::json!(format!("{at}T00:00:00Z"));
            shelf.describe(path, "addedToLibraryAt", at);
        }
        let same = shelf.state.list_same(&shelf.repo_id).expect("一样的");
        assert_eq!(same.freeable, "石头".len() as i64, "{path}");
    }
}

/// 材质里的完整路径也一样；同一行里几种读法有一种对得上就够了。
#[test]
fn a_material_with_a_full_path_is_matched_by_name() {
    let shelf = Shelf::new(
        "coverage-mtl",
        &[
            (
                "甲/甲.mtl",
                "map_Kd -s 1 1 1 C:\\p\\wood one.png\nmap_Bump -bm 0.5 图/stone.png\n",
            ),
            ("甲/wood one.png", "木纹"),
            ("甲/图/stone.png", "石头"),
            ("甲/stone.png", "石头"),
            ("乙/丙/wood one.png", "木纹"),
        ],
    );
    install_model_reader(&shelf);
    assert_links(
        &shelf,
        &[
            ("甲/wood one.png", "甲.mtl", Beside),
            ("甲/图/stone.png", "甲.mtl", Uses),
        ],
    );
}

/// 从网站最外层写起的路径：不知道哪个文件夹是最外层，从网页所在处往上逐层试。
#[test]
fn a_path_from_the_site_root_is_tried_upwards() {
    let shelf = Shelf::new(
        "coverage-root",
        &[
            (
                "站/博客/一/index.html",
                "<img src='/images/x.png'><img src='/logo.png'>",
            ),
            ("站/images/x.png", "图"),
            ("别处/images/x.png", "图"),
            ("站/logo.png", "标志"),
            ("logo.png", "标志"),
        ],
    );
    assert_links(
        &shelf,
        &[
            ("logo.png", "index.html", Beside),
            ("站/images/x.png", "index.html", Uses),
            ("站/logo.png", "index.html", Beside),
        ],
    );
}

/// 引号里的括号和空格是名字的一部分，样式表、`<style>` 和 `style=` 都一样。
#[test]
fn quoted_urls_in_styles_keep_their_brackets() {
    let shelf = Shelf::new(
        "coverage-css",
        &[
            ("甲/a.css", "a { background: url(\"img/海报 (1).png\") }"),
            ("甲/img/海报 (1).png", "一"),
            (
                "乙/b.html",
                "<style>a { background: URL( 'img/海报 (2).png' ) }</style>",
            ),
            ("乙/img/海报 (2).png", "二"),
            (
                "丙/c.html",
                "<a style=\"background:url('img/海报 (3).png')\">",
            ),
            ("丙/img/海报 (3).png", "三"),
            (
                "丁/d.html",
                "<a style='background:url(&quot;img/海报 (4).png&quot;)'>",
            ),
            ("丁/img/海报 (4).png", "四"),
            ("戊/e.css", "a { background: url(img/\\6d77 \\(5\\).png) }"),
            ("戊/img/海(5).png", "五"),
            ("备份/1", "一"),
            ("备份/2", "二"),
            ("备份/3", "三"),
            ("备份/4", "四"),
            ("备份/5", "五"),
        ],
    );
    assert_links(
        &shelf,
        &[
            ("丁/img/海报 (4).png", "d.html", Uses),
            ("丙/img/海报 (3).png", "c.html", Uses),
            ("乙/img/海报 (2).png", "b.html", Uses),
            ("戊/img/海(5).png", "e.css", Uses),
            ("甲/img/海报 (1).png", "a.css", Uses),
        ],
    );
}

/// 写着的路径不管隔几层：往上到最外层，往下到底，隔着最外层的也算。
#[test]
fn references_reach_any_distance() {
    let shelf = Shelf::new(
        "coverage-far",
        &[
            ("目录.md", "![](一/二/三/四/深.png)"),
            ("一/二/三/四/深.png", "深"),
            (
                "页/甲/乙/丙/丁.html",
                "<img src='../../../../素材/图/高.png'>",
            ),
            ("素材/图/高.png", "高"),
            ("备份/深.png", "深"),
            ("备份/高.png", "高"),
        ],
    );
    assert_links(
        &shelf,
        &[
            ("一/二/三/四/深.png", "目录.md", Uses),
            ("素材/图/高.png", "丁.html", Uses),
        ],
    );
}

/// 笔记里带文件夹的从所在处往上逐层试，表格里竖线前面的反斜杠不算；只写名字又有几个的，说不准是哪个。
#[test]
fn notes_are_followed_from_where_they_are() {
    let shelf = Shelf::new(
        "coverage-notes",
        &[
            (
                "甲/日记/2026/一.md",
                "![[附件/图.png\\|200]] ![[远.png]]\n[[另一篇]]",
            ),
            ("甲/附件/图.png", "图"),
            ("乙/附件/图.png", "图"),
            ("丙/远.png", "远"),
            ("丁/戊/远.png", "远"),
            ("己/另一篇.md", "一样的话"),
            ("己/抄一份.md", "一样的话"),
        ],
    );
    assert_links(
        &shelf,
        &[
            ("丁/戊/远.png", "一.md", Beside),
            ("丙/远.png", "一.md", Beside),
            ("己/另一篇.md", "一.md", Uses),
            ("甲/附件/图.png", "一.md", Uses),
        ],
    );
}

/// 同一个字有两种编码写法（苹果电脑上拆开写），当成一样的比。
#[test]
fn both_spellings_of_a_letter_match() {
    let shelf = Shelf::new(
        "coverage-nfc",
        &[
            (
                "甲/一.html",
                "<img src='caf\u{e9}.png'><img src='u\u{308}ber.png'>",
            ),
            ("甲/cafe\u{301}.png", "图"),
            ("甲/\u{fc}ber.png", "字"),
            ("乙/图.png", "图"),
            ("乙/字.png", "字"),
        ],
    );
    let found = links(&shelf);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found
        .iter()
        .all(|(path, _, link)| path.starts_with('甲') && *link == Uses));
}

/// 建库以前先写好这些字节。
fn shelf_of_bytes(label: &str, files: &[(&str, &[u8])]) -> Shelf {
    let shelf = Shelf::new(label, &[]);
    for (path, bytes) in files {
        let path = shelf.repo_root.join(path);
        fs::create_dir_all(path.parent().expect("上一层")).expect("建文件夹");
        fs::write(path, bytes).expect("写文件");
    }
    shelf.sync();
    shelf
}

/// 「海报」的 GBK 写法。
const POSTER: &[u8] = &[0xBA, 0xA3, 0xB1, 0xA8];

/// 不是 UTF-8 的：说了编码的照它解；没说的英文路径照认，后一半正好是括号的字不挡着后面的；认不出的名字才猜。
#[test]
fn files_in_other_encodings_are_read() {
    let icon: &[u8] = b"<img src=\"assets/images/icons/x.png\">";
    let named = [b"<img src='", POSTER, b".png'>"].concat();
    let plain = [b"<title>", POSTER, b"</title>", icon].concat();
    let declared = [b"<meta charset=\"gb2312\">", named.as_slice()].concat();
    let tail_bracket = b"[\xD0\x5D](img/tail.png) [caf\xE9](img/latin.png)";
    let material = [b"# ", POSTER, b"\nmap_Kd tex/images/wood.png\n"].concat();
    let sheet = "a { background: url(img/wide.png) }".encode_utf16();
    let sheet = [0xFEFF].into_iter().chain(sheet);
    let sheet: Vec<u8> = sheet.flat_map(u16::to_le_bytes).collect();
    let shelf = shelf_of_bytes(
        "coverage-encodings",
        &[
            ("甲/index.html", &plain),
            ("甲/assets/images/icons/x.png", b"x"),
            ("空/x.png", b"x"),
            ("乙/declared.html", &declared),
            ("乙/海报.png", b"poster"),
            ("空/海报.png", b"poster"),
            ("丙/garbled.html", &named),
            ("丙/甲.png", b"one"),
            ("空/甲.png", b"one"),
            ("丁/note.md", tail_bracket),
            ("丁/img/tail.png", b"tail"),
            ("空/tail.png", b"tail"),
            ("丁/img/latin.png", b"latin"),
            ("空/latin.png", b"latin"),
            ("戊/a.mtl", &material),
            ("戊/tex/images/wood.png", b"wood"),
            ("空/wood.png", b"wood"),
            ("己/a.css", &sheet),
            ("己/img/wide.png", b"wide"),
            ("空/wide.png", b"wide"),
        ],
    );
    install_model_reader(&shelf);
    assert_links(
        &shelf,
        &[
            ("丁/img/latin.png", "note.md", Uses),
            ("丁/img/tail.png", "note.md", Uses),
            ("丙/甲.png", "garbled.html", Beside),
            ("乙/海报.png", "declared.html", Uses),
            ("己/img/wide.png", "a.css", Uses),
            ("戊/tex/images/wood.png", "a.mtl", Uses),
            ("甲/assets/images/icons/x.png", "index.html", Uses),
        ],
    );
}

/// 矢量图里外链的图也算用着。
#[test]
fn pictures_linked_from_a_drawing_are_used() {
    let drawing = "<?xml version='1.0' encoding='UTF-8'?><svg><style>a{fill:url(#b)}</style>\
        <image xlink:href='img/a.png'/><image href=\"img/b.png\"/></svg>";
    let shelf = Shelf::new(
        "coverage-svg",
        &[
            ("甲/图.svg", drawing),
            ("甲/img/a.png", "一"),
            ("甲/img/b.png", "二"),
            ("乙/a.png", "一"),
            ("乙/b.png", "二"),
        ],
    );
    assert_links(
        &shelf,
        &[
            ("甲/img/a.png", "图.svg", Uses),
            ("甲/img/b.png", "图.svg", Uses),
        ],
    );
}

/// 名字记不下时先舍名字，指着重复件的引用一条都不丢：后读到的网页照样说得出用着谁，成批合并照样拦得住。
#[test]
fn a_full_memory_still_knows_what_is_used() {
    let pages: Vec<_> = (0..900)
        .map(|page| {
            let links = (0..300).map(|at| format!("<a href='下/{page}-{at}.html'>x</a>"));
            (format!("站/{page:03}.html"), links.collect::<String>())
        })
        .collect();
    let mut files: Vec<_> = pages
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    files.extend([
        (
            "站/z/index.html",
            "<img src='../assets/images/deep/icons/x.png'>",
        ),
        ("站/assets/images/deep/icons/x.png", "图"),
        ("别处/x.png", "图"),
        ("别处/一.txt", "字"),
        ("别处/二.txt", "字"),
    ]);
    let shelf = Shelf::new("coverage-full", &files);
    references::limit(&shelf.repo_id, 1 << 20);
    for (path, at) in [
        ("别处/x.png", "2026-01-01T00:00:00Z"),
        ("站/assets/images/deep/icons/x.png", "2026-02-01T00:00:00Z"),
    ] {
        shelf.describe(path, "addedToLibraryAt", serde_json::json!(at));
    }
    while shelf
        .state
        .list_same(&shelf.repo_id)
        .expect("一样的")
        .reading
    {}
    assert_links(
        &shelf,
        &[("站/assets/images/deep/icons/x.png", "index.html", Uses)],
    );
    let same = shelf.state.list_same(&shelf.repo_id).expect("一样的");
    assert_eq!(same.freeable, "字".len() as i64);
    let request = DuplicateMergeRequest {
        repo_id: shelf.repo_id.clone(),
        groups: vec![
            group(&shelf, "别处/x.png", &["站/assets/images/deep/icons/x.png"]),
            group(&shelf, "别处/一.txt", &["别处/二.txt"]),
        ],
        even_if_needed: false,
    };
    let merging = shelf
        .state
        .merge_duplicates(request, &Alone, &NeverCancelled, &|_| {});
    let refused = merging.expect_err("会缺图");
    assert!(refused.contains("index.html"), "{refused}");
    assert!(references::kept_bytes(&shelf.repo_id) < 1 << 20);
}

/// 画图软件记着的「导出到哪」「自己叫什么」不是引用，和 `class` 一样不看。
#[test]
fn notes_a_drawing_keeps_about_itself_are_not_references() {
    let drawing = "<svg sodipodi:docname='图.svg' inkscape:export-filename='/home/me/图.png'>\
        <g inkscape:export-filename=\"图.png\"/></svg>";
    let shelf = Shelf::new(
        "coverage-svg-names",
        &[
            ("甲/图.svg", drawing),
            ("甲/图.png", "图"),
            ("乙/图.png", "图"),
        ],
    );
    assert_links(&shelf, &[]);
}

/// 能读的格式有一个打不开、大得看不完，就不知道它用没用着谁：照实说，不全部并，也不是一直在看。
#[test]
fn a_file_that_cannot_be_seen_stops_merging_everything() {
    let shelf = Shelf::new(
        "coverage-unseen",
        &[
            ("站/很/深/的/a.html", "<img src='/图/1.png'>"),
            ("图/1.png", "一"),
            ("别处/1.png", "一"),
            ("图/2.png", "二"),
            ("别处/2.png", "二"),
        ],
    );
    let huge = fs::File::options()
        .write(true)
        .open(shelf.repo_root.join("站/很/深/的/a.html"))
        .expect("打开");
    huge.set_len(4 << 30).expect("撑大");
    drop(huge);
    let list = || shelf.state.list_same(&shelf.repo_id).expect("一样的");
    while list().reading {}
    let same = serde_json::to_value(list()).expect("列表");
    assert_eq!(
        same["unseen"],
        serde_json::json!({ "count": 1, "name": "a.html" })
    );
    assert_eq!(same["freeable"], 0);
    let groups = ["1", "2"].map(|name| {
        group(
            &shelf,
            &format!("图/{name}.png"),
            &[&format!("别处/{name}.png")],
        )
    });
    let ask = |groups| {
        let request = DuplicateMergeRequest {
            repo_id: shelf.repo_id.clone(),
            groups,
            even_if_needed: false,
        };
        shelf
            .state
            .merge_duplicates(request, &Alone, &NeverCancelled, &|_| {})
            .map(|response| response.merged)
    };
    let refused = ask(groups.to_vec()).expect_err("没看全");
    assert!(refused.contains("a.html"), "{refused}");
    assert_eq!(ask(groups[..1].to_vec()), Ok(1), "看着一组定的照做");
}
