//! 取页插件从清单到封面和翻页的整条路径，用真的子进程。

use serde_json::json;

use super::image_decoder_tests::{picture, Library};
use super::ui_call_tests::manifest;
use super::*;
use crate::app::repository::RepositoryQueryService;
use crate::services::repository::{FileReadRequest, MetadataUpdateRequest};

/// 声明了取页的假插件清单。
fn reader() -> Value {
    let mut manifest = manifest(&["readRepository"], Value::Null);
    manifest["contributes"] = json!({ "pageReader": {
        "listAction": "book.list",
        "extractAction": "book.extract",
        "extensions": [".CBQ"],
        "archives": ["pak"],
    } });
    manifest
}

fn library(label: &str, books: &[(&str, &str)]) -> Library {
    let picture = picture();
    let mut files: Vec<(&str, &[u8])> = vec![("p.png", &picture)];
    files.extend(books.iter().map(|(name, text)| (*name, text.as_bytes())));
    Library::with_plugin(label, &reader(), &files)
}

fn request(library: &Library, path: &str) -> FileReadRequest {
    FileReadRequest {
        repo_id: library.fixture.repo_id.clone(),
        path: path.to_string(),
    }
}

/// 每一页成没成；没成的是原因。
fn read(library: &Library, path: &str, indexes: &[usize]) -> Vec<(usize, Result<u32, String>)> {
    read_again(library, path, indexes, false)
}

fn read_again(
    library: &Library,
    path: &str,
    indexes: &[usize],
    retry: bool,
) -> Vec<(usize, Result<u32, String>)> {
    RepositoryQueryService::new(library.fixture.runtime.clone())
        .read_book_pages(request(library, path), indexes, 8192, retry)
        .into_iter()
        .map(|(index, page)| (index, page.map(|page| page.width)))
        .collect()
}

fn list(library: &Library, path: &str, retry: bool) -> Result<BookPages, String> {
    RepositoryQueryService::new(library.fixture.runtime.clone())
        .list_book_pages(request(library, path), retry)
}

/// 正在读的书留在临时目录里的文件夹。
fn folders(library: &Library) -> usize {
    let root = library.fixture.runtime.service_root();
    let folder = plugin_data_dir(&root, "user.ui-sample").join("pages");
    fs::read_dir(folder).map_or(0, |folders| folders.count())
}

#[test]
fn pages_are_taken_once_and_kept_while_the_book_is_open() {
    let library = library(
        "pages-good",
        &[
            ("a.cbq", "p.png\n!p.png\np.png\np.png"),
            ("b.cbq", "p.png"),
            ("c.cbq", "p.png"),
        ],
    );
    let book = list(&library, "a.cbq", false).unwrap();
    assert_eq!(book.pages.len(), 4);
    assert_eq!(book.pages[0].width, Some(400));
    assert_eq!(book.outline.len(), 1, "指到书外面的不要");
    assert_eq!(book.direction.as_deref(), Some("ltr"));

    let bad = Err("这一页坏了".to_string());
    assert_eq!(
        read(&library, "a.cbq", &[2, 1, 9]),
        [(2, Ok(400)), (1, bad.clone())],
        "照要的次序交回，超出页数的不算"
    );
    assert_eq!(read(&library, "a.cbq", &[1, 2, 3]).len(), 3);
    assert_eq!(library.calls(), ["list a.cbq", "1,2 a.cbq", "3 a.cbq"]);

    // 第三本打开时扔掉最早的一本，它的临时文件也没了。
    read(&library, "b.cbq", &[0]);
    assert_eq!(folders(&library), 2);
    read(&library, "c.cbq", &[0]);
    assert_eq!(folders(&library), 2);
    read(&library, "a.cbq", &[2]);
    assert_eq!(library.calls().last().unwrap(), "2 a.cbq");

    // 文件换过以后重新打开。
    fs::write(library.folder.join("a.cbq"), "p.png\np.png").unwrap();
    assert_eq!(list(&library, "a.cbq", false).unwrap().pages.len(), 2);
    assert_eq!(folders(&library), 2);
}

