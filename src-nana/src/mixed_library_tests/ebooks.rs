//! 混放验收里电子书的那一半：一套三本，格式各不相同（两本 EPUB、一本 FB2），旁边有一份带目录的 PDF 和一本加了密的书。

use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::path::Path;

use base64::Engine;

use super::manga::zipped;
use super::{Library, library_kind, names};
use crate::backend::services::repository::{
    EntryScope, FacetRequest, FileBrowserEntry, FileReadRequest, GroupRequest,
    ProgressRecordRequest, SmartFolderFilter,
};
use crate::book_text::{Contents, Flow, Leading, Place, Setting, Typeface, Typeset};

const FOLDER: &str = "电子书";
/// 一套里的三本：文件名、书名和封面的颜色。
const BOOKS: [(&str, &str, [u8; 3]); 3] = [
    ("a.epub", "潮汐邮局", [220, 40, 40]),
    ("b.epub", "雾中来信", [40, 220, 40]),
    ("c.fb2", "守灯的人", [40, 40, 220]),
];
const REPORT: &str = "观测报告.pdf";
const LOCKED: &str = "加密.epub";
const LINE: &str = "灯塔是在第三天夜里亮起来的。那天潮水退得很远，露出一整片平日看不见的礁石。";

fn path(name: &str) -> String {
    format!("{FOLDER}/{name}")
}

pub(super) fn write_samples(root: &Path) {
    let folder = root.join(FOLDER);
    fs::create_dir_all(&folder).expect("建文件夹");
    for (at, (name, title, color)) in BOOKS.iter().enumerate() {
        let bytes = if name.ends_with(".fb2") {
            fb2(title, at + 1, *color)
        } else {
            zipped(&epub(title, at + 1, *color))
        };
        fs::write(folder.join(name), bytes).expect("写书");
    }
    let mut locked = epub("锁着的书", 9, [9, 9, 9]);
    let rights = "<encryption xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\" \
        xmlns:enc=\"http://www.w3.org/2001/04/xmlenc#\"><enc:EncryptedData>\
        <enc:EncryptionMethod Algorithm=\"http://www.w3.org/2001/04/xmlenc#aes128-cbc\"/>\
        <enc:CipherData><enc:CipherReference URI=\"1.xhtml\"/></enc:CipherData>\
        </enc:EncryptedData></encryption>";
    locked.push(("META-INF/encryption.xml", rights.as_bytes().to_vec()));
    fs::write(folder.join(LOCKED), zipped(&locked)).expect("写加密的书");
    fs::write(folder.join(REPORT), pdf()).expect("写 PDF");
}

fn cover(color: [u8; 3]) -> Vec<u8> {
    let mut png = Cursor::new(Vec::new());
    image::RgbImage::from_pixel(60, 90, image::Rgb(color))
        .write_to(&mut png, image::ImageFormat::Png)
        .expect("画封面");
    png.into_inner()
}

/// 两章，每章四十段，带目录和封面。
fn epub(title: &str, volume: usize, color: [u8; 3]) -> Vec<(&'static str, Vec<u8>)> {
    let container = "<container xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\"><rootfiles>\
        <rootfile full-path=\"book.opf\" media-type=\"application/oebps-package+xml\"/></rootfiles></container>";
    let package = format!(
        "<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\">\
        <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>{title}</dc:title>\
        <dc:creator>林屿</dc:creator><dc:publisher>海雾文库</dc:publisher><dc:language>zh-CN</dc:language>\
        <dc:date>2021-04</dc:date><meta name=\"calibre:series\" content=\"海雾三部曲\"/>\
        <meta name=\"calibre:series_index\" content=\"{volume}\"/></metadata><manifest>\
        <item id=\"c\" href=\"cover.png\" media-type=\"image/png\" properties=\"cover-image\"/>\
        <item id=\"n\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\
        <item id=\"a\" href=\"1.xhtml\" media-type=\"application/xhtml+xml\"/>\
        <item id=\"b\" href=\"2.xhtml\" media-type=\"application/xhtml+xml\"/></manifest>\
        <spine><itemref idref=\"a\"/><itemref idref=\"b\"/></spine></package>"
    );
    let nav = "<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\"><body>\
        <nav epub:type=\"toc\"><ol><li><a href=\"1.xhtml\">退潮</a></li><li><a href=\"2.xhtml\">灯塔</a></li></ol>\
        </nav></body></html>";
    let chapter = |name: &str| {
        let body = format!("<p>{LINE}</p>").repeat(40);
        format!(
            "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><h1>{name}</h1>{body}</body></html>"
        )
        .into_bytes()
    };
    vec![
        ("mimetype", b"application/epub+zip".to_vec()),
        ("META-INF/container.xml", container.into()),
        ("book.opf", package.into_bytes()),
        ("nav.xhtml", nav.into()),
        ("1.xhtml", chapter("退潮")),
        ("2.xhtml", chapter("灯塔")),
        ("cover.png", cover(color)),
    ]
}

