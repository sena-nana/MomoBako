//! 各种压缩包的统一读法：打开时列出里面有什么，再按编号把其中几个写成文件。
//!
//! 按文件头认格式，扩展名写错的也打得开。整包一起压的（7z、RAR 的固实包，`.tar.gz` 这类）只能从头往后解，所以
//! 要取的几个一次说清，一趟写完；ZIP 可以直接跳过去。

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::directory::{self, RawEntry, TarWalk};
use crate::iso::{self, Extents};
use crate::job::{Ticket, Watched};
use crate::names;
use crate::rar::{self, Fault, Rar};
use crate::split_zip;
use crate::stamp;
use crate::volumes::{volumes_of, Joined, VolumeSet};
use momobako_mutsuki_plugin_sdk::disk;

/// 包里的一个文件或文件夹。
#[derive(Clone, Debug)]
pub struct Entry {
    /// 规整过的路径，用 `/` 分隔。名字不能用的是空的，也取不出来。
    pub path: String,
    /// 解开后多大。单个压缩的文件（`.xz`、`.zst`）自己没写，不知道。
    pub size: Option<u64>,
    pub directory: bool,
    pub encrypted: bool,
    pub modified: Option<String>,
}

/// 为什么没打开。
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// 要密码。`wrong` 是给过的不对，`names_hidden` 是连文件名也加了密。
    Password {
        wrong: bool,
        names_hidden: bool,
    },
    Failed(String),
}

impl From<String> for Refusal {
    fn from(reason: String) -> Self {
        Self::Failed(reason)
    }
}

/// 外面那层压缩。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Packing {
    Plain,
    Gzip,
    Bzip2,
    Xz,
    Zstd,
}

impl Packing {
    fn label(self) -> &'static str {
        match self {
            Self::Plain => "",
            Self::Gzip => "GZIP",
            Self::Bzip2 => "BZIP2",
            Self::Xz => "XZ",
            Self::Zstd => "ZSTD",
        }
    }

    fn open<'a>(self, reader: impl Read + 'a) -> Result<Box<dyn Read + 'a>, String> {
        Ok(match self {
            Self::Plain => Box::new(reader),
            Self::Gzip => Box::new(flate2::read::MultiGzDecoder::new(reader)),
            Self::Bzip2 => Box::new(bzip2::read::MultiBzDecoder::new(reader)),
            Self::Xz => Box::new(lzma_rust2::XzReader::new(reader, true)),
            Self::Zstd => Box::new(zstd::Decoder::new(reader).map_err(read_reason)?),
        })
    }
}

enum Format {
    Zip,
    Seven(Box<sevenz_rust2::Archive>),
    Rar,
    Tar(Packing),
    /// 单独一个文件压出来的。
    Single(Packing),
    Iso(Vec<Extents>),
}

/// 一个打开过的压缩包。取内容时重新打开文件。
pub struct Container {
    /// 按次序排好的各卷，不分卷的只有一个。
    pub parts: Vec<PathBuf>,
    pub entries: Vec<Entry>,
    /// 只能从头往后解。
    pub solid: bool,
    format: Format,
    /// RAR 里和别的条目相同的文件，取的时候换成那一个。
    same_as: BTreeMap<usize, usize>,
    /// 对得上的密码，按包里用的编码。
    password: Option<Vec<u8>>,
}

/// 读到的东西：各卷接起来，带缓冲。
type Source = BufReader<Joined>;

impl Container {
    /// 打开并列出里面有什么。有加密的文件时先拿最省事的一个试密码，对了才算打开。
    pub fn open(path: &Path, password: Option<&str>, ticket: &Ticket) -> Result<Self, Refusal> {
        let set = volumes_of(path);
        if let Some(missing) = set
            .as_ref()
            .map(VolumeSet::missing)
            .filter(|it| !it.is_empty())
        {
            return Err(Refusal::Failed(missing_reason(&missing)));
        }
        let parts = set
            .as_ref()
            .map_or_else(|| vec![path.to_path_buf()], VolumeSet::paths);
        let password = password.filter(|password| !password.is_empty());
        let opened = Self::read(&parts, password, ticket);
        match opened {
            Err(Refusal::Failed(reason)) if set.is_some() => {
                ticket.check()?;
                Err(Refusal::Failed(format!("{reason}；也可能是后面还有卷不在")))
            }
            opened => opened,
        }
    }

