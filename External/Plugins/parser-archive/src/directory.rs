//! 自己读的两种目录：ZIP 的中央目录和 TAR 的条目头。
//!
//! 现成的库读 ZIP 时会逐个跳到条目自己的头，读 TAR 时把长文件名整段读进内存；一个坏头会让整包读不出，
//! 一个假的长度会撑爆内存。所以自己读，并给名字的长度和条目的个数设上限。

use std::collections::HashMap;
use std::io::{self, BufRead, Read, Seek, SeekFrom};

use crate::stamp;

/// 一个长文件名扩展头的上限。
const MAX_EXTENSION_BYTES: u64 = 64 * 1024;
/// PAX 记录里除了名字还可能有整份扩展属性，放宽一些；再大就跳过，只丢这一条的改写。
const MAX_PAX_BYTES: u64 = 1024 * 1024;
/// 一个包里最多认这么多条目，名字加起来最多这么长。
const MAX_ITEMS: usize = 1_000_000;
const MAX_NAME_BYTES: usize = 128 * 1024 * 1024;

/// 目录里的一条，名字还是原来的字节。
#[derive(Clone, Debug, Default)]
pub struct RawEntry {
    pub name: Vec<u8>,
    pub size: u64,
    pub directory: bool,
    pub encrypted: bool,
    /// RFC 3339；包里存的是当地时间时不带时区。
    pub modified: Option<String>,
}

/// 收条目，超过上限就报错。
#[derive(Default)]
pub struct Listing {
    pub items: Vec<RawEntry>,
    name_bytes: usize,
}

impl Listing {
    pub fn push(&mut self, item: RawEntry) -> io::Result<()> {
        self.name_bytes += item.name.len();
        if self.items.len() >= MAX_ITEMS || self.name_bytes > MAX_NAME_BYTES {
            return Err(invalid("里面的文件太多"));
        }
        self.items.push(item);
        Ok(())
    }
}

pub fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// 从 `start` 起读中央目录，该有 `expected` 个不重名的条目。每条是 46 字节的定长部分，后面跟名字、附加数据
/// 和注释。重名的后一条算数、次序照头一条，和解压用的库编号一致。
pub fn zip_directory(
    reader: &mut (impl Read + Seek),
    start: u64,
    expected: usize,
) -> io::Result<Vec<RawEntry>> {
    reader.seek(SeekFrom::Start(start))?;
    let mut listing = Listing::default();
    let mut seen = HashMap::new();
    while let Some(record) = zip_record(reader)? {
        let short = |at: usize| u16::from_le_bytes([record.head[at], record.head[at + 1]]);
        let long = |at| u32::from(short(at)) | u32::from(short(at + 2)) << 16;
        let mut name = record.name;
        if let Some(unicode) = unicode_name(&record.extra, &name) {
            name = unicode.to_vec();
        }
        let size = match long(24) {
            u32::MAX => zip64_size(&record.extra).unwrap_or(u64::from(u32::MAX)),
            size => u64::from(size),
        };
        let item = RawEntry {
            size,
            directory: name.ends_with(b"/") || name.ends_with(b"\\"),
            encrypted: short(8) & 1 != 0,
            modified: unix_time(&record.extra)
                .map(stamp::utc)
                .or_else(|| stamp::dos(short(14), short(12))),
            name,
        };
        match seen.get(&item.name) {
            Some(index) => listing.items[*index] = item,
            None => {
                seen.insert(item.name.clone(), listing.items.len());
                listing.push(item)?;
            }
        }
    }
    if listing.items.len() < expected {
        return Err(invalid("目录已损坏"));
    }
    Ok(listing.items)
}

/// 中央目录的一条，按原样分成几段。
pub struct ZipRecord {
    pub head: [u8; 46],
    pub name: Vec<u8>,
    pub extra: Vec<u8>,
    pub comment: Vec<u8>,
}

/// 读下一条，后面不是条目时交回空。
pub fn zip_record(reader: &mut impl Read) -> io::Result<Option<ZipRecord>> {
    let mut head = [0; 46];
    reader.read_exact(&mut head[..4])?;
    if !head.starts_with(b"PK\x01\x02") {
        return Ok(None);
    }
    reader.read_exact(&mut head[4..])?;
    let mut read = |at: usize| {
        let mut bytes = vec![0; usize::from(u16::from_le_bytes([head[at], head[at + 1]]))];
        reader.read_exact(&mut bytes).map(|()| bytes)
    };
    let (name, extra, comment) = (read(28)?, read(30)?, read(32)?);
    Ok(Some(ZipRecord {
        head,
        name,
        extra,
        comment,
    }))
}

