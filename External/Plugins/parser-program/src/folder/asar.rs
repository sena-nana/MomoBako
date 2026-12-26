//! Electron 把网页部分装进一个 `app.asar`：开头是一份 JSON 目录，后面接着各文件的内容。

use std::path::Path;

use serde_json::Value;

use crate::source::{u32_le, Source};

const MAX_TABLE: usize = 16 * 1024 * 1024;
const MAX_FILE: usize = 4 * 1024 * 1024;

pub struct Asar {
    source: Source,
    /// 目录的原文，找有没有某个名字时直接搜它。
    table: String,
    start: u64,
}

impl Asar {
    pub fn open(path: &Path) -> Result<Self, String> {
        let source = Source::open(path)?;
        let head = source.read(0, 16)?;
        let (size, len) = (u32_le(&head, 4), u32_le(&head, 12));
        let (Some(size), Some(len)) = (size, len.filter(|len| *len as usize <= MAX_TABLE)) else {
            return Err("目录太大".into());
        };
        let table = String::from_utf8(source.read(16, len as usize)?);
        Ok(Self {
            table: table.map_err(|_| "目录不完整")?,
            start: 8 + u64::from(size),
            source,
        })
    }

    pub fn holds(&self, name: &str) -> bool {
        self.table.contains(&format!("\"{name}\""))
    }

    pub fn text(&self, path: &str) -> Option<String> {
        let table: Value = serde_json::from_str(&self.table).ok()?;
        let mut parts = path.split('/');
        let node = parts.try_fold(&table, |node, part| node.get("files")?.get(part))?;
        let at: u64 = node.get("offset")?.as_str()?.parse().ok()?;
        let len = usize::try_from(node.get("size")?.as_u64()?).ok()?;
        if len > MAX_FILE {
            return None;
        }
        let bytes = self.source.read(self.start.checked_add(at)?, len).ok()?;
        Some(crate::text::decode(&bytes))
    }
}
