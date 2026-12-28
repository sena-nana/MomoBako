//! 分成几卷的 ZIP（`包.z01`、`包.z02`、`包.zip`）：把各卷接起来，目录里「第几卷的哪里」改成整个文件里的位置，
//! 之后就能当普通的 ZIP 读。

use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use momobako_mutsuki_plugin_sdk::disk;

use crate::directory::{extra_field, invalid, zip_record, ZipRecord};
use crate::volumes::Joined;

/// 目录最大读进这么多。
const MAX_DIRECTORY: u64 = 256 * 1024 * 1024;
/// 结尾记录最长：22 字节加上最长的注释。
const MAX_END: u64 = 22 + 65_535;
/// 紧挨在结尾记录前面、说 64 位记录在哪里的那一条有多长。
const LOCATOR: usize = 20;

/// 目录在哪一卷的哪里，有多长、多少条。
struct End {
    part: usize,
    offset: u64,
    length: u64,
    parts: usize,
}

/// 把目录改写成单个文件的写法，放在最后。
pub fn single(joined: &mut Joined, parts: usize) -> io::Result<()> {
    let end = find_end(joined)?;
    if end.parts != parts {
        return Err(invalid(&format!(
            "一共 {} 卷，这里有 {parts} 卷",
            end.parts
        )));
    }
    let start = joined.position(end.part, end.offset);
    let start = start.ok_or_else(|| invalid("目录已损坏"))?;
    if end.length > MAX_DIRECTORY {
        return Err(invalid("里面的文件太多"));
    }
    joined.seek(SeekFrom::Start(start))?;
    let mut old = BufReader::new(&mut *joined);
    let (mut directory, mut count) = (Vec::new(), 0_u64);
    while let Some(record) = zip_record(&mut old)? {
        directory.extend(rewrite(record, &|part, offset| {
            old_position(&old, part, offset)
        })?);
        count += 1;
    }
    let length = directory.len() as u64;
    directory.extend(ending(count, length, start));
    joined.replace_tail(start, directory);
    Ok(())
}

fn old_position(reader: &BufReader<&mut Joined>, part: usize, offset: u64) -> Option<u64> {
    reader.get_ref().position(part, offset)
}

/// 结尾记录从哪里开始。
fn ending_at(bytes: &[u8]) -> Option<usize> {
    let at = bytes
        .windows(4)
        .rposition(|window| window == b"PK\x05\x06")?;
    (bytes.len() - at >= 22).then_some(at)
}

/// 最后一卷自己写着是第几卷，从 1 数；读不到时为空。
pub fn last_number(path: &Path) -> Option<u32> {
    let mut file = disk::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(
        length.saturating_sub(MAX_END + LOCATOR as u64),
    ))
    .ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let at = ending_at(&bytes)?;
    let number = short(&bytes, at + 4);
    if number < u16::MAX {
        return Some(u32::from(number) + 1);
    }
    // 放不下的写在前面那条里：一共几卷，它自己就是最后一卷。
    let locator = &bytes[at.checked_sub(LOCATOR)?..at];
    locator
        .starts_with(b"PK\x06\x07")
        .then(|| long(locator, 16))
}

/// 从文件末尾找结尾记录；大包的真数值写在另一条 64 位记录里。
fn find_end(joined: &mut Joined) -> io::Result<End> {
    let from = joined.length().saturating_sub(MAX_END);
    joined.seek(SeekFrom::Start(from))?;
    let mut bytes = Vec::new();
    joined.read_to_end(&mut bytes)?;
    let at = ending_at(&bytes).ok_or_else(|| invalid("最后一卷不在，或者已损坏"))?;
    let end = &bytes[at..];
    let mut found = End {
        part: usize::from(short(end, 6)),
        offset: u64::from(long(end, 16)),
        length: u64::from(long(end, 12)),
        parts: usize::from(short(end, 4)) + 1,
    };
    let locator = at.checked_sub(LOCATOR).map(|start| &bytes[start..at]);
    if let Some(locator) = locator.filter(|locator| locator.starts_with(b"PK\x06\x07")) {
        let part = long(locator, 4) as usize;
        let position = joined.position(part, wide(locator, 8));
        joined.seek(SeekFrom::Start(
            position.ok_or_else(|| invalid("目录已损坏"))?,
        ))?;
        let mut record = [0; 56];
        joined.read_exact(&mut record)?;
        if !record.starts_with(b"PK\x06\x06") {
            return Err(invalid("目录已损坏"));
        }
        found = End {
            part: long(&record, 20) as usize,
            offset: wide(&record, 48),
            length: wide(&record, 40),
            parts: long(locator, 16) as usize,
        };
    }
    Ok(found)
}

