//! 打开 DjVu：扫描书常用的格式。列页、目录，照要的大小画。解码由 `djvu-rs` 做，纯 Rust。

use std::collections::HashMap;
use std::path::Path;

use djvu_rs::djvu_document::{DjVuBookmark, DjVuPage};
use djvu_rs::djvu_render::{render_pixmap, RenderOptions};
use djvu_rs::DjVuDocument;
use serde_json::{json, Value};

use crate::meta::{isbn, Info};
use crate::pages::{write_picture, Contents, Output};

/// 一页最大画到这么长。
const LARGEST: u32 = 4096;

pub fn open(path: &Path) -> Result<DjVuDocument, String> {
    let bytes = crate::read_whole(path)?;
    DjVuDocument::parse(&bytes).map_err(|error| format!("DjVu 打不开（{error}）"))
}

pub fn list(book: &DjVuDocument) -> Value {
    let pages = (0..book.page_count()).map(|index| {
        let (width, height) = book.page(index).map_or((1, 1), largest);
        json!({ "name": "page.bmp", "width": width, "height": height })
    });
    let mut outline = Vec::new();
    collect(book.bookmarks(), 1, &names(book), &mut outline);
    json!({
        "pages": pages.collect::<Vec<_>>(),
        "outline": outline.iter().map(Contents::value).collect::<Vec<_>>(),
    })
}

pub fn draw(book: &DjVuDocument, outputs: &[Output], edge: u32) -> Vec<Value> {
    outputs
        .iter()
        .map(|output| {
            output.reply(|| {
                let bad = |error: String| format!("这一页画不出来（{error}）");
                let page = book
                    .page(output.index)
                    .map_err(|error| bad(error.to_string()))?;
                let (width, height) = largest(page);
                // 坏了一块的页有多少画多少。
                let options = RenderOptions::fit_to_box(page, width.min(edge), height.min(edge))
                    .with_permissive(true);
                let drawn =
                    render_pixmap(page, &options).map_err(|error| bad(error.to_string()))?;
                write_picture(
                    &output.output_path,
                    (drawn.width, drawn.height),
                    &drawn.data,
                )
            })
        })
        .collect()
}

pub fn info(book: &DjVuDocument) -> Info {
    let data = match book.metadata() {
        Ok(data) => data.unwrap_or_default(),
        Err(error) => {
            eprintln!("metadata skipped: {error}");
            return Info::default();
        }
    };
    let other = data.extra.iter();
    let other = other.filter(|(key, _)| key.eq_ignore_ascii_case("isbn"));
    Info {
        title: data.title.clone().unwrap_or_default(),
        author: data.author.clone().unwrap_or_default(),
        publisher: data.publisher.clone().unwrap_or_default(),
        published: data.year.clone().unwrap_or_default(),
        isbn: other
            .into_iter()
            .find_map(|(_, value)| isbn(value))
            .unwrap_or_default(),
        ..Info::default()
    }
}

/// 扫描时的大小，太大的缩到 [`LARGEST`]；竖着扫、横着看的已经转过来。
fn largest(page: &DjVuPage) -> (u32, u32) {
    use djvu_rs::Rotation;
    let (width, height) = page.dimensions();
    let (width, height) = match page.rotation() {
        Rotation::Cw90 | Rotation::Ccw90 => (height, width),
        _ => (width, height),
    };
    let (width, height) = (u32::from(width).max(1), u32::from(height).max(1));
    let longest = width.max(height);
    if longest <= LARGEST {
        return (width, height);
    }
    let shrink = |edge: u32| (edge * LARGEST / longest).max(1);
    (shrink(width), shrink(height))
}

/// 每一页叫什么。目录里的链接写页码或者这个名字。
fn names(book: &DjVuDocument) -> HashMap<String, usize> {
    let parts = book.component_directory().unwrap_or_else(|error| {
        eprintln!("page names skipped: {error}");
        Vec::new()
    });
    let pages = parts.into_iter().filter(|part| part.kind == 'P');
    let named = pages
        .enumerate()
        .flat_map(|(index, part)| [(part.id, index), (part.title, index)]);
    named.filter(|(name, _)| !name.is_empty()).collect()
}

fn collect(
    marks: &[DjVuBookmark],
    level: u8,
    names: &HashMap<String, usize>,
    all: &mut Vec<Contents>,
) {
    for mark in marks {
        let link = mark.url.trim_start_matches('#');
        let numbered = || link.parse::<usize>().ok()?.checked_sub(1);
        let page = names.get(link).copied().or_else(numbered);
        if let Some(page) = page.filter(|_| !mark.title.trim().is_empty()) {
            all.push(Contents {
                title: mark.title.trim().to_string(),
                level,
                page,
            });
        }
        collect(&mark.children, (level + 1).min(9), names, all);
    }
}
