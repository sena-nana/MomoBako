//! 用现造的小书走一遍每种格式。两本 MOBI 是用 calibre 从同一份自己写的短文转出来的，放在 `samples/`。

use std::io::Write;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use momobako_mutsuki_plugin_sdk::candidates::batch_request;
use momobako_mutsuki_plugin_sdk::PluginCallEnvelope;
use serde_json::{json, Value};

use crate::handle_call;

/// 一个测试一个文件夹，结束时删掉。
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("momobako-ebook-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("temp dir");
        Self(root)
    }

    fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).expect("sample");
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn call(method: &str, path: &Path, more: Value) -> Result<Value, String> {
    let mut payload = json!({ "absolutePath": path });
    let fields = payload.as_object_mut().expect("payload");
    fields.extend(more.as_object().expect("fields").clone());
    handle_call(PluginCallEnvelope {
        method: method.into(),
        payload,
        runtime: Default::default(),
    })
}

fn fields(path: &Path) -> Value {
    let mut request = batch_request([("书架/a", path)]);
    request.method = "metadata.defaults.batch".into();
    let extension = path.extension().and_then(|text| text.to_str());
    request.payload["entries"][0]["extension"] = json!(extension);
    handle_call(request).expect("batch")
}

/// 每一节的字，一段一行。
fn words(path: &Path) -> Vec<String> {
    let book = call("text.open", path, json!({})).expect("open");
    let sections = book["sections"].as_array().expect("sections").len();
    let read = |section| {
        let part = call("text.read", path, json!({ "section": section })).expect("read");
        let blocks = part["blocks"].as_array().expect("blocks").clone();
        let lines = blocks.iter().map(|block| {
            let spans = block["spans"].as_array().cloned().unwrap_or_default();
            let text = spans.iter().filter_map(|span| span["text"].as_str());
            text.collect::<String>()
        });
        lines.collect::<Vec<_>>().join("\n")
    };
    (0..sections).map(read).collect()
}

fn outline(book: &Value, place: &str) -> Vec<(String, u64, u64)> {
    let items = book["outline"].as_array().expect("outline");
    let item = |item: &Value| {
        Some((
            item["title"].as_str()?.to_string(),
            item["level"].as_u64()?,
            item[place].as_u64()?,
        ))
    };
    items.iter().filter_map(item).collect()
}

fn pack(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file(*name, options).expect("entry");
        writer.write_all(bytes).expect("entry body");
    }
    writer.finish().expect("zip").into_inner()
}

/// 一个像素的 PNG。
fn picture() -> Vec<u8> {
    let text = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .expect("png")
}

const CONTAINER: &str = r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>
<rootfile full-path="OPS/book.opf" media-type="application/oebps-package+xml"/>
</rootfiles></container>"#;
const PACKAGE: &str = r##"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier>urn:uuid:12345678-1234-1234-1234-123456789012</dc:identifier>
<dc:identifier>urn:isbn:978-7-02-000220-7</dc:identifier>
<dc:title>红楼梦
  上册</dc:title><dc:creator>曹雪芹</dc:creator><dc:creator>高鹗</dc:creator>
<dc:language>zh-CN</dc:language><dc:date>2008-07-01T00:00:00+00:00</dc:date>
<meta name="calibre:series" content="四大名著"/><meta name="calibre:series_index" content="1.0"/>
<meta name="cover" content="c"/>
</metadata><manifest>
<item id="a" href="one.xhtml" media-type="application/xhtml+xml"/>
<item id="b" href="text/two.xhtml" media-type="application/xhtml+xml"/>
<item id="c" href="pic/c.png" media-type="image/png"/>
<item id="n" href="nav.xhtml" properties="nav" media-type="application/xhtml+xml"/>
<item id="s" href="look.css" media-type="text/css"/>
</manifest><spine><itemref idref="a"/><itemref idref="b"/></spine></package>"##;