/// 一条目录：卷号归零，位置换成整个文件里的。放不下 32 位时写进 64 位附加数据，那一段里只有定长部分写满
/// `0xFFFFFFFF` 的才有，次序是解压后大小、压缩后大小、位置、卷号。
fn rewrite(
    mut record: ZipRecord,
    position: &dyn Fn(usize, u64) -> Option<u64>,
) -> io::Result<Vec<u8>> {
    let mut wides = extra_field(&record.extra, 1).unwrap_or_default().to_vec();
    let mut next = |length: usize| {
        let taken = (wides.len() >= length).then(|| wides.drain(..length).collect::<Vec<_>>());
        taken.ok_or_else(|| invalid("目录已损坏"))
    };
    let mut sizes = Vec::new();
    for at in [24, 20] {
        if long(&record.head, at) == u32::MAX {
            sizes.extend(next(8)?);
        }
    }
    let offset = match long(&record.head, 42) {
        u32::MAX => wide(&next(8)?, 0),
        offset => u64::from(offset),
    };
    let part = match short(&record.head, 34) {
        u16::MAX => long(&next(4)?, 0) as usize,
        part => usize::from(part),
    };
    let offset = position(part, offset).ok_or_else(|| invalid("目录已损坏"))?;
    match u32::try_from(offset) {
        Ok(offset) if offset != u32::MAX => {
            record.head[42..46].copy_from_slice(&offset.to_le_bytes());
        }
        _ => {
            record.head[42..46].copy_from_slice(&[0xFF; 4]);
            sizes.extend(offset.to_le_bytes());
        }
    }
    record.head[34..36].copy_from_slice(&[0; 2]);
    let mut extra = Vec::new();
    if !sizes.is_empty() {
        extra.extend([1, 0]);
        extra.extend((sizes.len() as u16).to_le_bytes());
        extra.extend(sizes);
    }
    // 别的附加数据照抄。
    let mut rest = &record.extra[..];
    while let Some((head, body)) = rest.split_first_chunk::<4>() {
        let length = usize::from(u16::from_le_bytes([head[2], head[3]]));
        let Some(body) = body.get(..length) else {
            break;
        };
        if head[..2] != [1, 0] {
            extra.extend(head);
            extra.extend(body);
        }
        rest = &rest[4 + length..];
    }
    let length = u16::try_from(extra.len()).map_err(|_| invalid("目录已损坏"))?;
    record.head[30..32].copy_from_slice(&length.to_le_bytes());
    Ok([&record.head[..], &record.name, &extra, &record.comment].concat())
}

/// 结尾的三条记录，一律用 64 位写法。
fn ending(count: u64, length: u64, start: u64) -> Vec<u8> {
    let mut end = Vec::new();
    end.extend(b"PK\x06\x06");
    end.extend(44_u64.to_le_bytes());
    end.extend([45, 0, 45, 0]);
    end.extend([0; 8]);
    for number in [count, count, length, start] {
        end.extend(number.to_le_bytes());
    }
    end.extend(b"PK\x06\x07");
    end.extend([0; 4]);
    end.extend((start + length).to_le_bytes());
    end.extend(1_u32.to_le_bytes());
    end.extend(b"PK\x05\x06");
    end.extend([0; 4]);
    end.extend([0xFF; 12]);
    end.extend([0; 2]);
    end
}

fn short(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn long(bytes: &[u8], at: usize) -> u32 {
    u32::from(short(bytes, at)) | u32::from(short(bytes, at + 2)) << 16
}

fn wide(bytes: &[u8], at: usize) -> u64 {
    u64::from(long(bytes, at)) | u64::from(long(bytes, at + 4)) << 32
}