fn fb2(title: &str, volume: usize, color: [u8; 3]) -> Vec<u8> {
    let image = base64::engine::general_purpose::STANDARD.encode(cover(color));
    let body = format!("<p>{LINE}</p>").repeat(40);
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
        <FictionBook xmlns=\"http://www.gribuser.ru/xml/fictionbook/2.0\" xmlns:l=\"http://www.w3.org/1999/xlink\">\
        <description><title-info><author><nickname>林屿</nickname></author><book-title>{title}</book-title>\
        <coverpage><image l:href=\"#c.png\"/></coverpage><lang>zh</lang>\
        <sequence name=\"海雾三部曲\" number=\"{volume}\"/></title-info>\
        <publish-info><publisher>海雾文库</publisher></publish-info></description><body>\
        <section><title><p>退潮</p></title>{body}</section><section><title><p>灯塔</p></title>{body}</section>\
        </body><binary id=\"c.png\" content-type=\"image/png\">{image}</binary></FictionBook>"
    )
    .into_bytes()
}

/// 两页，第一页整页红，第二页整页蓝，目录两条。
fn pdf() -> Vec<u8> {
    let paint = |color: &str| {
        let stream = format!("{color} rg 0 0 200 300 re f");
        format!(
            "<< /Length {} >>\nstream\n{stream}\nendstream",
            stream.len()
        )
    };
    let page = |contents: u8| {
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Contents {contents} 0 R >>")
    };
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R /Outlines 7 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into(),
        page(5),
        page(6),
        paint("1 0 0"),
        paint("0 0 1"),
        "<< /Type /Outlines /First 8 0 R /Last 9 0 R /Count 2 >>".into(),
        "<< /Title (Tide) /Parent 7 0 R /Next 9 0 R /Dest [3 0 R /Fit] >>".into(),
        "<< /Title (Tower) /Parent 7 0 R /Prev 8 0 R /Dest [4 0 R /Fit] >>".into(),
        "<< /Title (Report) /Author (Station) >>".into(),
    ];
    let mut file = b"%PDF-1.4\n".to_vec();
    let mut starts = Vec::new();
    for (object, number) in objects.iter().zip(1..) {
        starts.push(file.len());
        file.extend_from_slice(format!("{number} 0 obj\n{object}\nendobj\n").as_bytes());
    }
    let table = file.len();
    let size = objects.len() + 1;
    file.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    for start in starts {
        file.extend_from_slice(format!("{start:010} 00000 n \n").as_bytes());
    }
    let tail =
        format!("trailer << /Size {size} /Root 1 0 R /Info 10 0 R >>\nstartxref\n{table}\n%%EOF\n");
    file.extend_from_slice(tail.as_bytes());
    file
}