#[test]
fn an_epub_opens_with_its_facts_contents_and_text() {
    let folder = Folder::new("epub");
    let nav = br#"<html xmlns:epub="http://www.idpf.org/2007/ops"><nav epub:type="toc"><ol>
<li><a href="one.xhtml">first</a><ol><li><a href="text/two.xhtml#here">second</a></li></ol></li></ol></nav></html>"#;
    let one = "<html><head><link rel='stylesheet' href='look.css'/></head><body><h1>第一回</h1>\
<p>此开卷第一回也。<b>作者自云</b>。</p><p class='mid'>＊</p></body></html>";
    let two =
        "<html><body><p>上文。</p><p id='here'>用<ruby>通灵<rt>tōnglíng</rt></ruby>之说。</p>\
<img src='../pic/c.png'/></body></html>";
    let file = folder.put(
        "a.epub",
        &pack(&[
            ("META-INF/container.xml", CONTAINER.as_bytes()),
            ("OPS/book.opf", PACKAGE.as_bytes()),
            ("OPS/nav.xhtml", nav),
            ("OPS/look.css", b".mid { text-align: center }"),
            ("OPS/one.xhtml", one.as_bytes()),
            ("OPS/text/two.xhtml", two.as_bytes()),
            ("OPS/pic/c.png", &picture()),
        ]),
    );
    assert_eq!(
        fields(&file)["defaultsByPath"]["书架/a"],
        json!({
            "title": "红楼梦 上册", "author": "曹雪芹、高鹗", "language": "zh-CN",
            "isbn": "9787020002207", "series": "四大名著", "volumeNumber": 1,
            "publishedAt": "2008-07-01", "wordCount": 26,
        })
    );
    let book = call("text.open", &file, json!({})).expect("open");
    assert_eq!(
        outline(&book, "section"),
        [("first".into(), 1, 0), ("second".into(), 2, 1)]
    );
    assert_eq!(outline(&book, "block")[1].2, 1);
    assert_eq!(
        words(&file),
        [
            "第一回\n此开卷第一回也。作者自云。\n＊",
            "上文。\n用通灵之说。\n"
        ]
    );
    let first = call("text.read", &file, json!({ "section": 0 })).expect("read");
    assert_eq!(
        first["blocks"][1]["spans"][1],
        json!({ "text": "作者自云", "bold": true })
    );
    assert_eq!(first["blocks"][2]["align"], "center");
    let second = call("text.read", &file, json!({ "section": 1 })).expect("read");
    assert_eq!(second["blocks"][1]["spans"][1]["ruby"], "tōnglíng");
    // 封面和插图照名字取出来，不在书里的说没有。
    let output = folder.0.join("out");
    let take = |name: &str| {
        call(
            "text.file",
            &file,
            json!({ "name": name, "outputPath": output }),
        )
    };
    let name = book["cover"].as_str().expect("cover");
    assert_eq!(second["blocks"][2]["picture"]["name"], name);
    take(name).expect("cover file");
    assert_eq!(std::fs::read(&output).expect("cover bytes"), picture());
    assert!(take("../look.css").is_err());
    assert!(call("text.read", &file, json!({ "section": 9 })).is_err());
}

#[test]
fn broken_and_protected_epubs_say_why() {
    let folder = Folder::new("bad");
    let bare = folder.put(
        "b.epub",
        &pack(&[("META-INF/container.xml", CONTAINER.as_bytes())]),
    );
    let junk = folder.put("c.epub", b"not a book");
    for file in [&bare, &junk] {
        assert!(call("text.open", file, json!({})).is_err());
        assert!(fields(file)["defaultsByPath"].get("书架/a").is_none());
    }
    let locked = r#"<encryption xmlns:e="http://www.w3.org/2001/04/xmlenc#"><e:EncryptedData>
<e:EncryptionMethod Algorithm="http://www.w3.org/2001/04/xmlenc#aes128-cbc"/>
<e:CipherData><e:CipherReference URI="OPS/one.xhtml"/></e:CipherData></e:EncryptedData></encryption>"#;
    let locked = folder.put(
        "d.epub",
        &pack(&[
            ("META-INF/container.xml", CONTAINER.as_bytes()),
            ("META-INF/encryption.xml", locked.as_bytes()),
            ("OPS/book.opf", PACKAGE.as_bytes()),
            ("OPS/one.xhtml", b"\x01\x02"),
        ]),
    );
    let error = call("text.open", &locked, json!({})).expect_err("protected");
    assert!(error.contains("DRM"), "{error}");
}

