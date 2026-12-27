//! 打开字体文件：认文件头，压缩过的网页字体（WOFF、WOFF2）解成普通的，普通的映射进内存。
//!
//! 中日韩字体常有几十兆，映射以后只有真正读到的那几张表会从磁盘进来，同步几百款也不慢。

use std::{ops::Deref, path::Path};

use memmap2::Mmap;
use momobako_mutsuki_plugin_sdk::disk;
use ttf_parser::Face;

use crate::charset::{u16_at, u32_at};

/// 文件和解压以后都最多这么大，和宿主的上限一样。
const MAX_FONT_BYTES: u64 = 256 * 1024 * 1024;
/// 字体集合最多看这么多款。
const MAX_FACES: u32 = 64;

/// 打开的一个字体文件，内容已经是普通的 TrueType、OpenType 或字体集合。
pub struct FontFile {
    bytes: Bytes,
}

enum Bytes {
    Mapped(Mmap),
    Unpacked(Vec<u8>),
}

impl Deref for FontFile {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match &self.bytes {
            Bytes::Mapped(bytes) => bytes,
            Bytes::Unpacked(bytes) => bytes,
        }
    }
}

impl FontFile {
    pub fn open(path: &Path) -> Result<Self, String> {
        let unreadable = |error| format!("读不出文件（{error}）");
        let file = disk::open(path).map_err(unreadable)?;
        let size = file.metadata().map_err(unreadable)?.len();
        if size > MAX_FONT_BYTES {
            return Err("字体文件太大".into());
        }
        if size < 12 {
            return Err("不是能识别的字体文件".into());
        }
        // SAFETY: 映射只在这次调用里用，只当字节读。读的时候文件被别的程序截短会弄崩这个进程，
        // 和坏文件弄崩它一样，由宿主重新拉起。
        let mapped = unsafe { Mmap::map(file.as_file()) }.map_err(unreadable)?;
        let bytes = match &mapped[..4] {
            b"wOFF" => Bytes::Unpacked(unpack_woff(&mapped)?),
            b"wOF2" => Bytes::Unpacked(unpack_woff2(&mapped)?),
            [0, 1, 0, 0] | b"OTTO" | b"true" | b"ttcf" => Bytes::Mapped(mapped),
            _ => return Err("不是能识别的字体文件".into()),
        };
        Ok(Self { bytes })
    }

    /// 改写过的一份解压结果。
    pub fn from_unpacked(bytes: Vec<u8>) -> Self {
        Self {
            bytes: Bytes::Unpacked(bytes),
        }
    }

    /// 是不是解压出来的：宿主读不了原文件，要另写一份。
    pub fn unpacked(&self) -> bool {
        matches!(self.bytes, Bytes::Unpacked(_))
    }

    /// 单个字体是一款，集合里有几款算几款。
    pub fn faces(&self) -> u32 {
        ttf_parser::fonts_in_collection(self).map_or(1, |count| count.min(MAX_FACES))
    }

    pub fn face(&self, index: u32) -> Result<Face<'_>, String> {
        Face::parse(self, index).map_err(|error| format!("字体文件坏了（{error}）"))
    }
}

/// WOFF 每张表各压各的。先把表头里写的大小加起来，太大的不解。
fn unpack_woff(data: &[u8]) -> Result<Vec<u8>, String> {
    let tables = usize::from(u16_at(data, 12).unwrap_or(0));
    let mut total = 0;
    for table in 0..tables {
        let entry = 44 + table * 20;
        let (Some(packed), Some(size)) = (u32_at(data, entry + 8), u32_at(data, entry + 12)) else {
            return Err("网页字体的表头不完整".into());
        };
        if packed > size {
            return Err("网页字体的表头不对".into());
        }
        total += u64::from(size);
    }
    if total > MAX_FONT_BYTES {
        return Err("字体解压以后太大".into());
    }
    wuff::decompress_woff1(data).map_err(|error| format!("网页字体解不开（{error}）"))
}

/// WOFF2 的大小由 `wuff` 把关：解压以后最多 128 MB，压缩比最多 100。
fn unpack_woff2(data: &[u8]) -> Result<Vec<u8>, String> {
    wuff::decompress_woff2(data).map_err(|error| format!("网页字体解不开（{error}）"))
}
