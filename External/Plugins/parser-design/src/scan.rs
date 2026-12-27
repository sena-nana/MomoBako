//! 在不认得结构的文件里找认得的东西：Affinity 末尾的 PNG，InDesign 和 Illustrator 的 XMP 说明。

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use memchr::memmem::Finder;
use momobako_mutsuki_plugin_sdk::disk;

/// 一次读这么多来找。
const WINDOW: usize = 4 * 1024 * 1024;
/// 最多找到文件的这个位置。
const MAX_SCANNED: u64 = 4 * 1024 * 1024 * 1024;
/// 同样的开头最多记几处。
const MAX_FOUND: usize = 256;

fn failed(error: std::io::Error) -> String {
    format!("读不出文件（{error}）")
}

/// 一串字节在文件里出现的位置。
pub fn find(path: &Path, needle: &[u8]) -> Result<Vec<u64>, String> {
    let mut file = disk::open(path).map_err(failed)?;
    let finder = Finder::new(needle);
    let mut found = Vec::new();
    let mut window = Vec::with_capacity(WINDOW + needle.len());
    // 窗口开头在文件的哪里。
    let mut start = 0_u64;
    while start < MAX_SCANNED && found.len() < MAX_FOUND {
        let read = (&mut file).take(WINDOW as u64).read_to_end(&mut window);
        if read.map_err(failed)? == 0 {
            break;
        }
        found.extend(finder.find_iter(&window).map(|at| start + at as u64));
        // 留一小段，免得正好断在中间；留下的比要找的短，不会重复找到。
        let kept = window.len().min(needle.len() - 1);
        let gone = window.len() - kept;
        window.drain(..gone);
        start += gone as u64;
    }
    found.truncate(MAX_FOUND);
    Ok(found)
}

/// 文件从 `start` 起的一段，最多 `most` 个字节。
pub fn read(path: &Path, start: u64, most: u64) -> Result<Vec<u8>, String> {
    let mut file = disk::open(path).map_err(failed)?;
    file.seek(SeekFrom::Start(start)).map_err(failed)?;
    let mut bytes = Vec::new();
    file.take(most).read_to_end(&mut bytes).map_err(failed)?;
    Ok(bytes)
}

/// 文件里嵌着的 PNG 里最大的一张。`most` 是一张最多多少字节。
pub fn largest_png(path: &Path, most: u64) -> Result<Option<Vec<u8>>, String> {
    let mut best: Option<(u64, u64)> = None;
    for at in find(path, b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")? {
        let head = read(path, at + 16, 8)?;
        let Ok(head) = <[u8; 8]>::try_from(head) else {
            continue;
        };
        let size = u64::from_be_bytes(head);
        let area = (size >> 32) * (size & 0xffff_ffff);
        if best.is_none_or(|(most, _)| area > most) {
            best = Some((area, at));
        }
    }
    let Some((_, at)) = best else {
        return Ok(None);
    };
    read(path, at, most).map(Some)
}
