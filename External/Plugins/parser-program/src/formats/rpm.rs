//! RPM：资料在文件头的两段索引里，第二段才是软件的。后面的内容不解压，所以没有图标。

use std::path::Path;

use super::deb::architecture;
use crate::facts::{self, Facts, LINUX};
use crate::source::{u32_be, Source};

const LEAD: u64 = 96;
const MAX_ROWS: usize = 65_536;
const MAX_DATA: usize = 64 * 1024 * 1024;

struct Header {
    rows: Vec<u8>,
    data: Vec<u8>,
}

impl Header {
    /// 从 `at` 读一段，交回它和后面的位置。
    fn read(source: &Source, at: u64) -> Result<(Self, u64), String> {
        let head = source.read(at, 16)?;
        let count = u32_be(&head, 8).unwrap_or(0) as usize;
        let size = u32_be(&head, 12).unwrap_or(0) as usize;
        if !head.starts_with(&[0x8E, 0xAD, 0xE8]) || count > MAX_ROWS || size > MAX_DATA {
            return Err("安装包的资料不完整".into());
        }
        let rows = source.read(at + 16, count * 16)?;
        let from = at + 16 + rows.len() as u64;
        let data = source.read(from, size)?;
        Ok((Self { rows, data }, from + size as u64))
    }

    /// 一项在数据里的位置。
    fn place(&self, tag: u32) -> Option<usize> {
        let mut rows = self.rows.chunks_exact(16);
        let row = rows.find(|row| u32_be(row, 0) == Some(tag))?;
        Some(u32_be(row, 8)? as usize)
    }

    fn text(&self, tag: u32) -> Option<String> {
        let rest = self.data.get(self.place(tag)?..)?;
        let end = rest.iter().position(|byte| *byte == 0)?;
        let text = crate::text::decode(&rest[..end]);
        (!text.is_empty() && text != "(none)").then_some(text)
    }

    fn number(&self, tag: u32) -> Option<u32> {
        u32_be(&self.data, self.place(tag)?)
    }
}

pub fn read(path: &Path) -> Result<Facts, String> {
    let source = Source::open(path)?;
    if !source
        .read_some(0, 4)?
        .starts_with(&[0xED, 0xAB, 0xEE, 0xDB])
    {
        return Err("不是完整的安装包".into());
    }
    // 第一段是校验用的，后面补齐到八的倍数。
    let (_, end) = Header::read(&source, LEAD)?;
    let (header, _) = Header::read(&source, end.next_multiple_of(8))?;
    let vendor = header.text(1011).or_else(|| header.text(1015));
    Ok(Facts {
        title: header.text(1000),
        vendor: vendor.map(|name| super::deb::person(&name)),
        version: header.text(1001),
        platform: Some(LINUX),
        architecture: header.text(1022).and_then(|name| architecture(&name)),
        installer: Some("RPM"),
        released: header
            .number(1006)
            .and_then(|seconds| facts::date(i64::from(seconds))),
        license: header.text(1014),
        homepage: header.text(1020).filter(|url| url.starts_with("http")),
        ..Facts::default()
    })
}
