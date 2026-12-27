//! 照位置读文件的一小段，不用把几个 G 的文件整个放进内存。

use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use crate::bytes::SHORT;
use momobako_mutsuki_plugin_sdk::disk::{self, DiskFile};

/// 照位置读文件的一小段。
pub struct Reader {
    file: BufReader<DiskFile>,
    pub length: u64,
}

impl Reader {
    pub fn open(path: &Path) -> Result<Self, String> {
        let file = disk::open(path).map_err(|error| format!("读不出文件（{error}）"))?;
        let info = file.metadata();
        let length = info
            .map_err(|error| format!("读不出文件（{error}）"))?
            .len();
        Ok(Self {
            file: BufReader::new(file),
            length,
        })
    }

    pub fn at(&mut self, start: u64, length: u64) -> Result<Vec<u8>, String> {
        if start
            .checked_add(length)
            .is_none_or(|end| end > self.length)
        {
            return Err(SHORT.into());
        }
        let failed = |error: std::io::Error| format!("读不出文件（{error}）");
        let here = self.file.stream_position().map_err(failed)?;
        // 往前跳得近时不用重新读。
        match i64::try_from(start.wrapping_sub(here)) {
            Ok(ahead) if start >= here => self.file.seek_relative(ahead),
            _ => self.file.seek(SeekFrom::Start(start)).map(|_| ()),
        }
        .map_err(failed)?;
        let mut bytes = vec![0; length as usize];
        self.file.read_exact(&mut bytes).map_err(failed)?;
        Ok(bytes)
    }

    /// 一段的长度，PSB 有几处是八个字节。
    pub fn size(&mut self, start: u64, large: bool) -> Result<(u64, u64), String> {
        let wide = if large { 8 } else { 4 };
        let bytes = self.at(start, wide)?;
        let size = bytes
            .iter()
            .fold(0_u64, |sum, byte| sum << 8 | u64::from(*byte));
        let after = start + wide;
        if after.checked_add(size).is_none_or(|end| end > self.length) {
            return Err(SHORT.into());
        }
        Ok((after, size))
    }
}
