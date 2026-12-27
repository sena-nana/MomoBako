//! 电子书插件：打开 PDF、DjVu、EPUB、MOBI、AZW3 和 FB2，同步时把书里写着的资料填进元数据。
//!
//! PDF 和 DjVu 一页一页画出来（`pdf.rs`、`djvu.rs`，共用的在 `pages.rs`）。其余的由文字排成：各自拆包
//! （`epub.rs`、`mobi/`、`fb2.rs`），用 `markup.rs` 换成段落（`text.rs`），怎么排版是宿主的事。资料怎么变成字段
//! 在 `meta.rs`。
//!
//! 宿主一次只问一件事，一节一节地要，所以手上留着最近打开的那一本。

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use momobako_mutsuki_plugin_sdk::disk;
use momobako_mutsuki_plugin_sdk::{
    candidates::{defaults_batch_with_entry, read_once, DefaultsEntry},
    export_mutsuki_momobako_plugin, PluginCallEnvelope,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};

mod css;
mod djvu;
mod epub;
mod fb2;
mod markup;
mod meta;
mod mobi;
mod pages;
mod pdf;
#[cfg(test)]
mod tests;
mod text;
mod xml;

use meta::Size;
use text::TextBook;

/// 整个读进内存的文件最多这么大。
const MAX_BOOK_BYTES: u64 = 1024 * 1024 * 1024;
/// 书里的一个文件最多这么大，和宿主的上限一样。
const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_FONT_BYTES: u64 = 8 * 1024 * 1024;

export_mutsuki_momobako_plugin!(
    "momobako.parser.ebook",
    "0.1.0",
    protocols = [
        "metadata.defaults.batch",
        "book.list",
        "book.extract",
        "text.open",
        "text.read",
        "text.file",
    ],
    requires = [],
    permissions = ["readRepository", "readMetadata", "writeCandidates"],
    handle_call
);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    absolute_path: PathBuf,
    #[serde(default)]
    outputs: Vec<pages::Output>,
    max_edge: Option<u32>,
    #[serde(default)]
    section: usize,
    #[serde(default)]
    name: String,
    #[serde(default)]
    output_path: String,
}

/// 哪一类书，按扩展名分。
#[derive(Clone, Copy, PartialEq)]
enum Format {
    Pdf,
    Djvu,
    Epub,
    Mobi,
    Fb2,
}

/// 打开的一本。
enum Book {
    Pdf(hayro::hayro_syntax::Pdf),
    Djvu(Box<djvu_rs::DjVuDocument>),
    Text(Box<TextBook>),
}

/// 认一份文件用的：路径、大小、修改时间。
type Mark = (PathBuf, u64, Option<SystemTime>);

/// 手上的几本合起来最多这么大，超过就只留最近的一本。文字书的图片不留在内存里，不照文件大小算。
const MAX_KEPT_BYTES: u64 = 128 * 1024 * 1024;

thread_local! {
    /// 最近打开的两本：一本在读，另一本在生成封面，轮着要的时候不用每次重新拆。
    static OPEN: RefCell<Vec<(Mark, Rc<Book>)>> = const { RefCell::new(Vec::new()) };
}

pub fn handle_call(request: PluginCallEnvelope) -> Result<Value, String> {
    match request.method.as_str() {
        "metadata.defaults.batch" => defaults_batch_with_entry(request, wanted, |entry, path| {
            read_once(path, || fields(&entry.path, path))
        }),
        "text.file" => save_file(payload(request)?),
        _ => {
            let method = request.method.clone();
            read(&method, payload(request)?)
        }
    }
}

fn payload(request: PluginCallEnvelope) -> Result<Request, String> {
    serde_json::from_value(request.payload).map_err(|error| error.to_string())
}

/// 把书里的一张图或一个字体原样写到宿主给的位置。
fn save_file(request: Request) -> Result<Value, String> {
    let path = &request.absolute_path;
    let bytes = match Format::of(path) {
        Some(Format::Epub) => epub::file(path, &request.name),
        Some(Format::Mobi) => mobi::file(path, &request.name),
        Some(Format::Fb2) => fb2::file(path, &request.name),
        _ => Err("这种书里没有单独的文件".into()),
    }?;
    std::fs::write(&request.output_path, bytes).map_err(|error| format!("写不出来（{error}）"))?;
    Ok(json!({}))
}

