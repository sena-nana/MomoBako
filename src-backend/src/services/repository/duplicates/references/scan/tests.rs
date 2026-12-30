//! 大文件分段读时，引用摆在哪一段、断在哪里都挑得出；一个文件留下的有上限。

use std::sync::Arc;

use super::super::extract::Reference;
use super::*;

/// 测试里一段这么大，几段的文件不用真的几十兆。
const SMALL: usize = 64 << 10;

fn looked() -> Looked {
    Looked::of(["找.png"])
}

/// 指着「找.png」的写成了什么。
fn written(references: &[Reference]) -> Vec<&str> {
    let all = references.iter().flatten();
    all.map(|one| one.written.text()).collect()
}

fn scanned(text: &str, reading: &Reading) -> Read {
    let read = scan(text.as_bytes(), reading, SMALL, &looked(), &|| false);
    read.expect("读得完")
}

/// 每种写法：前面开了头的（标签、样式、代码块、字符串），中间塞满一大段，后面才写到要找的。
///
/// 塞的长短从不到一段到好几段，再把引用一点一点地挪过断开的地方。
#[test]
fn a_reference_is_found_wherever_the_file_is_cut() {
    let model = ReferenceSyntax::JsonPointers(vec!["/images/*/uri".into()]);
    let model = Reading::Declared(Arc::new(model));
    let data = "A".repeat(97);
    let words = "字 word\n".repeat(8);
    let attributes = "data-x='1' ".repeat(8);
    let rules = ".b{color:red}\n".repeat(8);
    let script = "var a = 1 < 2;\n".repeat(8);
    let page = Reading::Page;
    let cases = [
        (
            "样式里没引号的",
            &page,
            "<style>@font-face{src:url(data:",
            &data,
            ")} .a{background:url(../远/找.png)}</style>",
        ),
        (
            "样式里隔着很多条的",
            &page,
            "<style>",
            &rules,
            ".a{background:url( ../远/找.png )}</style>",
        ),
        (
            "引入的样式",
            &page,
            "<style>",
            &rules,
            "@import '../远/找.png';</style>",
        ),
        (
            "没引号的属性",
            &page,
            "<p>",
            &words,
            "<img src=../远/找.png>",
        ),
        (
            "没引号又带收尾斜杠的",
            &page,
            "<p>",
            &words,
            "<img src=../远/找.png/>",
        ),
        (
            "标签开头在前一段",
            &page,
            "<img ",
            &attributes,
            "src=../远/找.png>",
        ),
        (
            "标签开头在前一段，有引号",
            &page,
            "<img ",
            &attributes,
            "src = \"../远/找.png\">",
        ),
        (
            "前一段的引号没收尾",
            &page,
            "<p title=\"it's ",
            &words,
            "\"><img src='../远/找.png'>",
        ),
        (
            "内嵌的图后面的属性",
            &page,
            "<img src='data:image/png;base64,",
            &data,
            "' data-full=../远/找.png>",
        ),
        (
            "几种宽度",
            &page,
            "<img srcset=\"",
            &"别的.png 1x, ".repeat(8),
            "../远/找.png 2x, 最后.png 3x\">",
        ),
        (
            "转义了的属性",
            &page,
            "<p>",
            &words,
            "<a style='background:url(&quot;../远/找.png&quot;)'>",
        ),
        (
            "脚本里的字符串",
            &page,
            "<script>",
            &script,
            "show(`../远/找.png`)</script>",
        ),
        (
            "脚本里的 JSON",
            &page,
            "<script>",
            &script,
            r#"x={"a":"..\/\u8fdc\/\u627e.png"}</script>"#,
        ),
        (
            "脚本里转义的引号",
            &page,
            "<script>",
            &script,
            r#"x="<img src=\"../远/找.png\">"</script>"#,
        ),
        (
            "注释之后",
            &page,
            "<!-- ",
            &words,
            "--><img src=../远/找.png>",
        ),
        (
            "字符串里有注释的开头",
            &page,
            "<script>",
            &script,
            "x='<!--'</script><img src=../远/找.png>",
        ),
        (
            "样式表",
            &Reading::Style,
            "@font-face{src:url(data:",
            &data,
            ")} .a{background:url(../远/找.png)}",
        ),
        (
            "样式表里只写引号的",
            &Reading::Style,
            "/* ",
            &words,
            "*/ .a{background:image-set('../远/找.png' 1x)}",
        ),
        (
            "笔记的链接",
            &Reading::Markdown,
            "```\n",
            &words,
            "```\n![](../远/找.png)",
        ),
        (
            "笔记里带空格的链接",
            &Reading::Markdown,
            "`<style>` ",
            &words,
            "![图](<../远 的/找.png>)",
        ),
        (
            "笔记之间的链接",
            &Reading::Markdown,
            "`<!--` ",
            &words,
            "![[../远/找.png|100]]",
        ),
        (
            "笔记末尾的定义",
            &Reading::Markdown,
            "",
            &words,
            "\n[图]: ../远/找.png\n",
        ),
        (
            "笔记里的标签",
            &Reading::Markdown,
            "`<style>` ",
            &words,
            "<img src=../远/找.png>",
        ),
        (
            "笔记里的样式",
            &Reading::Markdown,
            "<style>\n",
            &rules,
            ".a{background:url(../远/找.png)}\n</style>",
        ),
        (
            "声明了位置的 JSON",
            &model,
            r#"{"images":[{"uri":"data:"#,
            &data,
            r#""},{"uri":"..\/\u8FDC\/找.png"}]}"#,
        ),
        (
            "名字带引号的 JSON",
            &model,
            r#"{"images":[{"uri":"data:"#,
            &data,
            r#""},{"uri":"../远\"的\"/找.png"}]}"#,
        ),
    ];
    for (label, reading, front, filler, tail) in cases {
        for length in [0, SMALL / 2, 3 * SMALL + 7] {
            let text = [front, &filler.repeat(length / filler.len() + 1), tail].concat();
            let read = scanned(&text, reading);
            assert!(!read.references.is_empty(), "{label}，前面 {length} 字节");
            assert!(read
                .names
                .is_some_and(|names| names.contains(&hash_of("找.png"))));
        }
        // 断在引用里面的各处。
        for before in (0..tail.len() + 2).step_by(3) {
            let room = SMALL.saturating_sub(front.len() + before);
            let mut text = [front, &filler.repeat(room / filler.len())].concat();
            text.push_str(&" ".repeat(SMALL.saturating_sub(text.len() + before)));
            text.push_str(tail);
            text.push_str(&"\n字".repeat(SMALL / 4));
            let read = scanned(&text, reading);
            assert!(
                !read.references.is_empty(),
                "{label}，断在第 {before} 个字节"
            );
        }
    }
}

