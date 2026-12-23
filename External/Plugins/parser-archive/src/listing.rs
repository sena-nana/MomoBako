//! 自己读的两种目录：ZIP 的中央目录和 TAR 的条目头。
//!
//! 现成的库读 ZIP 时会逐个跳到条目自己的头，读 TAR 时把长文件名整段读进内存；一个坏头会让整包读不出，
//! 一个假的长度会撑爆内存。这里只要名字和大小，所以自己读，并给名字的长度和条目的个数设上限。

use std::io::{self, BufRead, Read, Seek, SeekFrom};

use super::Item;

/// 一个长文件名扩展头的上限。
const MAX_EXTENSION_BYTES: u64 = 64 * 1024;
/// PAX 记录里除了名字还可能有整份扩展属性，放宽一些；再大就跳过，只丢这一条的改写。
const MAX_PAX_BYTES: u64 = 1024 * 1024;
/// 一个包里最多认这么多条目，名字加起来最多这么长。
const MAX_ITEMS: usize = 1_000_000;
const MAX_NAME_BYTES: usize = 128 * 1024 * 1024;

/// 收条目，超过上限就报错。
#[derive(Default)]
struct Listing {
    items: Vec<Item>,
    name_bytes: usize,
}

impl Listing {
    fn push(&mut self, name: &[u8], size: u64) -> io::Result<()> {
        self.name_bytes += name.len();
        if self.items.len() >= MAX_ITEMS || self.name_bytes > MAX_NAME_BYTES {
            return Err(invalid("里面的文件太多"));
        }
        self.items.push(Item {
            name: String::from_utf8_lossy(name).into_owned(),
            size,
        });
        Ok(())
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// 从 `start` 起读中央目录，至少该有 `expected` 条（库按名字去过重，同名的条目只数一次）。每条是 46 字节的定长部分，后面跟名字、附加数据和注释。
pub(super) fn zip_directory(
    reader: &mut (impl Read + Seek),
    start: u64,
    expected: usize,
) -> io::Result<Vec<Item>> {
    reader.seek(SeekFrom::Start(start))?;
    let mut listing = Listing::default();
    let mut records = 0;
    loop {
        let mut head = [0; 46];
        reader.read_exact(&mut head[..4])?;
        if !head.starts_with(b"PK\x01\x02") {
            break;
        }
        reader.read_exact(&mut head[4..])?;
        records += 1;
        let short = |at: usize| u16::from_le_bytes([head[at], head[at + 1]]);
        let long = |at| u32::from(short(at)) | u32::from(short(at + 2)) << 16;
        let mut read = |length: u16| {
            let mut bytes = vec![0; usize::from(length)];
            reader.read_exact(&mut bytes).map(|()| bytes)
        };
        let mut name = read(short(28))?;
        let extra = read(short(30))?;
        if let Some(unicode) = unicode_name(&extra, &name) {
            name = unicode.to_vec();
        }
        read(short(32))?;
        let size = match long(24) {
            u32::MAX => zip64_size(&extra).unwrap_or(u64::from(u32::MAX)),
            size => u64::from(size),
        };
        if !name.ends_with(b"/") && !name.ends_with(b"\\") {
            listing.push(&name, size)?;
        }
    }
    if records < expected {
        return Err(invalid("目录已损坏"));
    }
    Ok(listing.items)
}

/// 附加数据里编号 1 的那段写着 64 位大小，解压后大小排在最前。
fn zip64_size(extra: &[u8]) -> Option<u64> {
    let bytes = extra_field(extra, 0x0001)?.first_chunk()?;
    Some(u64::from_le_bytes(*bytes))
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
fn extra_field(mut extra: &[u8], id: u16) -> Option<&[u8]> {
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

/// 依次读 TAR 的条目头，内容用 `skip` 跳过。长文件名和 PAX 记录改写它后面那一条的名字和大小。
pub(super) fn tar_entries<R: Read>(
    reader: &mut R,
    skip: impl Fn(&mut R, u64) -> io::Result<()>,
) -> io::Result<Vec<Item>> {
    let mut listing = Listing::default();
    let (mut long_name, mut long_size) = (None::<Vec<u8>>, None::<u64>);
    while let Some(block) = next_block(reader)? {
        let header = tar::Header::from_byte_slice(&block);
        // 校验和那 8 个字节自己按空格算。
        let sum = block.iter().enumerate().fold(0_u32, |sum, (at, byte)| {
            sum + u32::from(if (148..156).contains(&at) {
                b' '
            } else {
                *byte
            })
        });
        if header.cksum()? != sum {
            return Err(invalid("条目头已损坏"));
        }
        let kind = header.entry_type();
        let named = kind.is_gnu_longname() || kind.is_pax_local_extensions();
        let size = match long_size.filter(|_| !named) {
            Some(size) => size,
            None => header.entry_size()?,
        };
        let padding = size.next_multiple_of(512) - size;
        if named {
            if kind.is_pax_local_extensions() && size > MAX_PAX_BYTES {
                eprintln!("PAX 记录有 {size} 字节，已跳过");
                let length = size.checked_add(padding);
                skip(reader, length.ok_or_else(|| invalid("条目大小不对"))?)?;
                continue;
            }
            if kind.is_gnu_longname() && size > MAX_EXTENSION_BYTES {
                return Err(invalid("文件名太长"));
            }
            let mut body = vec![0; size as usize];
            reader.read_exact(&mut body)?;
            skip(reader, padding)?;
            if kind.is_gnu_longname() {
                let end = body.iter().position(|byte| *byte == 0);
                body.truncate(end.unwrap_or(body.len()));
                long_name = Some(body);
                continue;
            }
            for record in tar::PaxExtensions::new(&body).flatten() {
                match record.key_bytes() {
                    b"path" => long_name = Some(record.value_bytes().to_vec()),
                    b"size" => long_size = record.value().ok().and_then(|text| text.parse().ok()),
                    _ => {}
                }
            }
            continue;
        }
        // 老式稀疏文件的头后面还跟着若干块位置表，最后一块的标记是 0。
        let mut more = kind.is_gnu_sparse() && header.as_gnu().is_some_and(|gnu| gnu.is_extended());
        while more {
            let table = next_block(reader)?.ok_or_else(|| invalid("条目头不完整"))?;
            more = table[504] != 0;
        }
        if kind.is_file() {
            match &long_name {
                Some(name) => listing.push(name, size)?,
                None => listing.push(&header.path_bytes(), size)?,
            }
        }
        // 全局 PAX 和长链接名夹在中间时，前面读到的名字留给后面的文件。
        if !kind.is_pax_global_extensions() && !kind.is_gnu_longlink() {
            (long_name, long_size) = (None, None);
        }
        let length = size.checked_add(padding);
        skip(reader, length.ok_or_else(|| invalid("条目大小不对"))?)?;
    }
    Ok(listing.items)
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
pub(super) fn seek_past<R: BufRead + Seek>(reader: &mut R, length: u64) -> io::Result<()> {
    let length = i64::try_from(length).map_err(|_| invalid("条目大小不对"))?;
    reader.seek_relative(length)
}

/// 不能跳转的（边解压边读）只能读掉。
pub(super) fn read_past(reader: &mut impl Read, length: u64) -> io::Result<()> {
    let copied = io::copy(&mut reader.take(length), &mut io::sink())?;
    if copied < length {
        return Err(invalid("文件不完整"));
    }
    Ok(())
}
