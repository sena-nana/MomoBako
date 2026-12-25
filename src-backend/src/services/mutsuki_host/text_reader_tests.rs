//! 文字书插件从清单到段落、图片和封面的整条路径，用真的子进程。

use serde_json::json;

use super::image_decoder_tests::{picture, Library};
use super::ui_call_tests::manifest;
use super::*;
use crate::app::repository::RepositoryQueryService;
use crate::services::repository::FileReadRequest;

/// 声明了文字书的假插件清单。
fn reader() -> Value {
    let mut manifest = manifest(&["readRepository"], Value::Null);
    manifest["contributes"] = json!({ "textReader": {
        "openAction": "text.open",
        "readAction": "text.read",
        "fileAction": "text.file",
        "extensions": [".TXQ"],
    } });
    manifest
}

fn library(label: &str) -> Library {
    let picture = picture();
    let files: [(&str, &[u8]); 4] = [
        ("p.png", &picture),
        ("a.txq", "cover\n第二节".as_bytes()),
        ("plain.txq", "只有字".as_bytes()),
        ("locked.txq", b"locked"),
    ];
    Library::with_plugin(label, &reader(), &files)
}

fn request(library: &Library, path: &str) -> FileReadRequest {
    FileReadRequest {
        repo_id: library.fixture.repo_id.clone(),
        path: path.to_string(),
    }
}

#[test]
fn a_book_is_opened_and_read_a_section_at_a_time() {
    let library = library("texts-good");
    let query = RepositoryQueryService::new(library.fixture.runtime.clone());
    let book = query
        .open_text_book(request(&library, "a.txq"), false)
        .unwrap();
    let chars = book.sections.iter().map(|section| section.chars);
    assert_eq!(chars.collect::<Vec<_>>(), [5, 3]);
    assert_eq!(book.outline.len(), 1, "指到书外面的不要");

    let read = |section| query.read_text_section(request(&library, "a.txq"), section);
    let blocks = read(1).unwrap();
    assert_eq!((blocks[0].kind, blocks[0].level), (BlockKind::Heading, 1));
    assert!(blocks[0].spans[0].bold && blocks[0].spans[0].text == "第二节");
    assert_eq!(blocks[1].kind, BlockKind::Paragraph, "不认得的当正文");
    assert!(read(7).unwrap_err().contains("没有这一节"));
    assert!(read(0).is_ok(), "一节读不出来不连累别的");

    let picture = |name| query.read_text_picture(request(&library, "a.txq"), name, 999);
    assert_eq!(picture("p.png").unwrap().width, 400);
    assert!(picture("没有.png").is_err() && picture("p.png").is_ok());
    let font = query.read_text_font(request(&library, "a.txq"), "p.png");
    assert_eq!(font.unwrap(), super::image_decoder_tests::picture());
    let root = library.fixture.runtime.service_root();
    let left = plugin_data_dir(&root, "user.ui-sample").join("texts");
    assert_eq!(fs::read_dir(left).unwrap().count(), 0, "用完就删");
}

/// 封面用书里写着的那张；没有封面、有版权保护的说明原因，不反复问插件。
#[test]
fn covers_come_from_the_book_and_locked_books_say_why() {
    let library = library("texts-cover");
    let cover = library.thumbnail("a.txq", "ensure").unwrap().unwrap();
    assert_eq!(image::image_dimensions(cover).unwrap(), (256, 192));
    assert_eq!(library.thumbnail("plain.txq", "ensure"), Ok(None));
    let error = library.thumbnail("plain.txq", "refresh").unwrap_err();
    assert!(error.contains("没有封面"), "{error}");

    let query = RepositoryQueryService::new(library.fixture.runtime.clone());
    let open = |retry| query.open_text_book(request(&library, "locked.txq"), retry);
    let before = library.calls().len();
    assert!(open(false).unwrap_err().contains("版权保护"));
    assert!(open(false).unwrap_err().contains("没有再试"));
    assert_eq!(library.calls().len(), before + 1);
    assert!(open(true).is_err());
    assert_eq!(library.calls().len(), before + 2);
}

#[test]
fn a_text_reader_must_name_all_its_actions() {
    let library = library("texts-rules");
    assert!(plugin_reads_text("txq") && !plugin_reads_text("epub"));
    let mut nameless = reader();
    nameless["contributes"]["textReader"]["fileAction"] = json!(" ");
    library.fixture.replace_plugin(&nameless, "user");
    assert!(!plugin_reads_text("txq"));
    let plugins = library.fixture.runtime.repository_state.list_plugins();
    let shown = plugins
        .unwrap()
        .into_iter()
        .find(|plugin| plugin.plugin_id == "user.ui-sample")
        .unwrap();
    let degraded = shown.degradation_reason.unwrap_or_default();
    assert!(degraded.contains("fileAction"), "{degraded}");
}