/// 只有一章的书，正文是 `body`。
fn one_chapter(style: &str, body: &str) -> Vec<u8> {
    let package = r#"<package xmlns="http://www.idpf.org/2007/opf"><manifest>
<item id="s" href="s.css" media-type="text/css"/>
<item id="a" href="a.xhtml" media-type="application/xhtml+xml"/></manifest>
<spine><itemref idref="a"/></spine></package>"#;
    let chapter = format!("<html><body>{body}</body></html>");
    pack(&[
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        ("OPS/book.opf", package.as_bytes()),
        ("OPS/s.css", style.as_bytes()),
        ("OPS/a.xhtml", chapter.as_bytes()),
    ])
}

/// 整章只用换行分段的，连着两个换行是一段；一大段切开，字一个不少。
#[test]
fn line_breaks_make_paragraphs_and_long_ones_are_cut() {
    let folder = Folder::new("breaks");
    let body = "<div>第一段<br/><br/>第二段<br/>接着<br/><br/><br/>第三段</div>";
    let file = folder.put("a.epub", &one_chapter("", body));
    assert_eq!(words(&file), ["第一段\n第二段\n接着\n第三段"]);
    let blocks = call("text.read", &file, json!({ "section": 0 })).expect("read");
    assert_eq!(blocks["blocks"].as_array().map(Vec::len), Some(3));

    let line = "潮水退得很远。".repeat(3_000);
    let file = folder.put("b.epub", &one_chapter("", &format!("<p>{line}</p>")));
    let blocks = call("text.read", &file, json!({ "section": 0 })).expect("read");
    let texts = blocks["blocks"].as_array().expect("blocks").iter();
    let texts = texts.map(|block| block["spans"][0]["text"].as_str().expect("text"));
    let texts = texts.collect::<Vec<_>>();
    assert!(texts.len() > 5, "{}", texts.len());
    assert!(texts.iter().all(|text| text.ends_with('。')));
    assert_eq!(texts.concat(), line);

    // 很多小截拼成的一段也切得开；夹着斜体的长句不从词中间断。
    let ruby = "<ruby>潮<rt>ch</rt></ruby>".repeat(9_000);
    let words = format!("{} <i>italic</i> word", "a".repeat(3_998));
    let body = format!("<p>{ruby}</p><p>{words}</p>");
    let file = folder.put("c.epub", &one_chapter("", &body));
    let blocks = call("text.read", &file, json!({ "section": 0 })).expect("read");
    let blocks = blocks["blocks"].as_array().expect("blocks");
    let counts = blocks[..3]
        .iter()
        .map(|block| block["spans"].as_array().map(Vec::len));
    assert_eq!(
        counts.collect::<Vec<_>>(),
        [Some(4_000), Some(4_000), Some(1_000)]
    );
    assert_eq!(blocks[4]["spans"][0]["text"], "italic");
}

/// 后写的 `display` 盖过先写的；给打印和 Kindle 旧机器的那些不认。
#[test]
fn hiding_rules_follow_their_order_and_medium() {
    let folder = Folder::new("hidden");
    let style = ".kf8{display:block} .mobi{display:none} .shown{display:none} .shown{display:block}
@media amzn-mobi{.kf8{display:none} .mobi{display:block}} @media print{.kf8{display:none}}
@media not amzn-mobi{.late{display:none}}";
    let body = r#"<p class="kf8">新的</p><p class="mobi">旧的</p><p class="shown">看得见</p><p class="late">没有</p>"#;
    let file = folder.put("a.epub", &one_chapter(style, body));
    assert_eq!(words(&file), ["新的\n看得见"]);
}