    /// 只看目录，不管内容有没有加密。
    pub fn peek(path: &Path, ticket: &Ticket) -> Result<Self, String> {
        let set = volumes_of(path);
        if let Some(missing) = set
            .as_ref()
            .map(VolumeSet::missing)
            .filter(|it| !it.is_empty())
        {
            return Err(missing_reason(&missing));
        }
        let parts = set.map_or_else(|| vec![path.to_path_buf()], |set| set.paths());
        Self::list(&parts, None, ticket).map_err(|refusal| match refusal {
            Refusal::Failed(reason) => reason,
            Refusal::Password { .. } => "文件名加了密，要密码才看得到".into(),
        })
    }

    fn read(parts: &[PathBuf], password: Option<&str>, ticket: &Ticket) -> Result<Self, Refusal> {
        let mut container = Self::list(parts, password, ticket)?;
        container.unlock(password, ticket)?;
        Ok(container)
    }

    fn list(parts: &[PathBuf], password: Option<&str>, ticket: &Ticket) -> Result<Self, Refusal> {
        let mut head = [0; 512];
        let mut source = open_source(parts)?;
        let filled = fill(&mut source, &mut head).map_err(read_reason)?;
        let packing = packing_of(&head);
        let mut same_as = BTreeMap::new();
        let (format, raw, solid) = if head.starts_with(b"PK") {
            (Format::Zip, zip_entries(parts)?, false)
        } else if head.starts_with(b"7z\xBC\xAF\x27\x1C") {
            let (archive, entries) = seven_entries(source, password)?;
            let solid = archive.is_solid;
            (Format::Seven(Box::new(archive)), entries, solid)
        } else if head.starts_with(b"Rar!\x1A\x07") {
            let listing = rar::list(&parts[0], password, ticket)?;
            same_as = listing.same_as;
            (Format::Rar, listing.items, listing.solid)
        } else if filled == head.len() && directory::tar_header(&head) {
            (
                Format::Tar(Packing::Plain),
                tar_entries(parts, Packing::Plain, ticket)?,
                false,
            )
        } else if packing != Packing::Plain {
            let mut inner = packing.open(open_source(parts)?)?;
            let mut head = [0; 512];
            let filled = fill(&mut inner, &mut head).map_err(read_reason)?;
            if filled == head.len() && directory::tar_header(&head) {
                (
                    Format::Tar(packing),
                    tar_entries(parts, packing, ticket)?,
                    true,
                )
            } else {
                (Format::Single(packing), vec![single_entry(&parts[0])], true)
            }
        } else if iso::is_iso(&mut source) {
            let entries = iso::entries(&mut source).map_err(read_reason)?;
            let (entries, extents) = entries.into_iter().unzip();
            (Format::Iso(extents), entries, false)
        } else {
            return Err(Refusal::Failed("不是能打开的压缩包".into()));
        };
        let unsized_entry = matches!(format, Format::Single(_));
        let texts = names::decode(&raw.iter().map(|item| item.name.clone()).collect::<Vec<_>>());
        let entries = raw
            .into_iter()
            .zip(texts)
            .map(|(item, name)| Entry {
                path: names::clean(&name).unwrap_or_default(),
                size: (!unsized_entry).then_some(item.size),
                directory: item.directory,
                encrypted: item.encrypted,
                modified: item.modified,
            })
            .collect::<Vec<_>>();
        Ok(Self {
            parts: parts.to_vec(),
            entries,
            solid,
            format,
            same_as,
            password: None,
        })
    }

    /// 写给用户看的格式名。
    pub fn format(&self) -> String {
        match &self.format {
            Format::Zip => "ZIP".into(),
            Format::Seven(_) => "7z".into(),
            Format::Rar => "RAR".into(),
            Format::Iso(_) => "ISO".into(),
            Format::Single(packing) => packing.label().into(),
            Format::Tar(packing) => match packing {
                Packing::Plain => "TAR".into(),
                Packing::Gzip => "TAR.GZ".into(),
                Packing::Bzip2 => "TAR.BZ2".into(),
                Packing::Xz => "TAR.XZ".into(),
                Packing::Zstd => "TAR.ZST".into(),
            },
        }
    }