/// 不断开时写法也认得全。
#[test]
fn spellings_that_are_easy_to_miss() {
    let found = |text: &str, reading: &Reading| {
        let read = scanned(text, reading);
        !read.references.is_empty()
    };
    for text in [
        "<!--><img src='找.png'>",
        "没收尾的 <!-- <img src='找.png'>",
        "<?xml-stylesheet type='text/css' href='找.png'?><svg/>",
        "<meta http-equiv=refresh content='0; url=找.png'>",
        "<img src=找.png/>",
        r#"<script>x = "\u627e.png"</script>"#,
        "<script>x = '<img src=\"找.png\">'</script>",
        r"<script>x = 'a\/\u{627e}\x2epng'</script>",
        "<style>a{background:image-set('找.png' 1x)}</style>",
    ] {
        assert!(found(text, &Reading::Page), "{text}");
    }
    assert!(!found("<!-- <img src='找.png'> -->", &Reading::Page));
}

/// 按行写的格式只看开头一段，再大也算看全，只是放在一起的可能还有。
#[test]
fn line_formats_are_read_from_the_head_only() {
    let words = ReferenceSyntax::LineWords(vec!["mtllib".into()]);
    let reading = Reading::Declared(Arc::new(words));
    let line = "mtllib 找.png\n";
    let vertices = "v 0.1 0.2 0.3\n".repeat(SMALL / 7);
    let front = scanned(&[line, &vertices].concat(), &reading);
    assert_eq!(written(&front.references), ["找.png"]);
    assert!(front.unsure, "后面的没看");
    assert!(!scanned(line, &reading).unsure);
    let behind = scanned(&[&vertices, line].concat(), &reading);
    assert!(behind.references.is_empty() && behind.unsure);

    // 后面还有多少都不读。
    struct Endless(usize);
    impl std::io::Read for Endless {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            self.0 += buffer.len();
            assert!(self.0 <= SMALL, "多读了");
            buffer.fill(b'\n');
            Ok(buffer.len())
        }
    }
    let read = scan(Endless(0), &reading, SMALL, &looked(), &|| false);
    assert!(read.is_ok_and(|read| read.unsure));
}

/// 每一段之前都看一眼要不要停；边读边长大的读到上限为止。
#[test]
fn a_long_file_can_be_stopped_and_has_an_end() {
    let looks = std::cell::Cell::new(0);
    let stopped = || {
        looks.set(looks.get() + 1);
        looks.get() > 2
    };
    let endless = std::io::repeat(b' ');
    let read = scan(endless, &Reading::Page, SMALL, &looked(), &stopped);
    assert_eq!(read.err(), Some(Unread::Stopped));
    assert_eq!(looks.get(), 3);
}

/// 名字太多的不记名字，引用照留；指着要找的引用太多的算没看全。
#[test]
fn what_one_file_leaves_behind_is_bounded() {
    let looked = looked();
    let mut sifted = Sifted::new(&looked);
    let mut add = |text: &str| extract::page(text, &mut |one| sifted.add(one));
    add("<img src='找.png'>");
    for at in 0..=2 * MOST_NAMES {
        add(&format!("<img src={at}.png>"));
    }
    let read = sifted.done();
    assert!(read.names.is_none());
    assert_eq!(read.references.len(), 1);

    let folder = "夹".repeat(300);
    let links = (0..20_000).map(|at| format!("<img src='{folder}{at}/找.png'>"));
    let text: String = links.collect();
    let read = scan(text.as_bytes(), &Reading::Page, PIECE, &looked, &|| false);
    assert_eq!(read.err(), Some(Unread::TooLarge));
}
