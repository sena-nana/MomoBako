//! 格式没有公开的几种：Affinity 和 InDesign 画文件里自带的小图，After Effects 和 Premiere 没有画面，
//! 只列出用到的素材。

use std::collections::HashSet;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use flate2::read::GzDecoder;
use momobako_mutsuki_plugin_sdk::disk;
use quick_xml::events::Event;

use crate::canvas::Deadline;
use crate::document::{Board, Document, Picture, Rect, Target};
use crate::links::{self, Wanted};
use crate::package::MAX_PICTURE;
use crate::{images, scan, xmp, Drawn, Format};

/// 工程文件解开后最多读这么多。
const MAX_PROJECT: u64 = 1024 * 1024 * 1024;
/// 素材最多列这么多。
const MAX_LINKS: usize = 1000;
/// InDesign 的小图摆在一起时中间空多少。
const GAP: i64 = 16;

pub fn open_affinity(format: Format, path: &Path) -> Result<Document, String> {
    let head = scan::read(path, 0, 8)?;
    // 文件开头是固定的四个字节，各个版本都一样。
    if !head.starts_with(&[0x00, 0xff, 0x4b, 0x41]) {
        return Err("不是 Affinity 文件".into());
    }
    let mut document = format.document();
    match scan::largest_png(path, MAX_PICTURE)? {
        Some(picture) => {
            (document.width, document.height) = images::size(&picture)?;
            document.picture = Picture::Preview;
            document.reason = Some("画的是文件自带的预览图，尺寸也是预览图的".into());
        }
        None => document.reason = Some("文件里没有预览图，要用 Affinity 打开".into()),
    }
    Ok(document)
}

pub fn draw_affinity(
    path: &Path,
    target: &Target,
    edge: u32,
    deadline: Deadline,
) -> Result<Drawn, String> {
    if *target != Target::Whole {
        return Err("这种文件里只有整张的预览图".into());
    }
    let picture = scan::largest_png(path, MAX_PICTURE)?;
    images::draw(&picture.ok_or("文件里没有预览图")?, None, edge, deadline)
}

/// InDesign 每页一张小图，一页接一页横着排。
pub fn open_indesign(path: &Path) -> Result<Document, String> {
    let (mut document, _, links) = indesign(path)?;
    document.links = links::find(path, links);
    Ok(document)
}

fn indesign(path: &Path) -> Result<(Document, Vec<Vec<u8>>, Vec<Wanted>), String> {
    const HEAD: [u8; 8] = [0x06, 0x06, 0xed, 0xf5, 0xd8, 0x1d, 0x46, 0xe5];
    if scan::read(path, 0, 8)? != HEAD {
        return Err("不是 InDesign 文件".into());
    }
    let mut document = Format::Indesign.document();
    let found = xmp::find(path)?;
    document.fonts = found.fonts;
    let mut pictures = Vec::new();
    let mut x = 0;
    for picture in found.pictures {
        match images::size(&picture) {
            Ok((width, height)) => {
                document.boards.push(Board {
                    name: String::new(),
                    place: Rect::new(x, 0, width, height),
                });
                x += i64::from(width) + GAP;
                pictures.push(picture);
            }
            Err(error) => eprintln!("design page thumbnail skipped: {error}"),
        }
    }
    let places = document.boards.iter().map(|board| board.place);
    if let Some(whole) = Rect::around(places) {
        (document.width, document.height) = (whole.width, whole.height);
        document.picture = Picture::Preview;
        document.reason = Some("画的是文件自带的页面小图，尺寸也是小图的".into());
    } else {
        document.reason = Some("保存时没有带页面小图，要用 InDesign 打开".into());
    }
    document.board_count = document.boards.len();
    if document.boards.len() == 1 {
        document.boards.clear();
    }
    Ok((document, pictures, found.links))
}

pub fn draw_indesign(
    path: &Path,
    target: &Target,
    edge: u32,
    deadline: Deadline,
) -> Result<Drawn, String> {
    let (document, pictures, _) = indesign(path)?;
    match target {
        Target::Layer(_) => Err("这种文件里的图层不能单独画".into()),
        Target::Board(index) => {
            document.board(*index)?;
            images::draw(&pictures[*index], None, edge, deadline)
        }
        Target::Whole if pictures.len() == 1 => images::draw(&pictures[0], None, edge, deadline),
        Target::Whole if pictures.is_empty() => Err("文件里没有页面小图，画不出来".into()),
        Target::Whole => {
            let whole = document.whole();
            let view = crate::canvas::View::fit(whole, edge);
            let mut canvas = crate::canvas::Canvas::new(view.width, view.height);
            for (board, picture) in document.boards.iter().zip(&pictures) {
                let mut rows = images::rows(picture, board.place.width)?;
                let tile = crate::canvas::paint(rows.as_mut(), board.place, &view, deadline)?;
                if let Some(tile) = tile {
                    canvas.place(tile);
                }
            }
            Ok(Drawn {
                canvas,
                width: whole.width,
                height: whole.height,
            })
        }
    }
}