/// `</rt>` 可以不写，后面的字还是正文。
#[test]
fn an_unclosed_reading_ends_with_its_ruby() {
    let folder = Folder::new("ruby");
    let body = "<p><ruby>漢<rt>かん</ruby>の本文</p><p><ruby>字<rt>じ</p><p>次の段</p>";
    let file = folder.put("a.epub", &one_chapter("", body));
    assert_eq!(words(&file), ["漢の本文\n字\n次の段"]);
}

/// 压得很小、展开成几百万段的书不拆到底，说明原因。
#[test]
fn a_book_that_unfolds_without_end_is_refused() {
    let folder = Folder::new("bomb");
    let file = folder.put("a.epub", &one_chapter("", &"<p>a</p>".repeat(3_000_000)));
    let error = call("text.open", &file, json!({})).expect_err("refused");
    assert!(error.contains("太多"), "{error}");
}

/// 两代 MOBI 读出来一样；有保护的不开。
#[test]
fn both_generations_of_mobi_open() {
    let folder = Folder::new("mobi");
    let old = include_bytes!("../samples/old.mobi");
    let both = include_bytes!("../samples/both.mobi");
    for (name, bytes) in [("old.mobi", &old[..]), ("both.azw3", &both[..])] {
        let file = folder.put(name, bytes);
        let book = call("text.open", &file, json!({})).expect("open");
        let titles = outline(&book, "section");
        let titles = titles
            .iter()
            .map(|(title, _, section)| (title.as_str(), *section));
        assert_eq!(
            titles.collect::<Vec<_>>(),
            [("第一章 退潮", 0), ("第二章 登记簿", 1), ("秋天", 2)],
            "{name}"
        );
        let words = words(&file);
        assert!(
            words[0].contains("那天潮水退得很远，露出一整片平日看不见的礁石。"),
            "{name}"
        );
        assert_eq!(words[2], "秋天\n那一年秋天经手的信有四百多封。", "{name}");
        let known = &fields(&file)["defaultsByPath"]["书架/a"];
        assert_eq!(known["title"], "潮汐邮局");
        assert_eq!(known["isbn"], "9787020002207");
        let cover = json!({ "name": book["cover"], "outputPath": folder.0.join("out") });
        call("text.file", &file, cover).expect("cover");
    }
    let mut locked = old.to_vec();
    let first = u32::from_be_bytes(locked[78..82].try_into().expect("start")) as usize;
    locked[first + 13] = 2;
    let locked = folder.put("locked.mobi", &locked);
    let error = call("text.open", &locked, json!({})).expect_err("protected");
    assert!(error.contains("DRM"), "{error}");
    // 切掉后半截的报错，不崩。
    for size in (0..old.len()).step_by(977) {
        let _ = call(
            "text.open",
            &folder.put("cut.mobi", &old[..size]),
            json!({}),
        );
        let _ = call(
            "text.open",
            &folder.put("cut.azw3", &both[..size]),
            json!({}),
        );
    }
}