/// 附加数据里编号 1 的那段写着 64 位大小，解压后大小排在最前。
fn zip64_size(extra: &[u8]) -> Option<u64> {
    let bytes = extra_field(extra, 0x0001)?.first_chunk()?;
    Some(u64::from_le_bytes(*bytes))
}

/// 附加数据里编号 `0x5455` 的那段写着 Unix 时间，第一个字节的最低位说有没有修改时间。
fn unix_time(extra: &[u8]) -> Option<i64> {
    let (flags, times) = extra_field(extra, 0x5455)?.split_first()?;
    let bytes = times.first_chunk::<4>().filter(|_| flags & 1 != 0)?;
    Some(i64::from(u32::from_le_bytes(*bytes)))
}

/// 附加数据里编号 `0x7075` 的那段是 UTF-8 名字：1 字节版本、4 字节校验、名字。校验的是目录里的原名字，
/// 对不上说明原名字后来改过，这一段已经过时。
fn unicode_name<'a>(extra: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let (head, unicode) = extra_field(extra, 0x7075)?.split_first_chunk::<5>()?;
    let mut crc = flate2::Crc::new();
    crc.update(name);
    let stated = u32::from_le_bytes([head[1], head[2], head[3], head[4]]);
    (head[0] == 1 && stated == crc.sum() && !unicode.is_empty()).then_some(unicode)
}

/// 附加数据由若干段组成，每段是 2 字节编号、2 字节长度和内容。
pub fn extra_field(mut extra: &[u8], id: u16) -> Option<&[u8]> {
    loop {
        let (head, rest) = extra.split_first_chunk::<4>()?;
        let length = usize::from(u16::from_le_bytes([head[2], head[3]]));
        let body = rest.get(..length)?;
        if u16::from_le_bytes([head[0], head[1]]) == id {
            return Some(body);
        }
        extra = &rest[length..];
    }
}

/// 依次走 TAR 的条目，内容没读完的用 `skip` 跳过。长文件名和 PAX 记录改写它后面那一条的名字和大小。
pub struct TarWalk<R> {
    reader: R,
    skip: fn(&mut R, u64) -> io::Result<()>,
    /// 当前条目还没读的内容，和后面补齐到 512 字节的部分。
    left: u64,
    padding: u64,
    /// 老式稀疏文件的内容是一段一段的，不能直接当文件用。
    sparse: bool,
}

impl<R: Read> TarWalk<R> {
    pub fn new(reader: R, skip: fn(&mut R, u64) -> io::Result<()>) -> Self {
        Self {
            reader,
            skip,
            left: 0,
            padding: 0,
            sparse: false,
        }
    }