    pub fn encrypted(&self) -> bool {
        self.entries.iter().any(|entry| entry.encrypted)
    }

    /// 有加密的文件时试密码。整包一起压的从头解，所以试最前面的；别的试最小的。
    fn unlock(&mut self, password: Option<&str>, ticket: &Ticket) -> Result<(), Refusal> {
        let locked = |(index, entry): &(usize, &Entry)| {
            entry.encrypted && entry.size > Some(0) && !self.same_as.contains_key(index)
        };
        let mut locked = self.entries.iter().enumerate().filter(locked);
        let probe = match self.solid {
            true => locked.next(),
            false => locked.min_by_key(|(_, entry)| entry.size),
        };
        let probe = probe.map(|(index, _)| index);
        let refuse = |wrong| Refusal::Password {
            wrong,
            names_hidden: false,
        };
        let Some(password) = password else {
            return if self.encrypted() {
                Err(refuse(false))
            } else {
                Ok(())
            };
        };
        // 旧的中文 ZIP 按当地编码算密码。
        let mut spellings = vec![password.as_bytes().to_vec()];
        if matches!(self.format, Format::Zip) && !password.is_ascii() {
            spellings.push(encoding_rs::GB18030.encode(password).0.into_owned());
        }
        for spelling in spellings {
            self.password = Some(spelling);
            let Some(probe) = probe else { return Ok(()) };
            let mut opened = false;
            let whole = self.visit(&BTreeSet::from([probe]), ticket, &mut |_, content| {
                opened = match content {
                    Content::Reader(reader) => io::copy(reader, &mut io::sink()).is_ok(),
                    Content::Rar(next) => next(None).is_ok(),
                    Content::Failed(_) => false,
                };
                opened
            });
            ticket.check()?;
            if opened && whole.is_ok() {
                return Ok(());
            }
        }
        self.password = None;
        Err(refuse(true))
    }

    /// 把几个条目写成文件，每个各有成败。写出来的总共不超过 `limit` 字节。
    pub fn extract(
        &self,
        outputs: &BTreeMap<usize, PathBuf>,
        limit: u64,
        ticket: &Ticket,
    ) -> BTreeMap<usize, Result<(), String>> {
        if self.same_as.is_empty() {
            return self.write_all(outputs, limit, ticket);
        }
        // 相同的几个只解一次，其余的照着抄。
        let source = |index: &usize| self.same_as.get(index).copied().unwrap_or(*index);
        let mut written = BTreeMap::new();
        for (index, output) in outputs {
            let place = written.entry(source(index));
            place.or_insert_with(|| output.clone());
        }
        let results = self.write_all(&written, limit, ticket);
        let size = |index: &usize| self.entries[*index].size.unwrap_or(0);
        let done = results.iter().filter(|(_, result)| result.is_ok());
        let done = done.fold(0, |sum: u64, (index, _)| sum.saturating_add(size(index)));
        let mut left = limit.saturating_sub(done);
        let copies = outputs.iter().map(|(index, output)| {
            let (source, from) = (source(index), &written[&source(index)]);
            let mut result = results[&source].clone();
            if from != output && result.is_ok() {
                result = ticket.check().and_then(|()| {
                    left = left
                        .checked_sub(size(&source))
                        .ok_or_else(|| "解开后太大".to_string())?;
                    std::fs::copy(from, output).map(drop).map_err(write_reason)
                });
            }
            (*index, result)
        });
        copies.collect()
    }