/// 要先把书打开的几个方法。
fn read(method: &str, request: Request) -> Result<Value, String> {
    let edge = request.max_edge.unwrap_or(u32::MAX).max(16);
    match (method, &*opened(&request.absolute_path)?) {
        ("book.list", Book::Pdf(book)) => Ok(pdf::list(book)),
        ("book.list", Book::Djvu(book)) => Ok(djvu::list(book)),
        ("book.extract", Book::Pdf(book)) => {
            Ok(json!({ "pages": pdf::draw(book, &request.outputs, edge) }))
        }
        ("book.extract", Book::Djvu(book)) => {
            Ok(json!({ "pages": djvu::draw(book, &request.outputs, edge) }))
        }
        ("text.open", Book::Text(book)) => Ok(book.opened()),
        ("text.read", Book::Text(book)) => {
            let section = book.sections.get(request.section).ok_or("没有这一节")?;
            Ok(json!({ "blocks": section.blocks }))
        }
        (method, _) => Err(format!("unsupported method for this file: {method}")),
    }
}

impl Format {
    fn of(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match extension.as_str() {
            "pdf" => Self::Pdf,
            "djvu" | "djv" => Self::Djvu,
            "epub" => Self::Epub,
            "mobi" | "azw" | "azw3" | "prc" => Self::Mobi,
            "fb2" | "fbz" => Self::Fb2,
            _ => return None,
        })
    }
}

fn load(path: &Path) -> Result<Book, String> {
    let text = |book: TextBook| Book::Text(Box::new(book));
    match Format::of(path).ok_or("不认得这种书")? {
        Format::Pdf => pdf::open(path).map(Book::Pdf),
        Format::Djvu => djvu::open(path).map(|book| Book::Djvu(Box::new(book))),
        Format::Epub => epub::open(path).map(text),
        Format::Mobi => mobi::open(path).map(text),
        Format::Fb2 => fb2::open(path).map(text),
    }
}

/// 打开一本；还在手上而且文件没变时接着用。
fn opened(path: &Path) -> Result<Rc<Book>, String> {
    let info = std::fs::metadata(path).map_err(|error| format!("读不出文件（{error}）"))?;
    let mark = (path.to_path_buf(), info.len(), info.modified().ok());
    let known = OPEN.with_borrow_mut(|open| {
        let at = open.iter().position(|(known, _)| *known == mark)?;
        open[at..].rotate_left(1);
        open.last().map(|(_, book)| book.clone())
    });
    if let Some(book) = known {
        return Ok(book);
    }
    // 先放掉旧的，大书不同时占着内存。
    OPEN.with_borrow_mut(|open| {
        open.retain(|(known, _)| known.0 != mark.0);
        let weight = |mark: &Mark| match Format::of(&mark.0) {
            Some(Format::Pdf | Format::Djvu) => mark.1,
            _ => mark.1.min(MAX_KEPT_BYTES / 2),
        };
        let kept = open.last().map_or(0, |(known, _)| weight(known));
        let keep = usize::from(kept + weight(&mark) <= MAX_KEPT_BYTES);
        open.drain(..open.len().saturating_sub(keep));
    });
    let book = Rc::new(load(path)?);
    OPEN.with_borrow_mut(|open| open.push((mark, book.clone())));
    Ok(book)
}

fn read_whole(path: &Path) -> Result<Vec<u8>, String> {
    let size = std::fs::metadata(path).map(|info| info.len());
    if size.is_ok_and(|size| size > MAX_BOOK_BYTES) {
        return Err("文件太大".into());
    }
    disk::read(path).map_err(|error| format!("读不出文件（{error}）"))
}

/// 有页数或字数就是读过了：每次同步都会把全部文件再交来一遍。
fn wanted(entry: &DefaultsEntry) -> bool {
    let known = ["pageCount", "wordCount"];
    let name = format!("a.{}", entry.extension);
    !known.iter().any(|key| entry.metadata.contains_key(*key))
        && Format::of(Path::new(&name)).is_some()
}

fn fields(path: &str, file: &Path) -> Result<Map<String, Value>, String> {
    let (info, size) = match load(file)? {
        Book::Pdf(book) => (pdf::info(&book), Size::Pages(book.pages().len())),
        Book::Djvu(book) => (djvu::info(&book), Size::Pages(book.page_count())),
        Book::Text(book) => (book.info.clone(), Size::Words(book.words().max(1))),
    };
    Ok(meta::fields(info, path, size))
}
