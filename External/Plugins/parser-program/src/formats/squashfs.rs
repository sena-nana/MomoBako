//! 只读 SquashFS 4 里的几个小文件，给 AppImage 用。
//!
//! 索引节点和目录分别存成一串各自压缩的 8 KB 小块，引用写成「哪一块、块里第几个字节」。文件内容按大块存，
//! 尾巴合在共用的碎块里。

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::source::{read_capped, u16_le, u32_le, u64_le, xz, Source};

const META: usize = 8192;
/// 一个目录最多读这么多字节，一个文件也只读这么大。
const MAX_DIRECTORY: usize = 4 * 1024 * 1024;
const MAX_FILE: u64 = 16 * 1024 * 1024;
/// 记住这么多解开的小块。
const MAX_CACHED: usize = 256;

pub struct Squash<'a> {
    source: &'a Source,
    start: u64,
    block: u32,
    compressor: u16,
    root: u64,
    inodes: u64,
    directories: u64,
    fragments: u64,
    /// 解开的小块和下一块的位置。
    cache: RefCell<HashMap<u64, (Rc<Vec<u8>>, u64)>>,
}

pub struct Item {
    pub name: String,
    pub inode: u64,
}

pub enum Node {
    Folder {
        block: u32,
        offset: usize,
        size: usize,
    },
    File {
        start: u64,
        size: u64,
        fragment: u32,
        offset: u32,
        blocks: Vec<u32>,
    },
    Link(String),
    Other,
}

impl<'a> Squash<'a> {
    pub fn open(source: &'a Source, start: u64) -> Result<Self, String> {
        let head = source.read(start, 96)?;
        let field = |at| u64_le(&head, at).unwrap_or(0);
        let block = u32_le(&head, 12).unwrap_or(0);
        let version = u16_le(&head, 28);
        if !head.starts_with(b"hsqs")
            || version != Some(4)
            || !(4096..=1024 * 1024).contains(&block)
        {
            return Err("里面的文件读不了".into());
        }
        Ok(Self {
            source,
            start,
            block,
            compressor: u16_le(&head, 20).unwrap_or(0),
            root: field(32),
            inodes: field(64),
            directories: field(72),
            fragments: field(80),
            cache: RefCell::default(),
        })
    }

    fn unpack(&self, bytes: &[u8], most: u64) -> Result<Vec<u8>, String> {
        match self.compressor {
            1 => read_capped(flate2::read::ZlibDecoder::new(bytes), most),
            4 => read_capped(xz(bytes, false)?, most),
            6 => {
                let decoder = zstd::Decoder::new(bytes).map_err(|error| error.to_string())?;
                read_capped(decoder, most)
            }
            _ => Err("里面的压缩方式不认得".into()),
        }
    }

    /// 一个小块和下一块的位置，`at` 从文件系统开头算。
    fn meta(&self, at: u64) -> Result<(Rc<Vec<u8>>, u64), String> {
        if let Some((block, next)) = self.cache.borrow().get(&at) {
            return Ok((block.clone(), *next));
        }
        let place = self.start.checked_add(at).ok_or("里面的位置不对")?;
        let head = u16_le(&self.source.read(place, 2)?, 0).unwrap_or(0);
        let len = usize::from(head & 0x7FFF);
        if len == 0 {
            return Err("里面的目录是空的".into());
        }
        let stored = self.source.read(place + 2, len)?;
        let plain = if head & 0x8000 != 0 {
            stored
        } else {
            self.unpack(&stored, META as u64)?
        };
        let found = (Rc::new(plain), at + 2 + len as u64);
        let mut cache = self.cache.borrow_mut();
        if cache.len() >= MAX_CACHED {
            cache.clear();
        }
        cache.insert(at, found.clone());
        Ok(found)
    }

