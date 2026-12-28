//! 分卷：从名字认出一套里的各卷，把几卷接成一个能随意跳转的文件。
//!
//! 认四种写法：`包.7z.001`、`包.part1.rar`、`包.rar` 加 `包.r00`、`包.zip` 加 `包.z01`。RAR 由它自己的库接下一卷，
//! 别的在这里接。

use momobako_mutsuki_plugin_sdk::disk::{self, DiskFile};
use std::cmp::Ordering;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::split_zip;

/// 名字里的分卷写法。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// `包.7z.001`，从 1 数，原样切开。
    Numbered,
    /// `包.part1.rar`，从 1 数。
    RarPart,
    /// `包.rar` 是第 1 卷，`包.r00` 是第 2 卷。
    RarOld,
    /// `包.z01` 是第 1 卷，`包.zip` 是最后一卷。
    ZipSplit,
}

/// 一个文件名说的是哪一套的第几卷。`包.zip` 的编号要看旁边有几卷，先写 0。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VolumeName {
    pub style: Style,
    /// 去掉卷号后的名字，`海雾素材包.7z`。
    pub set: String,
    pub number: u32,
}

/// 从文件名认卷号。`包.rar` 和 `包.zip` 单看名字分不出是不是分卷，不算。
pub fn volume_name(name: &str) -> Option<VolumeName> {
    let (stem, last) = name.rsplit_once('.')?;
    let last = last.to_ascii_lowercase();
    let of = |style, set: String, number| Some(VolumeName { style, set, number });
    if last.len() >= 3 && last.bytes().all(|byte| byte.is_ascii_digit()) {
        // `合同.2024` 不是分卷：前面还得是压缩包的扩展名。RAR 的库接不了原样切开的，不认。
        let known = stem.rsplit_once('.').is_some_and(|(_, inner)| {
            let inner = inner.to_ascii_lowercase();
            ["7z", "zip", "tar", "gz", "tgz", "bz2", "xz", "zst", "iso"].contains(&inner.as_str())
        });
        let number = last.parse().ok().filter(|number| *number > 0)?;
        return known.then(|| of(Style::Numbered, stem.to_string(), number))?;
    }
    if last == "rar" {
        let (base, part) = stem.rsplit_once('.')?;
        let digits = part.to_ascii_lowercase();
        let digits = digits.strip_prefix("part")?;
        let number = digits.parse().ok().filter(|number| *number > 0)?;
        return of(Style::RarPart, format!("{base}.rar"), number);
    }
    let (letter, digits) = (last.chars().next()?, last.get(1..)?);
    if digits.len() < 2 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let number = digits.parse::<u32>().ok()?;
    match letter {
        'r' => of(Style::RarOld, format!("{stem}.rar"), number + 2),
        'z' if number > 0 => of(Style::ZipSplit, format!("{stem}.zip"), number),
        _ => None,
    }
}

/// 一套分卷：按次序排好的每一卷。
#[derive(Clone, Debug)]
pub struct VolumeSet {
    pub set: String,
    pub parts: Vec<(u32, PathBuf)>,
    /// 最后一卷的编号说不准：只是接着前面数的，中间可能还缺。
    unsure: bool,
}

impl VolumeSet {
    /// 中间缺的卷号。最后一卷缺没缺从名字看不出来。
    pub fn missing(&self) -> Vec<u32> {
        let last = self.parts.last().map_or(0, |(number, _)| *number);
        (1..last)
            .filter(|number| self.parts.iter().all(|(have, _)| have != number))
            .collect()
    }

    /// 这个文件是第几卷，说不准的没有。
    pub fn number_of(&self, path: &Path) -> Option<u32> {
        let sure = self.parts.len() - usize::from(self.unsure);
        let found = self.parts[..sure].iter().find(|(_, part)| part == path);
        found.map(|(number, _)| *number)
    }

    pub fn paths(&self) -> Vec<PathBuf> {
        self.parts.iter().map(|(_, path)| path.clone()).collect()
    }
}