#[test]
fn an_fb2_opens_plain_or_zipped() {
    let folder = Folder::new("fb2");
    let picture = base64::engine::general_purpose::STANDARD.encode(picture());
    let text = format!(
        r##"<?xml version="1.0" encoding="utf-8"?>
<FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0" xmlns:l="http://www.w3.org/1999/xlink">
<description><title-info><author><first-name>安东</first-name><last-name>契诃夫</last-name></author>
<book-title>海鸥</book-title><lang>ru</lang><coverpage><image l:href="#c.png"/></coverpage>
<sequence name="戏剧集" number="2"/></title-info>
<publish-info><publisher>人民文学</publisher><year>1998</year></publish-info></description>
<body><section><title><p>第一幕</p></title><p>花园的一部分。</p><image l:href="#c.png"/></section>
<section><title><p>第二幕</p></title><p>槌球场。</p></section></body>
<binary id="c.png" content-type="image/png">{picture}</binary></FictionBook>"##
    );
    let plain = folder.put("a.fb2", text.as_bytes());
    let zipped = folder.put("a.fbz", &pack(&[("a.fb2", text.as_bytes())]));
    for file in [plain, zipped] {
        let book = call("text.open", &file, json!({})).expect("open");
        assert_eq!(
            outline(&book, "section"),
            [("第一幕".into(), 1, 0), ("第二幕".into(), 1, 1)]
        );
        assert_eq!(words(&file)[1], "第二幕\n槌球场。");
        assert_eq!(book["cover"], "c.png");
        let known = &fields(&file)["defaultsByPath"]["书架/a"];
        assert_eq!(known["title"], "海鸥");
        assert_eq!(known["author"], "安东 契诃夫");
        assert_eq!(known["series"], "戏剧集");
        assert_eq!(known["volumeNumber"], 2);
        assert_eq!(known["publisher"], "人民文学");
        let output = folder.0.join("out");
        call(
            "text.file",
            &file,
            json!({ "name": "c.png", "outputPath": output }),
        )
        .expect("file");
        assert_eq!(std::fs::read(&output).expect("bytes"), self::picture());
    }
}

/// 三页的 PDF：第二页横着，目录两层，一条指着页，一条走名字。
fn pdf() -> Vec<u8> {
    let objects = [
        "<</Type/Catalog/Pages 2 0 R/Outlines 6 0 R/ViewerPreferences<</Direction/R2L>>\
         /Names<</Dests<</Names[(two) 10 0 R]>>>>>>",
        "<</Type/Pages/Kids[3 0 R 4 0 R 5 0 R]/Count 3>>",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 200]/Contents 9 0 R>>",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 200]>>",
        "<</First 7 0 R/Last 7 0 R/Count 2>>",
        "<</Title<FEFF6F6E6C50>/Parent 6 0 R/First 8 0 R/Last 8 0 R/Dest[3 0 R/Fit]>>",
        // 指回自己，读目录的不能绕圈。
        "<</Title(Tables)/Parent 7 0 R/Next 7 0 R/A<</S/GoTo/D(two)>>>>",
        "<</Length 24>>stream\n1 0 0 rg 0 100 100 100 re f\nendstream",
        "<</D[4 0 R/XYZ 0 0 0]>>",
        "<</Title<FEFF6F6E6C50>/Author(Lin)/Subject(ISBN 9787020002207)>>",
    ];
    let mut text = b"%PDF-1.7\n".to_vec();
    let mut starts = Vec::new();
    for (at, object) in objects.iter().enumerate() {
        starts.push(text.len());
        let object = object.replace("/Length 24", "/Length 28");
        text.extend(format!("{} 0 obj\n{object}\nendobj\n", at + 1).bytes());
    }
    let table = text.len();
    text.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for start in starts {
        text.extend(format!("{start:010} 00000 n \n").bytes());
    }
    let size = objects.len() + 1;
    text.extend(
        format!("trailer<</Size {size}/Root 1 0 R/Info 11 0 R>>\nstartxref\n{table}\n%%EOF")
            .bytes(),
    );
    text
}

/// 一张 24 位 BMP 的宽、高和左上角的颜色。
fn drawn(path: &Path) -> (u32, u32, [u8; 3]) {
    let bytes = std::fs::read(path).expect("picture");
    let number = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().expect("number"));
    let (width, height) = (number(18), number(22));
    let top = 54 + (width as usize * 3).next_multiple_of(4) * (height as usize - 1);
    (width, height, [bytes[top + 2], bytes[top + 1], bytes[top]])
}