    /// 从某一块的某个字节起取 `len` 字节，不够时接着读下一块。
    fn meta_bytes(&self, block: u64, offset: usize, len: usize) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::with_capacity(len.min(META));
        let (mut at, mut offset) = (block, offset);
        while bytes.len() < len {
            let (plain, next) = self.meta(at)?;
            let rest = plain.get(offset..).ok_or("里面的位置不对")?;
            bytes.extend(&rest[..rest.len().min(len - bytes.len())]);
            (at, offset) = (next, 0);
        }
        Ok(bytes)
    }

    pub fn node(&self, inode: u64) -> Result<Node, String> {
        let bad = || "里面的文件表不完整".to_string();
        let (block, offset) = (
            self.inodes.saturating_add(inode >> 16),
            (inode & 0xFFFF) as usize,
        );
        let get = |len| self.meta_bytes(block, offset, len);
        let kind = u16_le(&get(2)?, 0).ok_or_else(bad)?;
        let number = |bytes: &[u8], at| u32_le(bytes, at).ok_or_else(bad);
        let short = |bytes: &[u8], at| u16_le(bytes, at).map(usize::from).ok_or_else(bad);
        Ok(match kind {
            1 => {
                let head = get(32)?;
                Node::Folder {
                    block: number(&head, 16)?,
                    size: short(&head, 24)?,
                    offset: short(&head, 26)?,
                }
            }
            8 => {
                let head = get(40)?;
                Node::Folder {
                    size: number(&head, 20)? as usize,
                    block: number(&head, 24)?,
                    offset: short(&head, 34)?,
                }
            }
            2 | 9 => {
                let long = kind == 9;
                let head_len = if long { 56 } else { 32 };
                let head = get(head_len)?;
                let (start, size, tail) = if long {
                    let start = u64_le(&head, 16).ok_or_else(bad)?;
                    (start, u64_le(&head, 24).ok_or_else(bad)?, 44)
                } else {
                    (
                        u64::from(number(&head, 16)?),
                        u64::from(number(&head, 28)?),
                        20,
                    )
                };
                if size > MAX_FILE {
                    return Err("里面的文件太大".into());
                }
                let fragment = number(&head, tail)?;
                let whole = size / u64::from(self.block);
                let rest = size % u64::from(self.block) != 0 && fragment == u32::MAX;
                let count = whole as usize + usize::from(rest);
                let rows = get(head_len + count * 4)?;
                Node::File {
                    start,
                    size,
                    fragment,
                    offset: number(&head, tail + 4)?,
                    blocks: (0..count)
                        .filter_map(|at| u32_le(&rows, head_len + at * 4))
                        .collect(),
                }
            }
            3 | 10 => {
                let len = number(&get(24)?, 20)?.min(4096) as usize;
                let text = get(24 + len)?;
                Node::Link(String::from_utf8_lossy(&text[24..]).into_owned())
            }
            _ => Node::Other,
        })
    }

    pub fn list(&self, inode: u64) -> Result<Vec<Item>, String> {
        let Node::Folder {
            block,
            offset,
            size,
        } = self.node(inode)?
        else {
            return Err("不是文件夹".into());
        };
        // 写着的大小比实际多 3。
        let size = size.saturating_sub(3).min(MAX_DIRECTORY);
        let bytes = self.meta_bytes(
            self.directories.saturating_add(u64::from(block)),
            offset,
            size,
        )?;
        let mut items = Vec::new();
        let mut at = 0;
        while let (Some(count), Some(start)) = (u32_le(&bytes, at), u32_le(&bytes, at + 4)) {
            at += 12;
            for _ in 0..=count.min(255) {
                let (Some(offset), Some(len)) = (u16_le(&bytes, at), u16_le(&bytes, at + 6)) else {
                    return Ok(items);
                };
                let end = at + 8 + usize::from(len) + 1;
                let Some(name) = bytes.get(at + 8..end) else {
                    return Ok(items);
                };
                items.push(Item {
                    name: String::from_utf8_lossy(name).into_owned(),
                    inode: u64::from(start) << 16 | u64::from(offset),
                });
                at = end;
            }
        }
        Ok(items)
    }

    pub fn root(&self) -> u64 {
        self.root
    }

    /// 按路径找，跟着链接走。
    pub fn find(&self, path: &str) -> Option<u64> {
        let mut path = path.to_string();
        for _ in 0..8 {
            let mut inode = self.root;
            let mut parts = path
                .split('/')
                .filter(|part| !part.is_empty() && *part != ".");
            let mut walked: Vec<String> = Vec::new();
            let mut link = None;
            while let Some(part) = parts.next() {
                let items = self.list(inode).ok()?;
                inode = items.into_iter().find(|item| item.name == part)?.inode;
                if let Node::Link(to) = self.node(inode).ok()? {
                    let rest: Vec<&str> = parts.collect();
                    let to = if to.starts_with('/') {
                        to
                    } else {
                        format!("{}/{to}", walked.join("/"))
                    };
                    link = Some(tidy(&format!("{to}/{}", rest.join("/")))?);
                    break;
                }
                walked.push(part.to_string());
            }
            match link {
                Some(to) => path = to,
                None => return Some(inode),
            }
        }
        None
    }

    pub fn file(&self, inode: u64) -> Result<Vec<u8>, String> {
        let Node::File {
            start,
            size,
            fragment,
            offset,
            blocks,
        } = self.node(inode)?
        else {
            return Err("不是文件".into());
        };
        let mut bytes = Vec::new();
        let mut at = self.start.saturating_add(start);
        for block in blocks {
            let len = u64::from(block & 0xFF_FFFF);
            let want = (size - bytes.len() as u64).min(u64::from(self.block)) as usize;
            if len == 0 {
                // 全是 0 的一块不存。
                bytes.resize(bytes.len() + want, 0);
                continue;
            }
            let mut plain = self.block_at(at, block)?;
            plain.truncate(want);
            bytes.extend(plain);
            at += len;
        }
        let rest = (size as usize).saturating_sub(bytes.len());
        if rest > 0 && fragment != u32::MAX {
            let shared = self.fragment(fragment)?;
            let from = offset as usize;
            bytes.extend(shared.get(from..from + rest).ok_or("里面的文件不完整")?);
        }
        Ok(bytes)
    }

    fn block_at(&self, at: u64, size: u32) -> Result<Vec<u8>, String> {
        let stored = self.source.read(at, (size & 0xFF_FFFF) as usize)?;
        if size & 0x100_0000 != 0 {
            return Ok(stored);
        }
        self.unpack(&stored, u64::from(self.block))
    }

    fn fragment(&self, index: u32) -> Result<Vec<u8>, String> {
        let bad = "里面的文件表不完整";
        // 512 条一块，前面还有一张写着各块在哪的表。
        let row = self
            .start
            .saturating_add(self.fragments)
            .saturating_add(u64::from(index / 512) * 8);
        let block = u64_le(&self.source.read(row, 8)?, 0).ok_or(bad)?;
        let entry = self.meta_bytes(block, (index % 512) as usize * 16, 16)?;
        let start = u64_le(&entry, 0).ok_or(bad)?;
        let size = u32_le(&entry, 8).ok_or(bad)?;
        self.block_at(self.start.saturating_add(start), size)
    }
}

/// 收掉路径里的 `.` 和 `..`，走出顶层的不要。
fn tidy(path: &str) -> Option<String> {
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}
