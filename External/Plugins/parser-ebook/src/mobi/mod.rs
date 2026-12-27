//! 拆 MOBI、AZW3：一个 Palm 数据库，由很多条记录拼成。第 0 条是书的头，后面几十条是压缩过的正文，再后面是索引和图片。
//!
//! 旧的一代（MOBI 6）正文是一整份 HTML；新的一代（KF8，扩展名多是 azw3）把很多章拆成骨架和碎片存着，见
//! `kf8.rs`。有的文件两代都带，读新的。索引记录的读法在 `index.rs`，压缩在 `unpack.rs`。照公开的格式说明写的。

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};
use momobako_mutsuki_plugin_sdk::disk;

use crate::css::Sheet;
use crate::markup::{self, Source};
use crate::meta::Info;
use crate::text::{measure, Anchors, Heading, Kind, Picture, Room, Section, TextBook, HEAD_BYTES};

mod index;
mod kf8;
mod unpack;

/// 展开以后的正文最多这么多字节。
const MAX_TEXT_BYTES: usize = 256 * 1024 * 1024;
/// 索引里「没有」的写法。
const NONE: u32 = u32::MAX;

/// 数据库：全部字节和每条记录从哪儿开始。
pub struct Database {
    bytes: Vec<u8>,
    starts: Vec<usize>,
}

/// 一代正文的头。
struct Header<'a> {
    database: &'a Database,
    /// 这一代从第几条记录开始，头里写的记录号都从这里数。
    base: usize,
    record: &'a [u8],
    version: u32,
    encoding: &'static Encoding,
    /// EXTH 里的附加资料，编号到内容。
    extra: BTreeMap<u32, Vec<Vec<u8>>>,
}

pub fn open(path: &Path) -> Result<TextBook, String> {
    let database = Database::read(path)?;
    let old = Header::new(&database, 0)?;
    // 两代都带时，EXTH 121 写着新一代从第几条开始。
    let newer = old
        .extra_number(121)
        .filter(|at| *at != NONE && old.version < 8)
        .and_then(|at| Header::new(&database, at as usize).ok())
        .filter(|header| header.version >= 8);
    let images = Images::new(&old);
    let header = newer.as_ref().unwrap_or(&old);
    if header.short(12) != 0 {
        return Err("这本书有版权保护（DRM），只能用买书的软件打开".into());
    }
    let text = header.text()?;
    let mut book = TextBook {
        info: header.info(),
        ..TextBook::default()
    };
    if header.version >= 8 {
        kf8::read(header, &text, &images, &mut book)?;
    } else {
        read_old(header, text, &images, &mut book)?;
    }
    let cover = [&old, header]
        .iter()
        .find_map(|header| header.extra_number(201))
        .filter(|at| *at != NONE);
    book.cover = cover
        .and_then(|at| images.at(at as usize + 1))
        .map(|picture| picture.name);
    if book.cover.is_none() {
        let first = book.sections.iter().flat_map(|part| &part.blocks).next();
        book.cover = first
            .filter(|block| block.kind == Kind::Image)
            .and_then(|block| Some(block.picture.as_ref()?.name.clone()));
    }
    book.finish()
}

/// 图片叫「第几条记录.扩展名」。
pub fn file(path: &Path, name: &str) -> Result<Vec<u8>, String> {
    let record = name.split('.').next().and_then(|text| text.parse().ok());
    let bytes = one_record(path, record.ok_or("书里没有这个文件")?);
    let bytes = bytes.map_err(|error| format!("读不出文件（{error}）"))?;
    bytes.ok_or_else(|| "书里没有这个文件".into())
}

/// 只读一条记录：插图多的书有几百 MB，不为一张图把整本读一遍。
fn one_record(path: &Path, record: usize) -> std::io::Result<Option<Vec<u8>>> {
    let mut file = disk::open(path)?;
    let size = file.metadata()?.len();
    let mut head = [0; 78];
    file.read_exact(&mut head)?;
    let count = short_at(&head, 76).unwrap_or(0) as usize;
    let mut table = vec![0; count * 8];
    file.read_exact(&mut table)?;
    let start = |at: usize| long_at(&table, at * 8).map(u64::from);
    let Some(from) = start(record) else {
        return Ok(None);
    };
    let to = start(record + 1).unwrap_or(size);
    let mut bytes = Vec::new();
    file.seek(SeekFrom::Start(from))?;
    file.take(to.saturating_sub(from).min(crate::MAX_FILE_BYTES))
        .read_to_end(&mut bytes)?;
    Ok((!bytes.is_empty()).then_some(bytes))
}

impl Database {
    fn read(path: &Path) -> Result<Self, String> {
        let size = std::fs::metadata(path).map(|info| info.len());
        if size.is_ok_and(|size| size > crate::MAX_BOOK_BYTES) {
            return Err("文件太大".into());
        }
        let bytes = disk::read(path).map_err(|error| format!("读不出文件（{error}）"))?;
        Self::parse(bytes).ok_or_else(|| "不是能识别的 MOBI 文件".into())
    }