    fn write_all(
        &self,
        outputs: &BTreeMap<usize, PathBuf>,
        limit: u64,
        ticket: &Ticket,
    ) -> BTreeMap<usize, Result<(), String>> {
        let mut results = BTreeMap::new();
        let mut left = limit;
        let mut wanted = BTreeSet::new();
        for (index, output) in outputs {
            let entry = self.entries.get(*index);
            match entry.filter(|entry| !entry.directory && !entry.path.is_empty()) {
                Some(entry) if entry.size == Some(0) => {
                    let made = File::create(output).map(drop).map_err(write_reason);
                    results.insert(*index, made);
                }
                Some(_) => {
                    wanted.insert(*index);
                }
                None => {
                    results.insert(*index, Err("包里没有这个文件".into()));
                }
            }
        }
        let whole = self.visit(&wanted, ticket, &mut |index, content| {
            let output = &outputs[&index];
            let size = self.entries[index].size;
            // 先写到自己的临时名，成了才换上去：取消的任务要读完手上这一块才停，这时同一个文件可能又在取了，
            // 直接写会把别人取好的截断或删掉。
            let part = part_beside(output);
            let written = match size {
                Some(size) if size > left => Err("解开后太大".to_string()),
                _ => write_out(content, &part, size.unwrap_or(left), ticket).and_then(|bytes| {
                    ticket.check()?;
                    std::fs::rename(&part, output).map_err(write_reason)?;
                    Ok(bytes)
                }),
            };
            let more = match &written {
                Ok(bytes) => {
                    left = left.saturating_sub(*bytes);
                    true
                }
                // 前面断了，整包一起压的后面也接不上。
                Err(_) => {
                    let _ = std::fs::remove_file(&part);
                    !self.solid
                }
            };
            results.insert(index, written.map(drop));
            more
        });
        let reason = ticket.check().and(whole).err();
        for index in wanted {
            results.entry(index).or_insert_with(|| {
                Err(reason
                    .clone()
                    .unwrap_or("前面的文件解不开，没有取到".into()))
            });
        }
        results
    }

    /// 读编号在 `wanted` 里的条目，次序由压缩包决定；`each` 交回要不要接着读下一个。整个包读不下去时交回原因。
    fn visit(
        &self,
        wanted: &BTreeSet<usize>,
        ticket: &Ticket,
        each: &mut Visit,
    ) -> Result<(), String> {
        if wanted.is_empty() {
            return Ok(());
        }
        match &self.format {
            Format::Zip => self.visit_zip(wanted, ticket, each),
            Format::Seven(archive) => self.visit_seven(archive, wanted, ticket, each),
            Format::Rar => self.visit_rar(wanted, ticket, each),
            Format::Tar(packing) => self.visit_tar(*packing, wanted, ticket, each),
            Format::Single(packing) => {
                let source = Watched {
                    inner: open_source(&self.parts)?,
                    ticket,
                };
                each(0, Content::Reader(&mut *packing.open(source)?));
                Ok(())
            }
            Format::Iso(extents) => {
                let mut source = open_source(&self.parts)?;
                for index in wanted {
                    let mut reader = ExtentReader {
                        source: &mut source,
                        extents: &extents[*index],
                        at: (0, 0),
                    };
                    if !each(*index, Content::Reader(&mut reader)) {
                        break;
                    }
                }
                Ok(())
            }
        }
    }

    fn visit_zip(
        &self,
        wanted: &BTreeSet<usize>,
        ticket: &Ticket,
        each: &mut Visit,
    ) -> Result<(), String> {
        let mut archive = open_zip(&self.parts)?;
        for index in wanted {
            ticket.check()?;
            let password = self.password.as_deref();
            let opened = match password.filter(|_| self.entries[*index].encrypted) {
                Some(password) => archive.by_index_decrypt(*index, password),
                None => archive.by_index(*index),
            };
            let more = match opened {
                Ok(mut file) => each(*index, Content::Reader(&mut file)),
                Err(error) => each(*index, Content::Failed(zip_reason(&error))),
            };
            if !more {
                break;
            }
        }
        Ok(())
    }

    /// 7z 的文件按块压在一起，只解有要读的文件的那几块。
    fn visit_seven(
        &self,
        archive: &sevenz_rust2::Archive,
        wanted: &BTreeSet<usize>,
        ticket: &Ticket,
        each: &mut Visit,
    ) -> Result<(), String> {
        let mut source = Watched {
            inner: open_source(&self.parts)?,
            ticket,
        };
        let password = seven_password(self.password.as_deref());
        let mut blocks = BTreeMap::<usize, BTreeSet<usize>>::new();
        for index in wanted {
            if let Some(Some(block)) = archive.stream_map.file_block_index.get(*index) {
                blocks.entry(*block).or_default().insert(*index);
            }
        }
        for (block, files) in blocks {
            let mut index = archive.stream_map.block_first_file_index[block];
            let decoder =
                sevenz_rust2::BlockDecoder::new(2, block, archive, &password, &mut source);
            let mut more = true;
            decoder
                .for_each_entries(&mut |_, reader| {
                    if files.contains(&index) {
                        more = each(index, Content::Reader(reader));
                    }
                    if !more || Some(&index) == files.last() {
                        return Ok(false);
                    }
                    // 同一块里后面的接着这一个解，没读完的要读掉。
                    io::copy(reader, &mut io::sink())?;
                    index += 1;
                    Ok(true)
                })
                .map_err(|error| seven_reason(&error))?;
            if !more {
                break;
            }
        }
        Ok(())
    }