/// 逐条走一遍。
pub(super) fn check(library: &Library) {
    let query = &library.services.repository_query;
    let repo_id = library.repo_id.clone();
    let listed: BTreeMap<String, FileBrowserEntry> = library.entries(FOLDER);
    let books = BOOKS.map(|(name, ..)| path(name));
    let file = |path: &str| FileReadRequest {
        repo_id: repo_id.clone(),
        path: path.into(),
    };

    // 1 识别：都算电子书，三本成一套，PDF 自己一本。
    for path in books.iter().chain([&path(REPORT), &path(LOCKED)]) {
        assert_eq!(listed[path].asset_kind.as_deref(), Some("ebook"), "{path}");
    }
    let id = |path: &str| listed[path].asset_id.clone().expect("素材编号");
    let set = query.list_group_members(repo_id.clone(), id(&books[1]));
    let set = set.expect("读一组").expect("成一套");
    assert_eq!(set.group.title, "海雾三部曲");
    let ordered: Vec<_> = set
        .members
        .iter()
        .map(|one| {
            (
                one.path.as_str(),
                one.title.as_str(),
                one.number,
                one.unit.as_deref(),
            )
        })
        .collect();
    let wanted: Vec<_> = books
        .iter()
        .zip(BOOKS)
        .zip(1..)
        .map(|((path, (_, title, _)), number)| (path.as_str(), title, Some(number), Some("本")))
        .collect();
    assert_eq!(ordered, wanted);

    // 2 缩略图：书里的封面，PDF 是第一页。
    let report = path(REPORT);
    for (path, color) in books
        .iter()
        .zip(BOOKS.map(|(_, _, color)| color))
        .chain([(&report, [255, 0, 0])])
    {
        let made = library.thumbnail(path);
        let made = made.unwrap_or_else(|| panic!("{path} 没有缩略图"));
        let cover = image::open(made).expect("读得出").to_rgb8();
        let dot = cover.get_pixel(cover.width() / 2, cover.height() / 2);
        let near = dot
            .0
            .iter()
            .zip(color)
            .all(|(have, want)| have.abs_diff(want) < 40);
        assert!(near, "{path} {dot:?} {color:?}");
    }

    // 3 信息：放进来就有。
    for (path, (_, title, _)) in books.iter().zip(BOOKS) {
        let metadata = &listed[path].metadata;
        assert_eq!(metadata["title"], title, "{path}");
        assert_eq!(metadata["author"], "林屿", "{path}");
        assert_eq!(metadata["publisher"], "海雾文库", "{path}");
        assert!(metadata["wordCount"].as_u64() > Some(1_000), "{path}");
    }
    assert_eq!(listed[&report].metadata["pageCount"].as_u64(), Some(2));

    // 4 视图和筛选：用 `library-ebook` 清单里声明的那些。
    let declared = library_kind("library-ebook");
    let scope = || EntryScope {
        repo_id: repo_id.clone(),
        filter: SmartFolderFilter {
            asset_kinds: Some(vec!["ebook".into()]),
            ..Default::default()
        },
        extensions: None,
    };
    for (id, label) in [("series", "海雾三部曲"), ("authors", "林屿")] {
        let views = declared["views"].as_array().expect("声明的视图");
        let view = views.iter().find(|view| view["id"] == id).expect("视图");
        let found = query.load_groups(GroupRequest {
            scope: scope(),
            group_by: names(&view["groupBy"]),
            subtitle: names(&view["subtitle"]),
            ..Default::default()
        });
        let groups = found.expect("分组视图").groups;
        assert!(groups.iter().any(|group| group.label == label), "{id}");
    }
    let facets = query
        .load_facets(FacetRequest {
            scope: scope(),
            fields: names(&declared["facets"]),
            limit: None,
        })
        .expect("筛选项");
    for key in ["author", "publisher", "language", "series"] {
        let facet = facets.facets.iter().find(|facet| facet.key == key);
        assert!(facet.is_some_and(|facet| !facet.values.is_empty()), "{key}");
    }

    // 5 预览：文字书读得全、排得出、目录指得到；PDF 两页两条目录；加密的说明原因。
    for path in &books {
        let contents = contents(library, file(path));
        let marks = contents.outline.iter().map(|one| one.title.as_str());
        assert_eq!(marks.collect::<Vec<_>>(), ["退潮", "灯塔"], "{path}");
        let tower = Place {
            section: contents.outline[1].section,
            block: contents.outline[1].block,
            char: 0,
        };
        let typeset = Typeset::new(contents.into(), setting(16.0));
        let (page, _) = typeset.find(tower);
        assert!(page > 2 && page < typeset.sizes().len(), "{path} {page}");
        // 6 进度的一半：换了字号还找得到同一段。
        let again = typeset.contents().clone();
        let bigger = Typeset::new(again, setting(24.0));
        assert!(bigger.find(tower).0 > page, "{path}");
        assert_eq!(bigger.place(bigger.find(tower).0, 0.0), tower, "{path}");
    }
    let pages = query.list_book_pages(file(&report), false).expect("列页");
    let marks = pages
        .outline
        .iter()
        .map(|one| (one.title.as_str(), one.page));
    assert_eq!(marks.collect::<Vec<_>>(), [("Tide", 0), ("Tower", 1)]);
    let taken = query.read_book_pages(file(&report), &[1], 300, false);
    let page = taken[0].1.as_ref().expect("画得出第二页");
    let dot = *page.image.to_rgb8().get_pixel(20, 20);
    assert!(dot[2] > 200 && dot[0] < 50, "{dot:?}");
    let refused = query.open_text_book(file(&path(LOCKED)), false);
    let reason = refused.expect_err("加密的打不开");
    assert!(
        reason.contains("加密") || reason.contains("DRM"),
        "{reason}"
    );

    // 6 进度：看到一半进「继续」，读完就不在了。
    let mut progress = ProgressRecordRequest {
        repo_id: repo_id.clone(),
        asset_id: id(&books[0]),
        percent: 50.0,
        position_ms: None,
        duration_ms: None,
        position_label: Some(Place::default().label()),
        finished: false,
    };
    let reading = || {
        let list = query.list_continue_entries(repo_id.clone());
        let mut list = list.expect("「继续」列表").into_iter();
        list.any(|item| item.entry.path == books[0])
    };
    query.record_progress(progress.clone()).expect("记进度");
    assert!(reading());
    progress.finished = true;
    progress.percent = 100.0;
    query.record_progress(progress).expect("记读完");
    assert!(!reading(), "读完了还在「继续」里");
}

fn setting(size: f32) -> Setting {
    Setting {
        face: Typeface::Serif,
        size,
        leading: Leading::Normal,
        flow: Flow::Spread,
        page: (416.0, 576.0),
    }
}

/// 和阅读页打开一本书走同样几个请求。
fn contents(library: &Library, file: FileReadRequest) -> Contents {
    let query = &library.services.repository_query;
    let book = query.open_text_book(file.clone(), false).expect("打开");
    let sections = (0..book.sections.len())
        .map(|section| {
            query
                .read_text_section(file.clone(), section)
                .expect("读一节")
        })
        .collect();
    Contents::new(book, sections, None).expect("有字")
}