    /// 下一个文件或文件夹。别的（链接、设备）不交回。
    pub fn next(&mut self) -> io::Result<Option<RawEntry>> {
        let length = self.left.checked_add(self.padding);
        (self.skip)(
            &mut self.reader,
            length.ok_or_else(|| invalid("条目大小不对"))?,
        )?;
        (self.left, self.padding) = (0, 0);
        let (mut long_name, mut long_size) = (None::<Vec<u8>>, None::<u64>);
        let mut long_time = None;
        while let Some(block) = next_block(&mut self.reader)? {
            let header = tar::Header::from_byte_slice(&block);
            if !tar_header(&block) {
                return Err(invalid("条目头已损坏"));
            }
            let kind = header.entry_type();
            let named = kind.is_gnu_longname() || kind.is_pax_local_extensions();
            let size = match long_size.filter(|_| !named) {
                Some(size) => size,
                None => header.entry_size()?,
            };
            let padding = (512 - size % 512) % 512;
            let whole = size
                .checked_add(padding)
                .ok_or_else(|| invalid("条目大小不对"))?;
            if named {
                if kind.is_pax_local_extensions() && size > MAX_PAX_BYTES {
                    eprintln!("PAX 记录有 {size} 字节，已跳过");
                    (self.skip)(&mut self.reader, whole)?;
                    continue;
                }
                if kind.is_gnu_longname() && size > MAX_EXTENSION_BYTES {
                    return Err(invalid("文件名太长"));
                }
                let mut body = vec![0; size as usize];
                self.reader.read_exact(&mut body)?;
                (self.skip)(&mut self.reader, padding)?;
                if kind.is_gnu_longname() {
                    let end = body.iter().position(|byte| *byte == 0);
                    body.truncate(end.unwrap_or(body.len()));
                    long_name = Some(body);
                    continue;
                }
                for record in tar::PaxExtensions::new(&body).flatten() {
                    let text = || record.value().ok();
                    match record.key_bytes() {
                        b"path" => long_name = Some(record.value_bytes().to_vec()),
                        b"size" => long_size = text().and_then(|text| text.parse().ok()),
                        b"mtime" => long_time = text().and_then(|text| text.parse::<f64>().ok()),
                        _ => {}
                    }
                }
                continue;
            }
            // 老式稀疏文件的头后面还跟着若干块位置表，最后一块的标记是 0。
            let mut more =
                kind.is_gnu_sparse() && header.as_gnu().is_some_and(|gnu| gnu.is_extended());
            while more {
                let table = next_block(&mut self.reader)?.ok_or_else(|| invalid("条目头不完整"))?;
                more = table[504] != 0;
            }
            let directory = kind.is_dir();
            if directory || kind.is_file() || kind.is_gnu_sparse() {
                (self.left, self.padding) = (size, padding);
                self.sparse = kind.is_gnu_sparse();
                let time = long_time.map(|time| time as i64);
                let time = time.or_else(|| header.mtime().ok()?.try_into().ok());
                return Ok(Some(RawEntry {
                    name: long_name.unwrap_or_else(|| header.path_bytes().into_owned()),
                    size: if directory { 0 } else { size },
                    directory,
                    encrypted: false,
                    modified: time.filter(|time| *time > 0).map(stamp::utc),
                }));
            }
            // 全局 PAX 和长链接名夹在中间时，前面读到的名字留给后面的文件。
            if !kind.is_pax_global_extensions() && !kind.is_gnu_longlink() {
                (long_name, long_size, long_time) = (None, None, None);
            }
            (self.skip)(&mut self.reader, whole)?;
        }
        Ok(None)
    }

    /// 当前这个文件的内容。
    pub fn content(&mut self) -> Result<TarContent<'_, R>, String> {
        if self.sparse {
            return Err("是稀疏文件，还取不出来".into());
        }
        Ok(TarContent(self))
    }
}

/// 一个条目的内容，中途断了算文件不完整。
pub struct TarContent<'a, R>(&'a mut TarWalk<R>);

impl<R: Read> Read for TarContent<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let wanted = (buffer.len() as u64).min(self.0.left) as usize;
        if wanted == 0 {
            return Ok(0);
        }
        let count = self.0.reader.read(&mut buffer[..wanted])?;
        if count == 0 {
            return Err(invalid("文件不完整"));
        }
        self.0.left -= count as u64;
        Ok(count)
    }
}

/// 这一块是不是 TAR 的条目头：校验和对得上，那 8 个字节自己按空格算。
pub fn tar_header(block: &[u8; 512]) -> bool {
    let sum = block.iter().enumerate().fold(0_u32, |sum, (at, byte)| {
        sum + u32::from(if (148..156).contains(&at) {
            b' '
        } else {
            *byte
        })
    });
    let header = tar::Header::from_byte_slice(block);
    header.cksum().is_ok_and(|stated| stated == sum)
}

/// 读下一个 512 字节的块。全零的块和文件结尾都是结束。
fn next_block(reader: &mut impl Read) -> io::Result<Option<[u8; 512]>> {
    let mut block = [0; 512];
    let mut filled = 0;
    while filled < block.len() {
        match reader.read(&mut block[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(invalid("文件不完整")),
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(block.iter().any(|byte| *byte != 0).then_some(block))
}

/// 能跳转的文件直接跳过内容。
pub fn seek_past<R: BufRead + Seek>(reader: &mut R, length: u64) -> io::Result<()> {
    let length = i64::try_from(length).map_err(|_| invalid("条目大小不对"))?;
    // 0 也要跳：`SeekFrom::Current(0)` 会丢缓冲，`seek_relative` 不会，这里只是省一次调用。
    if length == 0 {
        return Ok(());
    }
    reader.seek_relative(length)
}

/// 不能跳转的（边解压边读）只能读掉。
pub fn read_past<R: Read>(reader: &mut R, length: u64) -> io::Result<()> {
    let copied = io::copy(&mut reader.take(length), &mut io::sink())?;
    if copied < length {
        return Err(invalid("文件不完整"));
    }
    Ok(())
}