    /// RAR 的库自己写文件，进度由它边写边报。解坏了一个以后这个库接不下去，不是整包一起压的重新打开，从
    /// 下一个接着来。
    fn visit_rar(
        &self,
        wanted: &BTreeSet<usize>,
        ticket: &Ticket,
        each: &mut Visit,
    ) -> Result<(), String> {
        let last = wanted.last().copied().unwrap_or_default();
        let mut start = 0;
        while wanted.range(start..).next().is_some() {
            let password = self.password.as_deref().map(String::from_utf8_lossy);
            let rar = Rar::extracting(&self.parts[0], password.as_deref(), ticket);
            let mut rar = rar.map_err(Fault::reason)?;
            let mut broken = None;
            for index in 0..=last {
                ticket.check()?;
                if !rar.advance().map_err(Fault::reason)? {
                    return Ok(());
                }
                if index < start || !wanted.contains(&index) {
                    rar.skip().map_err(Fault::reason)?;
                    continue;
                }
                let mut state = None;
                let more = each(
                    index,
                    Content::Rar(&mut |output| {
                        let done = match output {
                            Some(output) => rar.write(output),
                            None => rar.test(),
                        };
                        state = Some(done.is_ok());
                        done.map_err(Fault::reason)
                    }),
                );
                if !more {
                    return Ok(());
                }
                match state {
                    Some(true) => {}
                    // 没去读的接着跳过。
                    None => rar.skip().map_err(Fault::reason)?,
                    Some(false) => {
                        broken = Some(index);
                        break;
                    }
                }
            }
            match broken {
                Some(index) if !self.solid => start = index + 1,
                Some(_) => return Err("RAR 已损坏".into()),
                None => return Ok(()),
            }
        }
        Ok(())
    }

    fn visit_tar(
        &self,
        packing: Packing,
        wanted: &BTreeSet<usize>,
        ticket: &Ticket,
        each: &mut Visit,
    ) -> Result<(), String> {
        with_tar(&self.parts, packing, ticket, &mut |walk| {
            for index in 0..=wanted.last().copied().unwrap_or_default() {
                if walk.advance().map_err(tar_reason)?.is_none() {
                    break;
                }
                let more = !wanted.contains(&index) || walk.visit(index, each);
                if !more {
                    break;
                }
            }
            Ok(())
        })
    }
}

/// 目录读不出来时也说得出的格式名。只有这两种会连文件名一起加密。
pub fn format_label(path: &Path) -> &'static str {
    let mut head = [0; 4];
    let read = disk::open(path).and_then(|mut file| file.read_exact(&mut head));
    match read {
        Ok(()) if head.starts_with(b"Rar!") => "RAR",
        _ => "7z",
    }
}

