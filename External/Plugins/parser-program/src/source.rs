//! 有上限地读文件：按位置取一段，取多少事先说好，坏文件写的长度再大也不会照着开内存。

use momobako_mutsuki_plugin_sdk::disk::{self, DiskFile};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// 一次最多取这么多字节。
pub const MAX_READ: usize = 64 * 1024 * 1024;
/// 文件读不出来时说的，和「内容不对」区分开：这种过一会儿再试可能就好了。
pub const UNREADABLE: &str = "读不出文件";

/// 打开着的一个文件，或者已经在内存里的一段。
pub struct Source {
    place: Place,
    len: u64,
}

enum Place {
    File(DiskFile),
    Memory(Vec<u8>),
}

impl Source {
    /// 只开普通文件：管道、设备会让读一直等下去。
    pub fn open(path: &Path) -> Result<Self, String> {
        let unreadable = |error| format!("{UNREADABLE}（{error}）");
        let info = std::fs::metadata(path).map_err(unreadable)?;
        if !info.is_file() {
            return Err("不是普通文件".into());
        }
        let file = disk::open(path).map_err(unreadable)?;
        Ok(Self {
            place: Place::File(file),
            len: info.len(),
        })
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self {
            len: bytes.len() as u64,
            place: Place::Memory(bytes),
        }
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    /// 从 `at` 起正好取 `len` 字节，不够就是错。
    pub fn read(&self, at: u64, len: usize) -> Result<Vec<u8>, String> {
        let end = at.checked_add(len as u64);
        if len > MAX_READ || end.is_none_or(|end| end > self.len) {
            return Err("文件不完整，或者里面写的位置不对".into());
        }
        let mut file = match &self.place {
            Place::File(file) => file,
            Place::Memory(bytes) => return Ok(bytes[at as usize..at as usize + len].to_vec()),
        };
        let mut bytes = vec![0; len];
        file.seek(SeekFrom::Start(at))
            .and_then(|_| file.read_exact(&mut bytes))
            .map_err(|error| format!("{UNREADABLE}（{error}）"))?;
        Ok(bytes)
    }

    /// 从 `at` 起最多取 `len` 字节，到文件尾为止。
    pub fn read_some(&self, at: u64, len: usize) -> Result<Vec<u8>, String> {
        let rest = usize::try_from(self.len.saturating_sub(at)).unwrap_or(MAX_READ);
        self.read(at.min(self.len), len.min(rest).min(MAX_READ))
    }

    /// 从 `at` 起往后顺着读，边读边解压时用。
    pub fn stream(&self, at: u64) -> Result<Box<dyn Read + '_>, String> {
        let at = at.min(self.len);
        let mut file = match &self.place {
            Place::File(file) => file,
            Place::Memory(bytes) => return Ok(Box::new(&bytes[at as usize..])),
        };
        file.seek(SeekFrom::Start(at))
            .map_err(|error| format!("{UNREADABLE}（{error}）"))?;
        Ok(Box::new(std::io::BufReader::new(file.take(self.len - at))))
    }
}

/// 整个读进来，超过 `most` 字节的不读。
pub fn small_file(path: &Path, most: u64) -> Result<Vec<u8>, String> {
    let source = Source::open(path)?;
    if source.len() > most {
        return Err("文件太大".into());
    }
    source.read(0, source.len() as usize)
}

/// 解压时最多取 `most` 字节，多出来的当作坏文件。
pub fn read_capped(reader: impl Read, most: u64) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let read = reader.take(most + 1).read_to_end(&mut bytes);
    read.map_err(|error| format!("解不开（{error}）"))?;
    if bytes.len() as u64 > most {
        return Err("解开后太大".into());
    }
    Ok(bytes)
}

fn array<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at.checked_add(N)?)?.try_into().ok()
}

pub fn u16_le(bytes: &[u8], at: usize) -> Option<u16> {
    array(bytes, at).map(u16::from_le_bytes)
}

pub fn u32_le(bytes: &[u8], at: usize) -> Option<u32> {
    array(bytes, at).map(u32::from_le_bytes)
}

pub fn u64_le(bytes: &[u8], at: usize) -> Option<u64> {
    array(bytes, at).map(u64::from_le_bytes)
}

pub fn u16_be(bytes: &[u8], at: usize) -> Option<u16> {
    array(bytes, at).map(u16::from_be_bytes)
}

pub fn u32_be(bytes: &[u8], at: usize) -> Option<u32> {
    array(bytes, at).map(u32::from_be_bytes)
}

pub fn u64_be(bytes: &[u8], at: usize) -> Option<u64> {
    array(bytes, at).map(u64::from_be_bytes)
}

/// `needle` 第一次出现的位置。
pub fn find(bytes: &[u8], needle: &[u8]) -> Option<usize> {
    bytes
        .windows(needle.len())
        .position(|window| window == needle)
}

/// 开一个 XZ 解压器。字典多大解压时就要占多少内存，开头那一块写的字典超过 128 MB 的不解。
pub fn xz<'a>(mut reader: impl Read + 'a, several: bool) -> Result<impl Read + 'a, String> {
    const LARGEST: u8 = 30;
    // 文件头 12 字节，块头最多 1024 字节。
    let mut head = Vec::new();
    let read = reader.by_ref().take(12 + 1024).read_to_end(&mut head);
    read.map_err(|error| format!("解不开（{error}）"))?;
    let dictionary = xz_dictionary(&head).ok_or("压缩数据的头不对")?;
    if dictionary > LARGEST {
        return Err("解压要的内存太多".into());
    }
    let whole = std::io::Cursor::new(head).chain(reader);
    Ok(lzma_rust2::XzReader::new(whole, several))
}

/// 第一块写的字典大小（一个字节的代号）。
fn xz_dictionary(head: &[u8]) -> Option<u8> {
    const LZMA2: u64 = 0x21;
    fn number(head: &[u8], at: &mut usize) -> Option<u64> {
        let mut value = 0;
        for shift in (0..63).step_by(7) {
            let byte = *head.get(*at)?;
            *at += 1;
            value |= u64::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }
    if *head.get(12)? == 0 {
        // 空的，没有块。
        return Some(0);
    }
    let flags = *head.get(13)?;
    let mut at = 14;
    for bit in [0x40, 0x80] {
        if flags & bit != 0 {
            number(head, &mut at)?;
        }
    }
    for _ in 0..=flags & 3 {
        let (id, len) = (number(head, &mut at)?, number(head, &mut at)?);
        if id == LZMA2 {
            return head.get(at).copied();
        }
        at = at.checked_add(usize::try_from(len).ok()?)?;
    }
    None
}
