//! 各种写法里的引用挑不挑得全，化成资源库里的路径对不对。

use super::*;

/// 挑出来的收成一串。
fn all(pick: impl FnOnce(&mut extract::Found<'_>)) -> Vec<Reference> {
    let mut found = Vec::new();
    pick(&mut |reference| found.push(reference));
    found
}

fn declared(text: &str, syntax: &ReferenceSyntax) -> Result<Vec<Reference>, String> {
    let mut read = Ok(());
    let found = all(|found| read = extract::declared(text, syntax, found));
    read.map(|()| found)
}

/// `paths` 里被写着的指到的。
fn found(folder: &str, written: Vec<Reference>, paths: &[&str]) -> Vec<String> {
    let names = paths.iter().map(|path| path_key(last(path))).collect();
    let library = Library::of(&names, paths.iter().copied());
    let all = written.iter().flatten();
    let all = all.flat_map(|one| targets(folder, &one.written, &library));
    let mut all: Vec<_> = all.collect();
    all.sort();
    all.dedup();
    all
}

#[track_caller]
fn holds(found: &[String], wanted: &[&str]) {
    for path in wanted {
        assert!(
            found.iter().any(|found| found == path),
            "少了 {path}：{found:?}"
        );
    }
}

/// 上一层、转义、反斜杠化得开；最外层写起的逐层往上试；绕出去的和完整路径没有去处。
#[test]
fn paths_are_worked_out_from_the_folder() {
    let library = [
        "甲/丙/木.png",
        "甲/丙/100%25#1.png",
        "甲/乙/a/b.png",
        "x.png",
        "甲/x.png",
        "甲/乙/木.png",
    ];
    let one = |written: Written| {
        let names = library.iter().map(|path| path_key(last(path))).collect();
        let library = Library::of(&names, library.iter().copied());
        Vec::from_iter(targets("甲/乙", &written, &library))
    };
    let url = |text: &str| one(Written::Url(text.into()));
    assert_eq!(url("../丙/%E6%9C%A8.PNG?v=1#top"), ["甲/丙/木.png"]);
    assert_eq!(url("../丙/100%25#1.png"), ["甲/丙/100%25#1.png"]);
    assert_eq!(url("./a\\b.png"), ["甲/乙/a/b.png"]);
    assert_eq!(url("/x.png"), ["x.png", "甲/x.png"]);
    for lost in [
        "../../../x.png",
        "//nas/甲/x.png",
        "\\\\nas\\x.png",
        "C:\\x.png",
        "file:///x.png",
    ] {
        assert_eq!(url(lost), [""; 0], "{lost}");
    }
    assert_eq!(
        one(Written::File("../丙/100%25#1.png".into())),
        ["甲/丙/100%25#1.png"]
    );
    assert_eq!(one(Written::Note("丙/木.png".into())), ["甲/丙/木.png"]);
}

/// 指着外面的一个都不挑，留在本机的完整路径要挑。
#[test]
fn only_what_is_outside_is_skipped() {
    let page = "<a href='https://a.test/图.png'><a href='HTTP://a.test/图.png'>\
        <img src='DATA:image/png;base64,图.png'><a href='mailto:a@图.png'><a href='#图.png'>";
    let named = |text: &str| {
        let all = all(|found| extract::page(text, found))
            .into_iter()
            .flatten();
        all.flat_map(|one| one.names)
            .filter(|name| name == "图.png")
            .count()
    };
    assert_eq!(named(page), 0);
    for local in [
        "file:///C:/图.png",
        "//nas/图.png",
        "/Users/me/图.png",
        "C:\\图.png",
    ] {
        assert!(named(&format!("<img src='{local}'>")) > 0, "{local}");
    }
}

#[test]
fn a_page_names_files_in_many_places() {
    let page = r##"<!-- <img src="注释.png"> -->
        <IMG SRC='一.png'><img src=二.png><source srcset="三.png 1x, 四.png 2x">
        <div style="background:url( '五.png' )" title="a &amp; b.png"></div>
        <style>@import "六.css"; body { background: URL(七.png) }</style>
        <script>const all = ["八.png", '九.png']; if (a<b) {}</script>
        <video poster="十.png" data-src="十一.mp4"></video><a href="#here">x</a>
        <a onclick="show('十二.png')" data-all='{"a":"十三.png"}'><p title=it's><img src="十四.png">"##;
    let wanted = [
        "一.png",
        "二.png",
        "三.png",
        "四.png",
        "五.png",
        "六.css",
        "七.png",
        "八.png",
        "九.png",
        "十.png",
        "十一.mp4",
        "a & b.png",
        "十二.png",
        "十三.png",
        "十四.png",
    ];
    let library: Vec<_> = wanted.iter().copied().chain(["注释.png"]).collect();
    let found = found("", all(|found| extract::page(page, found)), &library);
    holds(&found, &wanted);
    assert!(!found.contains(&"注释.png".to_string()));
}

#[test]
fn markdown_links_pictures_and_notes() {
    let note = "![图](图/一.png \"标题\") [文](<二 二.txt>) ![](三 三.png)\n\
        ![x](四(1).png) [ref]: 不是定义\n[甲]: 五.png '标题'\n![[六.png|100]] <img src=\"七.png\">\n正文里的 八.png\n\
        [没配对](九.png [![](十.png)](十一.png)";
    let wanted = [
        "甲/图/一.png",
        "甲/二 二.txt",
        "甲/三 三.png",
        "甲/四(1).png",
        "甲/五.png",
        "六.png",
        "甲/七.png",
        "甲/十.png",
        "甲/十一.png",
    ];
    let library: Vec<_> = wanted.iter().copied().chain(["甲/八.png"]).collect();
    let found = found("甲", all(|found| extract::markdown(note, found)), &library);
    holds(&found, &wanted);
    assert!(
        !found.iter().any(|path| path.contains('八')),
        "没链接的不算"
    );
}

#[test]
fn declared_formats_are_read_as_the_plugin_says() {
    let words = ReferenceSyntax::LineWords(vec!["map_Kd".into(), "mtllib".into()]);
    let text = "newmtl a\nmap_Ka 别的.png\n MAP_KD -s 1 1 1 -bm 0.5 木 纹.png\nmap_Kd 长\\\n名.png\nmtllib a.mtl b.mtl\n";
    let read = declared(text, &words).expect("读得出");
    let wanted = ["木 纹.png", "a.mtl", "b.mtl", "长 名.png"];
    let library: Vec<_> = wanted.iter().copied().chain(["别的.png"]).collect();
    let found_words = found("", read, &library);
    holds(&found_words, &wanted);
    assert!(!found_words.contains(&"别的.png".to_string()));

    let pointers = ReferenceSyntax::JsonPointers(vec!["/images/*/uri".into(), "/main".into()]);
    let text = r#"{ "images": [{ "uri": "a.png" }, {}, { "uri": 3 }], "main": "b.bin", "other": "c.bin" }"#;
    let read = declared(text, &pointers).expect("读得出");
    assert_eq!(
        found("", read, &["a.png", "b.bin", "c.bin"]),
        ["a.png", "b.bin"]
    );
    assert!(declared("{ 写坏了", &pointers).is_err());
}

/// 乱写的、断在半截的都收得住。
#[test]
fn broken_text_is_survived() {
    for text in [
        "<",
        "<a",
        "<a b=",
        "<a b=\"",
        "<a b='x",
        "<!--",
        "<script>\"",
        "<style>url(",
        "](",
        "[[",
        "[a]:",
        "&",
        "&#;",
        "&#x;",
        "&#99999999999;",
        "\\",
        "<a \\\u{5b57}'\\\u{5b57}",
        "\"\\字",
        "<script>'\\字\\",
        "![](\\",
        "@import",
        "url(\\",
        "url('\\",
        "url(\\110000 字)",
        "url(\\d800字)",
    ] {
        for pick in [
            extract::page,
            extract::style,
            extract::markdown,
            extract::loose,
        ] {
            all(|found| pick(text, found));
        }
        let words = ReferenceSyntax::LineWords(vec!["a".into()]);
        declared(text, &words).expect("没有就是空的");
    }
}

/// 没配对的记号堆在一起也只走一遍，不会越长越慢。
#[test]
fn piles_of_open_marks_take_no_time() {
    let words = ReferenceSyntax::LineWords(vec!["a".into()]);
    for mark in [
        "](",
        "](a",
        "](a ",
        "](<",
        "[[",
        "[a",
        "<a b=\"",
        "<a b='x",
        "<a 'b ",
        "<a b=\"url(",
        "<",
        "<!--",
        "<style>",
        "<script>",
        "url(",
        "url(\"",
        "@import",
        "`",
        "'",
        "&",
        "&#",
        "\\",
        "a -b ",
        "a b ",
        "=.",
        "= .",
        "a='.",
    ] {
        let text = mark.repeat(400_000 / mark.len());
        let began = std::time::Instant::now();
        for pick in [
            extract::page,
            extract::style,
            extract::markdown,
            extract::loose,
        ] {
            all(|found| pick(&text, found));
        }
        declared(&text, &words).expect("没有就是空的");
        let took = began.elapsed();
        assert!(took < Duration::from_secs(4), "{mark:?} 用了 {took:?}");
    }
}