/// 一个条目的内容。
enum Content<'a> {
    Reader(&'a mut dyn Read),
    /// RAR 的库只肯自己写到指定的文件；不给文件时只解一遍看对不对。
    Rar(&'a mut dyn FnMut(Option<&Path>) -> Result<(), String>),
    Failed(String),
}

type Visit<'a> = dyn FnMut(usize, Content) -> bool + 'a;

/// 写成一个文件，交回写了多少。比目录里写的长就停：有意造出来的包会假报大小。
fn write_out(content: Content, output: &Path, size: u64, ticket: &Ticket) -> Result<u64, String> {
    let reader = match content {
        Content::Failed(reason) => return Err(reason),
        Content::Rar(next) => {
            next(Some(output))?;
            // 库会照着包里写的建链接，这里只要真的文件。
            let written = std::fs::symlink_metadata(output).map_err(write_reason)?;
            if !written.is_file() {
                return Err("这是链接，不取".into());
            }
            return Ok(written.len());
        }
        Content::Reader(reader) => reader,
    };
    let mut file = File::create(output).map_err(write_reason)?;
    let mut buffer = vec![0; 256 * 1024];
    let mut written = 0;
    loop {
        ticket.check()?;
        let count = match reader.read(&mut buffer) {
            Ok(0) => return Ok(written),
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(read_reason(error)),
        };
        written += count as u64;
        if written > size {
            return Err("解开后比写着的大，没有取出来".into());
        }
        file.write_all(&buffer[..count]).map_err(write_reason)?;
        ticket.add(count as u64);
    }
}

fn open_source(parts: &[PathBuf]) -> Result<Source, String> {
    Joined::open(parts).map(BufReader::new).map_err(read_reason)
}

/// 尽量读满，交回读了多少。
fn fill(reader: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

fn packing_of(head: &[u8]) -> Packing {
    if head.starts_with(&[0x1F, 0x8B]) {
        Packing::Gzip
    } else if head.starts_with(b"BZh") {
        Packing::Bzip2
    } else if head.starts_with(b"\xFD7zXZ\0") {
        Packing::Xz
    } else if head.starts_with(&[0x28, 0xB5, 0x2F, 0xFD]) {
        Packing::Zstd
    } else {
        Packing::Plain
    }
}

fn open_zip(parts: &[PathBuf]) -> Result<zip::ZipArchive<Source>, String> {
    let mut joined = Joined::open(parts).map_err(read_reason)?;
    let split = parts.len() > 1
        && parts.last().is_some_and(|last| {
            last.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
        });
    if split {
        split_zip::single(&mut joined, parts.len()).map_err(read_reason)?;
    }
    zip::ZipArchive::new(BufReader::new(joined)).map_err(|error| zip_reason(&error))
}

fn zip_entries(parts: &[PathBuf]) -> Result<Vec<RawEntry>, String> {
    let archive = open_zip(parts)?;
    let (start, count) = (archive.central_directory_start(), archive.len());
    let mut reader = archive.into_inner();
    directory::zip_directory(&mut reader, start, count).map_err(read_reason)
}

fn seven_password(password: Option<&[u8]>) -> sevenz_rust2::Password {
    match password.and_then(|password| std::str::from_utf8(password).ok()) {
        Some(password) => sevenz_rust2::Password::from(password),
        None => sevenz_rust2::Password::empty(),
    }
}

/// 7z 的编号是它自己清单里的，文件夹也占编号。
fn seven_entries(
    mut source: Source,
    password: Option<&str>,
) -> Result<(sevenz_rust2::Archive, Vec<RawEntry>), Refusal> {
    source.seek(SeekFrom::Start(0)).map_err(read_reason)?;
    let given = seven_password(password.map(str::as_bytes));
    let archive = sevenz_rust2::Archive::read(&mut source, &given).map_err(|error| {
        let locked = matches!(
            error,
            sevenz_rust2::Error::PasswordRequired | sevenz_rust2::Error::MaybeBadPassword(_)
        );
        // 密码不对时解出来的目录是乱的，报什么错都有可能。
        if locked || password.is_some() {
            Refusal::Password {
                wrong: password.is_some(),
                names_hidden: true,
            }
        } else {
            Refusal::Failed(seven_reason(&error))
        }
    })?;
    let locked = archive
        .blocks
        .iter()
        .map(|block| {
            let aes = sevenz_rust2::EncoderMethod::ID_AES256_SHA256;
            block
                .coders
                .iter()
                .any(|coder| coder.encoder_method_id() == aes)
        })
        .collect::<Vec<_>>();
    let entries = archive.files.iter().enumerate().map(|(index, file)| {
        let block = archive
            .stream_map
            .file_block_index
            .get(index)
            .copied()
            .flatten();
        let modified = file.has_last_modified_date.then(|| {
            // 从 1601 年起，每格 100 纳秒。
            let ticks = u64::from(file.last_modified_date) / 10_000_000;
            stamp::utc(ticks as i64 - 11_644_473_600)
        });
        RawEntry {
            name: file.name().as_bytes().to_vec(),
            size: file.size(),
            directory: file.is_directory(),
            encrypted: block.is_some_and(|block| locked[block]),
            modified,
        }
    });
    let entries = entries.collect();
    Ok((archive, entries))
}

/// 走 TAR 时用得到的两件事，不管外面有没有压缩。
trait Walk {
    fn advance(&mut self) -> io::Result<Option<RawEntry>>;
    fn visit(&mut self, index: usize, each: &mut Visit) -> bool;
}

impl<R: Read> Walk for TarWalk<R> {
    fn advance(&mut self) -> io::Result<Option<RawEntry>> {
        self.next()
    }

    fn visit(&mut self, index: usize, each: &mut Visit) -> bool {
        match self.content() {
            Ok(mut content) => each(index, Content::Reader(&mut content)),
            Err(reason) => each(index, Content::Failed(reason)),
        }
    }
}

/// 没压缩的可以跳过内容，压缩过的只能边解边扔。
fn with_tar<T>(
    parts: &[PathBuf],
    packing: Packing,
    ticket: &Ticket,
    work: &mut dyn FnMut(&mut dyn Walk) -> Result<T, String>,
) -> Result<T, String> {
    let source = open_source(parts)?;
    if packing == Packing::Plain {
        return work(&mut TarWalk::new(source, directory::seek_past));
    }
    let reader = packing.open(Watched {
        inner: source,
        ticket,
    })?;
    work(&mut TarWalk::new(reader, directory::read_past))
}

fn tar_entries(
    parts: &[PathBuf],
    packing: Packing,
    ticket: &Ticket,
) -> Result<Vec<RawEntry>, String> {
    with_tar(parts, packing, ticket, &mut |walk| {
        let mut listing = directory::Listing::default();
        while let Some(entry) = walk.advance().map_err(tar_reason)? {
            ticket.check()?;
            listing.push(entry).map_err(tar_reason)?;
        }
        Ok(listing.items)
    })
}

/// 单独压的一个文件：名字是压缩包去掉最后一段扩展名（分卷的先去掉卷号）。
fn single_entry(path: &Path) -> RawEntry {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    let name = name.unwrap_or_default();
    let name = crate::volumes::volume_name(&name).map_or(name, |volume| volume.set);
    let inner = name
        .rsplit_once('.')
        .map_or(name.as_str(), |(stem, _)| stem);
    RawEntry {
        name: inner.as_bytes().to_vec(),
        ..RawEntry::default()
    }
}

/// 光盘镜像里的一个文件，几段接着读。
struct ExtentReader<'a> {
    source: &'a mut Source,
    extents: &'a Extents,
    /// 第几段，段里读到哪。
    at: (usize, u64),
}

impl Read for ExtentReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while let Some((start, length)) = self.extents.get(self.at.0) {
            let left = length - self.at.1;
            if left == 0 {
                self.at = (self.at.0 + 1, 0);
                continue;
            }
            self.source.seek(SeekFrom::Start(start + self.at.1))?;
            let wanted = (buffer.len() as u64).min(left) as usize;
            let count = self.source.read(&mut buffer[..wanted])?;
            if count == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.at.1 += count as u64;
            return Ok(count);
        }
        Ok(0)
    }
}