/// After Effects 的工程：没有画面。素材的位置是一小段一小段的 JSON。
pub fn open_after_effects(path: &Path) -> Result<Document, String> {
    let head = scan::read(path, 0, 12)?;
    if head.get(..4) != Some(b"RIFX") || head.get(8..12) != Some(b"Egg!") {
        return Err("不是 After Effects 工程".into());
    }
    let mut document = Format::AfterEffects.document();
    document.reason = Some("After Effects 工程里没有存画面，要用它打开".into());
    let mut paths = Vec::new();
    for at in scan::find(path, b"\"fullpath\":\"")? {
        let bytes = scan::read(path, at + 11, 8192)?;
        // 从引号起是一段 JSON 文字，读到它自己的收尾。
        let mut values = serde_json::Deserializer::from_slice(&bytes).into_iter::<String>();
        if let Some(Ok(path)) = values.next() {
            paths.push(path);
        }
    }
    document.links = links::find(path, wanted(paths));
    Ok(document)
}

fn wanted(paths: Vec<String>) -> Vec<Wanted> {
    let mut seen = HashSet::new();
    let paths = paths.into_iter();
    let paths = paths.filter(|path| !path.trim().is_empty() && seen.insert(path.clone()));
    paths
        .take(MAX_LINKS)
        .map(|path| Wanted::new(&path))
        .collect()
}

/// Premiere 的工程是 gzip 压着的 XML，老版本不压。
pub fn open_premiere(path: &Path) -> Result<Document, String> {
    let failed = |error: std::io::Error| format!("读不出文件（{error}）");
    let mut document = Format::Premiere.document();
    document.reason = Some("Premiere 工程里没有存画面，要用它打开".into());
    let mut file = disk::open(path).map_err(failed)?;
    let mut head = [0_u8; 2];
    file.read_exact(&mut head)
        .map_err(|_| crate::bytes::SHORT)?;
    file.seek(SeekFrom::Start(0)).map_err(failed)?;
    let content: Box<dyn Read> = if head == [0x1f, 0x8b] {
        Box::new(GzDecoder::new(BufReader::new(file)))
    } else {
        Box::new(file)
    };
    let paths = media(content, Deadline::new())?;
    document.links = links::find(path, wanted(paths));
    Ok(document)
}

/// 素材的几种路径写在不同的标签里，照出现的次序收。
fn media(content: Box<dyn Read>, deadline: Deadline) -> Result<Vec<String>, String> {
    let mut reader = quick_xml::Reader::from_reader(BufReader::new(content.take(MAX_PROJECT)));
    let mut buffer = Vec::new();
    let mut project = false;
    let mut wanted = false;
    let mut paths = Vec::new();
    let mut text = String::new();
    for count in 0_u64.. {
        if count % 4096 == 0 && deadline.over() {
            eprintln!("design project not read to the end: out of time");
            break;
        }
        buffer.clear();
        let event = match reader.read_event_into(&mut buffer) {
            Ok(event) => event,
            Err(error) if project => {
                eprintln!("design project stopped early: {error}");
                break;
            }
            Err(error) => return Err(format!("不是 Premiere 工程，或者已经损坏（{error}）")),
        };
        match event {
            Event::Start(start) => {
                let name = start.name();
                project |= name.as_ref() == b"PremiereData";
                wanted = matches!(name.as_ref(), b"FilePath" | b"ActualMediaFilePath");
                text.clear();
            }
            Event::Text(part) if wanted => {
                if let Ok(part) = part.decode() {
                    text.push_str(&part);
                }
            }
            Event::GeneralRef(part) if wanted => {
                let part = part.decode().unwrap_or_default();
                let letter = quick_xml::escape::unescape(&format!("&{part};"))
                    .map(|letter| letter.into_owned());
                text.push_str(&letter.unwrap_or_default());
            }
            Event::End(_) if wanted => {
                paths.push(std::mem::take(&mut text));
                wanted = false;
            }
            Event::Eof => break,
            _ => {}
        }
        if paths.len() >= MAX_LINKS * 20 {
            break;
        }
    }
    if !project {
        return Err("不是 Premiere 工程".into());
    }
    Ok(paths)
}