    fn parse(bytes: Vec<u8>) -> Option<Self> {
        if bytes.get(60..68)? != b"BOOKMOBI" {
            return None;
        }
        let count = short_at(&bytes, 76)? as usize;
        let mut starts = (0..count)
            .map(|at| Some(long_at(&bytes, 78 + at * 8)? as usize))
            .collect::<Option<Vec<_>>>()?;
        starts.push(bytes.len());
        let ordered = starts.windows(2).all(|pair| pair[0] <= pair[1]);
        (count > 0 && ordered).then_some(Self { bytes, starts })
    }

    fn record(&self, at: usize) -> Option<&[u8]> {
        self.bytes
            .get(*self.starts.get(at)?..*self.starts.get(at + 1)?)
    }
}

impl<'a> Header<'a> {
    fn new(database: &'a Database, base: usize) -> Result<Self, String> {
        let bad = || "MOBI 的文件头不完整".to_string();
        let record = database.record(base).ok_or_else(bad)?;
        if record.get(16..20) != Some(b"MOBI") {
            return Err("这种旧式 Palm 文档读不了".into());
        }
        let mut header = Self {
            database,
            base,
            record,
            version: long_at(record, 36).ok_or_else(bad)?,
            encoding: match long_at(record, 28) {
                Some(65001) => UTF_8,
                _ => WINDOWS_1252,
            },
            extra: BTreeMap::new(),
        };
        if header.long(128) & 0x40 != 0 {
            header.extra = header.read_extra().unwrap_or_default();
        }
        Ok(header)
    }

    /// 头里的一个数，头没那么长时是「没有」。
    fn long(&self, at: usize) -> u32 {
        // 头自己写着多长，后面是别的东西。
        let length = long_at(self.record, 20).unwrap_or(0) as usize + 16;
        long_at(self.record, at)
            .filter(|_| at + 4 <= length)
            .unwrap_or(NONE)
    }

    fn short(&self, at: usize) -> u16 {
        short_at(self.record, at).unwrap_or(0)
    }

    /// 从这一代的头数起的第几条记录。
    fn part(&self, at: usize) -> Option<&'a [u8]> {
        self.database.record(self.base.checked_add(at)?)
    }

    fn read_extra(&self) -> Option<BTreeMap<u32, Vec<Vec<u8>>>> {
        let start = 16 + long_at(self.record, 20)? as usize;
        if self.record.get(start..start + 4)? != b"EXTH" {
            return None;
        }
        let mut all = BTreeMap::<u32, Vec<Vec<u8>>>::new();
        let mut at = start + 12;
        for _ in 0..long_at(self.record, start + 8)? {
            let (kind, length) = (long_at(self.record, at)?, long_at(self.record, at + 4)?);
            let end = at.checked_add(length as usize)?;
            let Some(value) = self.record.get(at + 8..end) else {
                break;
            };
            all.entry(kind).or_default().push(value.to_vec());
            at = end;
        }
        Some(all)
    }

    fn extra_number(&self, kind: u32) -> Option<u32> {
        long_at(self.extra.get(&kind)?.first()?, 0)
    }

    fn decode(&self, bytes: &[u8]) -> String {
        self.encoding
            .decode_without_bom_handling(bytes)
            .0
            .into_owned()
    }

    fn info(&self) -> Info {
        let texts = |kind: u32| {
            let values = self.extra.get(&kind).into_iter().flatten();
            values.map(|value| self.decode(value)).collect::<Vec<_>>()
        };
        let text = |kind: u32| texts(kind).into_iter().next().unwrap_or_default();
        let name = || {
            let (at, length) = (self.long(84) as usize, self.long(88) as usize);
            let bytes = self.record.get(at..at.checked_add(length)?)?;
            Some(self.decode(bytes))
        };
        Info {
            title: Some(text(503))
                .filter(|title| !title.is_empty())
                .or_else(name)
                .unwrap_or_default(),
            author: texts(100).join("、"),
            publisher: text(101),
            description: text(103),
            isbn: text(104),
            published: text(106),
            language: text(524),
            ..Info::default()
        }
    }

    /// 解开全部正文。
    fn text(&self) -> Result<Vec<u8>, String> {
        let count = self.short(8) as usize;
        let flags = match self.version {
            0..=4 => 0,
            _ => self.long(240),
        };
        let flags = if flags == NONE { 0 } else { flags };
        let mut unpacker = match self.short(0) {
            1 => unpack::Unpacker::Plain,
            2 => unpack::Unpacker::Palm,
            17480 => {
                let (first, count) = (self.long(112) as usize, self.long(116) as usize);
                let parts = (0..count.min(4096)).map_while(|at| self.part(first.checked_add(at)?));
                unpack::Unpacker::huffman(&parts.collect::<Vec<_>>())?
            }
            _ => return Err("正文用了不认得的压缩方式".into()),
        };
        let mut text = Vec::new();
        for at in 1..=count {
            let part = self.part(at).ok_or("文件不完整，正文缺了一截")?;
            unpacker.unpack(without_tail(part, flags), &mut text)?;
            if text.len() > MAX_TEXT_BYTES {
                return Err("正文太长".into());
            }
        }
        Ok(text)
    }

    /// 目录索引。
    fn contents(&self) -> Vec<index::Entry> {
        match self.long(244) {
            NONE => Vec::new(),
            at => index::read(self, at as usize).unwrap_or_else(|error| {
                eprintln!("table of contents skipped: {error}");
                Vec::new()
            }),
        }
    }
}