/// 现画的页照要的大小画，要得更大时再画，画过更大的接着用；宽高说的是最大能画多大。
#[test]
fn a_scalable_page_is_drawn_again_only_when_wanted_larger() {
    let mut manifest = reader();
    manifest["contributes"]["pageReader"]["scalable"] = json!(true);
    let picture = picture();
    let files: [(&str, &[u8]); 2] = [("p.png", &picture), ("a.cbq", b"p.png\n!p.png")];
    let library = Library::with_plugin("pages-drawn", &manifest, &files);
    let query = RepositoryQueryService::new(library.fixture.runtime.clone());
    let draw = |edge| {
        let mut pages = query.read_book_pages(request(&library, "a.cbq"), &[0, 1], edge, false);
        let page = pages.remove(0).1.unwrap();
        (page.width, page.height)
    };
    assert_eq!([200, 100, 300, 9000, 9000].map(draw), [(400, 300); 5]);
    let calls = ["list a.cbq", "0,1@200 a.cbq", "0@300 a.cbq", "0@9000 a.cbq"];
    assert_eq!(library.calls(), calls);
}

/// 没成的页只在要求重试时再取，取好的那些不重取。
#[test]
fn a_page_that_failed_is_taken_again_only_on_retry() {
    let library = library("pages-again", &[("a.cbq", "p.png\n!p.png")]);
    read(&library, "a.cbq", &[0, 1]);
    read(&library, "a.cbq", &[0, 1]);
    assert_eq!(library.calls(), ["list a.cbq", "0,1 a.cbq"]);
    let pages = read_again(&library, "a.cbq", &[0, 1], true);
    assert!(pages[0].1.is_ok() && pages[1].1.is_err(), "{pages:?}");
    assert_eq!(library.calls().last().unwrap(), "1 a.cbq");
}

#[test]
fn a_book_that_cannot_be_opened_is_asked_again_only_on_retry() {
    let library = library("pages-empty", &[("a.cbq", "")]);
    let error = list(&library, "a.cbq", false).unwrap_err();
    assert!(error.contains("没有能看的页"), "{error}");
    let error = list(&library, "a.cbq", false).unwrap_err();
    assert!(error.contains("没有再试"), "{error}");
    assert_eq!(library.calls().len(), 1);
    assert!(list(&library, "a.cbq", true).is_err());
    assert_eq!(library.calls().len(), 2);
}

/// 封面是第一页。普通压缩包只有写着页数时才当书，没写的不问插件。
#[test]
fn the_cover_is_the_first_page() {
    let library = library(
        "pages-cover",
        &[("a.cbq", "p.png\n!x"), ("plain.pak", "p.png")],
    );
    let cover = library.thumbnail("a.cbq", "ensure").unwrap().unwrap();
    assert_eq!(image::image_dimensions(cover).unwrap(), (256, 192));
    assert_eq!(library.calls(), ["0 a.cbq"]);
    assert_eq!(folders(&library), 0, "封面用完就删");

    assert!(plugin_reads_pages("CBQ", false));
    assert!(plugin_reads_pages("pak", true) && !plugin_reads_pages("pak", false));
    assert_eq!(library.thumbnail("plain.pak", "ensure"), Ok(None));
    assert_eq!(library.calls().len(), 1);
    count_pages(&library, "plain.pak");
    assert!(library.thumbnail("plain.pak", "ensure").unwrap().is_some());
    assert_eq!(library.calls().last().unwrap(), "0 plain.pak");
}

fn count_pages(library: &Library, path: &str) {
    let state = &library.fixture.runtime.repository_state;
    let snapshot = state.load_snapshot(&library.fixture.repo_id).unwrap();
    let asset = snapshot
        .assets
        .iter()
        .find(|asset| asset.path == path)
        .unwrap();
    state
        .update_asset_metadata(MetadataUpdateRequest {
            repo_id: library.fixture.repo_id.clone(),
            asset_id: asset.asset_id.clone(),
            expected_version: asset.version,
            metadata: [("pageCount".to_string(), json!(1))].into_iter().collect(),
            source: None,
        })
        .unwrap();
}

#[test]
fn a_reader_must_be_a_well_formed_process_plugin() {
    let library = library("pages-rules", &[]);
    let mut unread = reader();
    unread["permissions"] = json!([]);
    let mut nameless = reader();
    nameless["contributes"]["pageReader"]["listAction"] = json!("");
    for (manifest, reason) in [(unread, "readRepository"), (nameless, "listAction")] {
        library.fixture.replace_plugin(&manifest, "user");
        assert!(!plugin_reads_pages("cbq", true));
        let plugins = library.fixture.runtime.repository_state.list_plugins();
        let shown = plugins
            .unwrap()
            .into_iter()
            .find(|plugin| plugin.plugin_id == "user.ui-sample")
            .unwrap();
        let degraded = shown.degradation_reason.unwrap_or_default();
        assert!(degraded.contains(reason), "{degraded}");
    }
    library.fixture.replace_plugin(&reader(), "user");
    assert!(plugin_reads_pages("cbq", false));
}