/// 缺卷的说法，最多点名三卷。
fn missing_reason(missing: &[u32]) -> String {
    let named = missing
        .iter()
        .take(3)
        .map(u32::to_string)
        .collect::<Vec<_>>();
    let named = named.join("、");
    match missing.len() {
        ..=3 => format!("少第 {named} 卷，现在打不开"),
        count => format!("少第 {named} 等 {count} 卷，现在打不开"),
    }
}

/// 和 `output` 同一个文件夹里、谁都不会重的临时名。不接在原名后面，免得超过文件名的长度上限。
/// 进程被强行结束时留下的不用在这里清：`output` 总在宿主给的临时文件夹里，关包、启动和退出时整个删掉。
fn part_beside(output: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    output.with_file_name(format!(".momobako-{}-{next}.part", std::process::id()))
}

fn read_reason(error: io::Error) -> String {
    format!("读不下去（{error}）")
}

fn write_reason(error: io::Error) -> String {
    format!("写不出文件（{error}）")
}

fn zip_reason(error: &zip::result::ZipError) -> String {
    format!("ZIP 已损坏或用了不支持的压缩方式（{error}）")
}

fn seven_reason(error: &sevenz_rust2::Error) -> String {
    format!("7z 已损坏或用了不支持的压缩方式（{error}）")
}

fn tar_reason(error: io::Error) -> String {
    format!("TAR 已损坏（{error}）")
}