/// 每条正文后面可能跟着几截附加数据，长度倒着写在末尾；最低一位说的是跨记录的字补了几个字节。
fn without_tail(record: &[u8], flags: u32) -> &[u8] {
    let mut end = record.len();
    for bit in 1..16 {
        if flags & (1 << bit) == 0 {
            continue;
        }
        // 末尾最多四个字节，每个七位，最高位标着从哪个字节开始。
        let mut size = 0_usize;
        for byte in &record[end.saturating_sub(4)..end] {
            if byte & 0x80 != 0 {
                size = 0;
            }
            size = size << 7 | (byte & 0x7f) as usize;
        }
        end = end.saturating_sub(size);
    }
    if flags & 1 != 0 && end > 0 {
        end = end.saturating_sub((record[end - 1] & 3) as usize + 1);
    }
    &record[..end]
}

/// 书里的图片：正文按次序号指它们，从 1 起。
struct Images<'a> {
    database: &'a Database,
    first: Option<usize>,
}

impl<'a> Images<'a> {
    fn new(header: &Header<'a>) -> Self {
        let first = header.long(108);
        Self {
            database: header.database,
            first: (first != NONE).then_some(header.base + first as usize),
        }
    }

    fn at(&self, number: usize) -> Option<Picture> {
        let record = self.first?.checked_add(number.checked_sub(1)?)?;
        let bytes = self.database.record(record)?;
        let (width, height) = measure(&bytes[..bytes.len().min(HEAD_BYTES)])?;
        let extension = match bytes {
            [0xff, 0xd8, ..] => "jpg",
            [0x89, b'P', ..] => "png",
            [b'G', b'I', b'F', ..] => "gif",
            _ => "img",
        };
        Some(Picture {
            name: format!("{record}.{extension}"),
            width,
            height,
        })
    }
}

/// 旧的一代：整本是一份 HTML，`mbp:pagebreak` 分章，目录和链接写着字节位置。
///
/// 位置要在换编码以前用，所以先在那些地方插进锚点，再照普通 HTML 读。
fn read_old(
    header: &Header,
    text: Vec<u8>,
    images: &Images,
    book: &mut TextBook,
) -> Result<(), String> {
    let entries = header.contents();
    let mut places = entries
        .iter()
        .filter_map(|entry| entry.first(1))
        .map(|at| at as usize)
        .collect::<Vec<_>>();
    let mut anchors = Anchors::new();
    let text = marked(&text, &mut places);
    let text = header.decode(&text);
    book.sections.push(Section::default());
    let mut room = Room::default();
    markup::read(
        Source {
            text: &text,
            fb2: false,
            sheet: &Sheet::default(),
            room: &mut room,
        },
        "",
        &mut book.sections,
        &mut anchors,
        &mut |number| images.at(number.parse().ok()?),
    );
    room.check()?;
    book.outline = entries
        .iter()
        .filter_map(|entry| {
            Some(Heading {
                title: entry.label.clone(),
                level: entry.first(4).unwrap_or(0).min(8) as u8 + 1,
                place: *anchors.get(&format!("#at{}", entry.first(1)?))?,
            })
        })
        .collect();
    Ok(())
}

/// 在这些字节位置插进 `<a id="at位置">`。落在标签中间的挪到标签前面。
fn marked(text: &[u8], places: &mut Vec<usize>) -> Vec<u8> {
    places.sort_unstable();
    places.dedup();
    let mut kept = Vec::with_capacity(text.len() + places.len() * 24);
    let mut done = 0;
    for place in places.iter() {
        let mut at = (*place).min(text.len());
        // 往回看一小段：先碰到小于号说明正在标签里。
        let near = &text[at.saturating_sub(512).max(done)..at];
        if let Some(back) = near.iter().rposition(|byte| matches!(byte, b'<' | b'>')) {
            if near[back] == b'<' {
                at -= near.len() - back;
            }
        }
        let at = at.max(done);
        kept.extend_from_slice(&text[done..at]);
        kept.extend_from_slice(format!("<a id=\"at{place}\"></a>").as_bytes());
        done = at;
    }
    kept.extend_from_slice(&text[done..]);
    kept
}

fn short_at(bytes: &[u8], at: usize) -> Option<u16> {
    let part = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes(part.try_into().ok()?))
}

fn long_at(bytes: &[u8], at: usize) -> Option<u32> {
    let part = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(part.try_into().ok()?))
}

/// 小数目的表，编号到内容。
type Tags = HashMap<u8, Vec<u32>>;