#[test]
fn a_pdf_lists_its_contents_and_draws_at_the_size_asked_for() {
    let folder = Folder::new("pdf");
    let file = folder.put("a.pdf", &pdf());
    let book = call("book.list", &file, json!({})).expect("list");
    assert_eq!(book["pages"].as_array().map(Vec::len), Some(3));
    assert_eq!(book["pages"][1]["width"], 4096);
    assert_eq!(book["pages"][1]["height"], 2048);
    assert_eq!(book["direction"], "rtl");
    assert_eq!(
        outline(&book, "page"),
        [("潮汐".into(), 1, 0), ("Tables".into(), 2, 1)]
    );
    let outputs = [0, 1, 7].map(
        |index| json!({ "index": index, "outputPath": folder.0.join(format!("{index}.bmp")) }),
    );
    let more = json!({ "outputs": outputs, "maxEdge": 300 });
    let pages = call("book.extract", &file, more).expect("draw");
    assert!(pages["pages"][2]["error"].is_string());
    assert_eq!(drawn(&folder.0.join("0.bmp")), (150, 300, [255, 0, 0]));
    assert_eq!(drawn(&folder.0.join("1.bmp")), (300, 150, [255, 255, 255]));
    let known = &fields(&file)["defaultsByPath"]["书架/a"];
    assert_eq!(known["title"], "潮汐");
    assert_eq!(known["author"], "Lin");
    assert_eq!(known["isbn"], "9787020002207");
    assert_eq!(known["pageCount"], 3);
    let junk = folder.put("b.pdf", b"not a book");
    assert!(call("book.list", &junk, json!({})).is_err());
}

#[test]
fn a_djvu_lists_and_draws() {
    use djvu_rs::djvu_document::DjVuBookmark;
    let folder = Folder::new("djvu");
    let page = |width, height| {
        let mut ink = djvu_rs::Bitmap::new(width, height);
        for y in 0..height / 2 {
            for x in 0..width {
                ink.set(x, y, true);
            }
        }
        djvu_rs::djvu_encode::PageEncoder::from_bitmap(&ink)
            .encode()
            .expect("page")
    };
    let book = djvu_rs::djvm::merge(&[&page(60, 80), &page(80, 60)]).expect("merge");
    let mut book = djvu_rs::djvu_mut::DjVuDocumentMut::from_bytes(&book).expect("edit");
    let mark = |title: &str, url: &str, children| DjVuBookmark {
        title: title.into(),
        url: url.into(),
        children,
    };
    let second = mark("二", "#2", Vec::new());
    book.set_bookmarks(&[mark("一", "#1", vec![second])])
        .expect("bookmarks");
    let file = folder.put("a.djvu", &book.into_bytes());
    let list = call("book.list", &file, json!({})).expect("list");
    assert_eq!(
        list["pages"][0],
        json!({ "name": "page.bmp", "width": 60, "height": 80 })
    );
    assert_eq!(
        outline(&list, "page"),
        [("一".into(), 1, 0), ("二".into(), 2, 1)]
    );
    let output = folder.0.join("1.bmp");
    let outputs = json!([{ "index": 1, "outputPath": output }]);
    call(
        "book.extract",
        &file,
        json!({ "outputs": outputs, "maxEdge": 40 }),
    )
    .expect("draw");
    assert_eq!(drawn(&output), (40, 30, [0, 0, 0]));
    assert_eq!(fields(&file)["defaultsByPath"]["书架/a"]["pageCount"], 2);
}

/// 读过的（有页数或字数）不再读，别的格式不碰。
#[test]
fn known_files_are_not_read_again() {
    let folder = Folder::new("known");
    let read = |name: &str, metadata: Value| {
        let file = folder.put(name, &pdf());
        let mut request = batch_request([("a", file.as_path())]);
        request.method = "metadata.defaults.batch".into();
        let extension = file.extension().and_then(|text| text.to_str());
        request.payload["entries"][0]["extension"] = json!(extension);
        request.payload["entries"][0]["metadata"] = metadata;
        let answer = handle_call(request).expect("batch");
        answer["defaultsByPath"].get("a").is_some()
    };
    assert!(read("a.pdf", json!({})));
    assert!(!read("a.pdf", json!({ "pageCount": 3 })));
    assert!(!read("a.pdf", json!({ "wordCount": 3 })));
    assert!(!read("a.txt", json!({})));
}
