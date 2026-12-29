//! 各种写法里的引用挑不挑得全，化成资源库里的路径对不对。

use super::*;

/// 写在 `folder` 里、指得到资源库里的路径。
fn found(folder: &str, written: Vec<Written>) -> Vec<String> {
    let all = written.iter().flat_map(|written| targets(folder, written));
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

/// 绕出去的、网址、内嵌的都不算；上一层、转义、反斜杠化得开。
#[test]
fn paths_are_worked_out_from_the_folder() {
    let url = |text: &str| found("甲/乙", vec![Written::Url(text.into())]);
    assert_eq!(
        url("../丙/%E6%9C%A8.PNG?v=1#top"),
        ["甲/丙/%e6%9c%a8.png?v=1#top", "甲/丙/木.png"].map(str::to_string)
    );
    assert_eq!(url("./a\\b.png"), ["甲/乙/a/b.png"]);
    for outside in [
        "../../../x.png",
        "/x.png",
        "https://a.test/x.png",
        "mailto:a@b.c",
    ] {
        assert_eq!(url(outside), [""; 0], "{outside}");
    }
    let file = |text: &str| found("甲/乙", vec![Written::File(text.into())]);
    assert_eq!(file("C:\\Users\\me\\木.png"), ["甲/乙/木.png"]);
    assert_eq!(file("100%25#1.png"), ["甲/乙/100%25#1.png"]);
}

#[test]
fn a_page_names_files_in_many_places() {
    let page = r##"<!-- <img src="注释.png"> -->
        <IMG SRC='一.png'><img src=二.png><source srcset="三.png 1x, 四.png 2x">
        <div style="background:url( '五.png' )" title="a &amp; b.png"></div>
        <style>@import "六.css"; body { background: URL(七.png) }</style>
        <script>const all = ["八.png", '九.png']; if (a<b) {}</script>
        <video poster="十.png" data-src="十一.mp4"></video><a href="#here">x</a>"##;
    let found = found("", extract::page(page));
    holds(
        &found,
        &[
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
        ],
    );
    assert!(!found.contains(&"注释.png".to_string()));
}

#[test]
fn markdown_links_pictures_and_notes() {
    let note = "![图](图/一.png \"标题\") [文](<二 二.txt>) ![](三 三.png)\n\
        ![x](四(1).png) [ref]: 不是定义\n[甲]: 五.png '标题'\n![[六.png|100]] <img src=\"七.png\">\n正文里的 八.png";
    let written = extract::markdown(note);
    let bare: Vec<_> = written.iter().filter_map(Written::bare_note).collect();
    assert_eq!(bare, ["六.png"]);
    let found = found("甲", written);
    holds(
        &found,
        &[
            "甲/图/一.png",
            "甲/二 二.txt",
            "甲/三 三.png",
            "甲/四(1).png",
            "甲/五.png",
            "甲/六.png",
            "六.png",
            "甲/七.png",
        ],
    );
    assert!(
        !found.iter().any(|path| path.contains('八')),
        "没链接的不算"
    );
}

#[test]
fn declared_formats_are_read_as_the_plugin_says() {
    let words = ReferenceSyntax::LineWords(vec!["map_Kd".into(), "mtllib".into()]);
    let text = "newmtl a\nmap_Ka 别的.png\n MAP_KD -s 1 1 1 -bm 0.5 木 纹.png\nmap_Kd 长\\\n名.png\nmtllib a.mtl b.mtl\n";
    let read = extract::declared(text, &words).expect("读得出");
    let found_words = found("", read);
    holds(&found_words, &["木 纹.png", "a.mtl", "b.mtl", "长 名.png"]);
    assert!(!found_words.contains(&"别的.png".to_string()));

    let pointers = ReferenceSyntax::JsonPointers(vec!["/images/*/uri".into(), "/main".into()]);
    let text = r#"{ "images": [{ "uri": "a.png" }, {}, { "uri": 3 }], "main": "b.bin", "other": "c.bin" }"#;
    let read = extract::declared(text, &pointers).expect("读得出");
    assert_eq!(found("", read), ["a.png", "b.bin"]);
    assert!(extract::declared("{ 写坏了", &pointers).is_err());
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
    ] {
        extract::page(text);
        extract::style(text);
        extract::markdown(text);
        let words = ReferenceSyntax::LineWords(vec!["a".into()]);
        extract::declared(text, &words).expect("没有就是空的");
    }
}