/// 名字上看不出卷号，也可能是一套里的一个：老式分卷的 `包.rar` 和 `包.zip`。
pub fn may_be_one(path: &Path) -> bool {
    let extension = path.extension().and_then(|extension| extension.to_str());
    extension.is_some_and(|extension| {
        ["rar", "zip"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// 这个文件属于哪一套。旁边没有别的卷、名字也不带卷号的交回空。
pub fn volumes_of(path: &Path) -> Option<VolumeSet> {
    let name = path.file_name()?.to_str()?;
    let folder = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty());
    let folder = folder.unwrap_or(Path::new("."));
    let lower = name.to_lowercase();
    let own = volume_name(name);
    let (style, set) = match &own {
        Some(own) => (own.style, own.set.clone()),
        None if lower.ends_with(".rar") => (Style::RarOld, name.to_string()),
        None if lower.ends_with(".zip") => (Style::ZipSplit, name.to_string()),
        None => return None,
    };
    let same = |other: &str| other.to_lowercase() == set.to_lowercase();
    let mut parts = Vec::new();
    let mut whole = None;
    for entry in disk::read_dir(folder).ok()? {
        let file = entry.file_name();
        let Some(file) = file.to_str() else { continue };
        match volume_name(file) {
            Some(other) if other.style == style && same(&other.set) => {
                parts.push((other.number, folder.join(file)));
            }
            None if same(file) => whole = Some(folder.join(file)),
            _ => {}
        }
    }
    parts.sort();
    let mut unsure = false;
    match (style, whole) {
        // 只有 `包.rar` 或 `包.zip` 自己，就是普通的一个包。
        (Style::RarOld | Style::ZipSplit, Some(_)) if parts.is_empty() => return None,
        (Style::RarOld, Some(whole)) => parts.insert(0, (1, whole)),
        (Style::ZipSplit, Some(whole)) => {
            // 前面有几卷不等于它是第几卷：别的卷可能还没放进来，它自己的结尾写着。
            let before = parts.last().map_or(0, |(number, _)| *number);
            let gap = parts.len() < before as usize;
            let written = split_zip::last_number(&whole).filter(|number| *number > before);
            unsure = gap || written.is_none();
            parts.push((written.unwrap_or(before + 1), whole));
        }
        _ => {}
    }
    Some(VolumeSet { set, parts, unsure })
}

/// 几卷接成的一个文件。`tail` 是接在最后的一段内存，改写过的 ZIP 目录放在这里。
pub struct Joined {
    parts: Vec<(DiskFile, u64)>,
    tail: Vec<u8>,
    starts: Vec<u64>,
    length: u64,
    at: u64,
}

impl Joined {
    pub fn open(paths: &[PathBuf]) -> io::Result<Self> {
        let mut parts = Vec::new();
        for path in paths {
            let file = disk::open(path)?;
            let length = file.metadata()?.len();
            parts.push((file, length));
        }
        let mut joined = Self {
            parts,
            tail: Vec::new(),
            starts: Vec::new(),
            length: 0,
            at: 0,
        };
        for (_, length) in &joined.parts {
            joined.starts.push(joined.length);
            joined.length += length;
        }
        Ok(joined)
    }

    pub fn length(&self) -> u64 {
        self.length
    }

    /// 第几卷（从 0 数）里的位置，换成整个文件里的位置。
    pub fn position(&self, part: usize, offset: u64) -> Option<u64> {
        self.starts.get(part)?.checked_add(offset)
    }

    /// 扔掉 `length` 以后的内容，换成 `tail`。
    pub fn replace_tail(&mut self, length: u64, tail: Vec<u8>) {
        self.length = length + tail.len() as u64;
        self.tail = tail;
    }
}

impl Read for Joined {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.at >= self.length || buffer.is_empty() {
            return Ok(0);
        }
        let body = self.length - self.tail.len() as u64;
        if self.at >= body {
            let count = (&self.tail[(self.at - body) as usize..]).read(buffer)?;
            self.at += count as u64;
            return Ok(count);
        }
        let index = self.starts.partition_point(|start| *start <= self.at) - 1;
        let (file, length) = &mut self.parts[index];
        let inside = self.at - self.starts[index];
        let left = (*length - inside).min(body - self.at);
        let wanted = buffer
            .len()
            .min(usize::try_from(left).unwrap_or(usize::MAX));
        file.seek(SeekFrom::Start(inside))?;
        let count = file.read(&mut buffer[..wanted])?;
        if count == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.at += count as u64;
        Ok(count)
    }
}

impl Seek for Joined {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(offset) => self.length.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.at.checked_add_signed(offset),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

/// 自然顺序：数字按大小比，`page2` 排在 `page10` 前面，不分大小写。
pub fn natural_order(left: &str, right: &str) -> Ordering {
    natural_key(left).cmp(&natural_key(right))
}

fn natural_key(name: &str) -> Vec<(u8, u128, char)> {
    let mut key = Vec::new();
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        let Some(digit) = c.to_digit(10) else {
            key.extend(c.to_lowercase().map(|c| (1, 0, c)));
            continue;
        };
        let mut number = u128::from(digit);
        while let Some(digit) = chars.peek().and_then(|c| c.to_digit(10)) {
            number = number.saturating_mul(10).saturating_add(u128::from(digit));
            chars.next();
        }
        key.push((0, number, '0'));
    }
    key
}
