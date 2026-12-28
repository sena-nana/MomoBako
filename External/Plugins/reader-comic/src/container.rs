//! 四种压缩包的统一读法：先列出里面的文件，再按编号读其中几个。
//!
//! 按文件头认格式，扩展名写错的也打得开：把 RAR 改名成 `.cbz` 很常见。整包一起压的 7z 和 RAR 只能从头往后解，
//! 所以要读的几个文件一次说清，一趟读完；ZIP 可以直接跳过去。
//!
//! RAR 的库只收路径，自己打开文件，读到一半断开 SDK 的 `disk` 记不到；只靠出错以后再看一眼文件读不读得动来分。

use momobako_mutsuki_plugin_sdk::disk::{self, DiskFile};
use std::collections::BTreeSet;
use std::io::{self, BufReader, Cursor, Read};
use std::path::{Path, PathBuf};

/// 单个文件解出来最多这么大，防有意造出来的压缩包。
pub const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
/// 一个包里最多认这么多个文件。
const MAX_ITEMS: usize = 100_000;

/// 压缩包里的一个文件。
#[derive(Debug)]
pub struct Item {
    /// 包里的路径，用 `/` 分隔。
    pub name: String,
    pub size: u64,
}

#[derive(Clone, Copy, Debug)]
enum Format {
    Zip,
    Seven,
    Rar,
    Tar,
}

/// 一个打开过的压缩包：格式和文件清单。读内容时重新打开文件。
#[derive(Debug)]
pub struct Container {
    path: PathBuf,
    format: Format,
    pub items: Vec<Item>,
}

/// 读到一个文件时的回调：编号、内容（或打不开的原因）。交回要不要接着读下一个。
pub type Visit<'a> = dyn FnMut(usize, Result<&mut dyn Read, String>) -> bool + 'a;

impl Container {
    pub fn open(path: &Path) -> Result<Self, String> {
        let format = format_of(path)?;
        let items = match format {
            Format::Zip => zip_items(path),
            Format::Seven => seven_items(path),
            Format::Rar => rar_items(path),
            Format::Tar => tar_items(path),
        }?;
        if items.len() > MAX_ITEMS {
            return Err("里面的文件太多".into());
        }
        Ok(Self {
            path: path.to_path_buf(),
            format,
            items,
        })
    }

    /// 读编号在 `wanted` 里的文件，次序由压缩包决定。整个包读不下去时交回原因，已经回调过的照样算数。
    pub fn visit(&self, wanted: &BTreeSet<usize>, each: &mut Visit) -> Result<(), String> {
        if wanted.is_empty() {
            return Ok(());
        }
        match self.format {
            Format::Zip => self.visit_zip(wanted, each),
            Format::Seven => self.visit_seven(wanted, each),
            Format::Rar => self.visit_rar(wanted, each),
            Format::Tar => self.visit_tar(wanted, each),
        }
    }

    fn visit_zip(&self, wanted: &BTreeSet<usize>, each: &mut Visit) -> Result<(), String> {
        let mut archive = open_zip(&self.path)?;
        for index in wanted {
            let more = match archive.by_index(*index) {
                Ok(mut file) => each(*index, Ok(&mut file)),
                Err(error) => each(*index, Err(zip_reason(&error))),
            };
            if !more {
                break;
            }
        }
        Ok(())
    }

    /// 7z 的文件按块压在一起，只解有要读的文件的那几块。
    fn visit_seven(&self, wanted: &BTreeSet<usize>, each: &mut Visit) -> Result<(), String> {
        let mut file = open_file(&self.path)?;
        let password = sevenz_rust2::Password::empty();
        let archive = sevenz_rust2::Archive::read(&mut file, &password)
            .map_err(|error| seven_reason(&error))?;
        let mut blocks = BTreeSet::new();
        for index in wanted {
            match archive
                .stream_map
                .file_block_index
                .get(*index)
                .copied()
                .flatten()
            {
                Some(block) => {
                    blocks.insert(block);
                }
                None if !each(*index, Err("是空文件".into())) => return Ok(()),
                None => {}
            }
        }
        for block in blocks {
            let mut index = archive.stream_map.block_first_file_index[block];
            let decoder = sevenz_rust2::BlockDecoder::new(1, block, &archive, &password, &mut file);
            let last = wanted
                .iter()
                .rev()
                .find(|wanted| archive.stream_map.file_block_index[**wanted] == Some(block))
                .copied();
            let mut more = true;
            decoder
                .for_each_entries(&mut |_, reader| {
                    if wanted.contains(&index) {
                        more = each(index, Ok(reader));
                    }
                    let block_done = !more || Some(index) == last;
                    if !block_done {
                        // 同一块里后面的接着这一个解，没读完的要读掉。
                        io::copy(reader, &mut io::sink())?;
                    }
                    index += 1;
                    Ok(!block_done)
                })
                .map_err(|error| seven_reason(&error))?;
            if !more {
                break;
            }
        }
        Ok(())
    }

    fn visit_rar(&self, wanted: &BTreeSet<usize>, each: &mut Visit) -> Result<(), String> {
        let mut archive = unrar::Archive::new(&self.path)
            .open_for_processing()
            .map_err(|error| rar_reason(&error))?;
        let (mut index, mut left) = (0, wanted.len());
        while left > 0 {
            let Some(entry) = archive.read_header().map_err(|error| rar_reason(&error))? else {
                break;
            };
            let header = entry.entry();
            let (is_file, size) = (header.is_file(), header.unpacked_size);
            let asked = is_file && wanted.contains(&index);
            index += usize::from(is_file);
            if !asked {
                archive = entry.skip().map_err(|error| rar_reason(&error))?;
                continue;
            }
            left -= 1;
            if size > MAX_FILE_BYTES {
                if !each(index - 1, Err(too_big())) {
                    break;
                }
                archive = entry.skip().map_err(|error| rar_reason(&error))?;
                continue;
            }
            let (bytes, next) = entry.read().map_err(|error| rar_reason(&error))?;
            archive = next;
            if !each(index - 1, Ok(&mut Cursor::new(bytes))) {
                break;
            }
        }
        Ok(())
    }

    fn visit_tar(&self, wanted: &BTreeSet<usize>, each: &mut Visit) -> Result<(), String> {
        let mut archive = tar::Archive::new(open_file(&self.path)?);
        let files = tar_files(&mut archive)?;
        for (index, file) in files.enumerate() {
            let mut file = file?;
            if wanted.contains(&index) && !each(index, Ok(&mut file)) {
                break;
            }
            if wanted.last() == Some(&index) {
                break;
            }
        }
        Ok(())
    }
}

/// 把一个文件读完，超过上限就报错。
pub fn read_whole(reader: &mut dyn Read) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("解压失败（{error}）"))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(too_big());
    }
    Ok(bytes)
}

fn too_big() -> String {
    "解压后太大".into()
}

fn open_file(path: &Path) -> Result<BufReader<DiskFile>, String> {
    disk::open(path)
        .map(BufReader::new)
        .map_err(|error| format!("读不出文件（{error}）"))
}

fn format_of(path: &Path) -> Result<Format, String> {
    let mut head = Vec::new();
    open_file(path)?
        .take(512)
        .read_to_end(&mut head)
        .map_err(|error| format!("读不出文件（{error}）"))?;
    if head.starts_with(b"PK") {
        Ok(Format::Zip)
    } else if head.starts_with(b"7z\xBC\xAF\x27\x1C") {
        Ok(Format::Seven)
    } else if head.starts_with(b"Rar!\x1A\x07") {
        Ok(Format::Rar)
    } else if head.get(257..262) == Some(b"ustar") {
        Ok(Format::Tar)
    } else {
        Err("不是能打开的压缩包".into())
    }
}

fn open_zip(path: &Path) -> Result<zip::ZipArchive<BufReader<DiskFile>>, String> {
    zip::ZipArchive::new(open_file(path)?).map_err(|error| zip_reason(&error))
}

/// ZIP 的编号和 `by_index` 一致，目录也占编号，留成空名字。
fn zip_items(path: &Path) -> Result<Vec<Item>, String> {
    let mut archive = open_zip(path)?;
    if archive.len() > MAX_ITEMS {
        return Err("里面的文件太多".into());
    }
    Ok((0..archive.len())
        .map(|index| match archive.by_index_raw(index) {
            // 名字解不出来的按空名字算，编号照占。
            Ok(file) if file.is_file() => Item {
                name: file.name().unwrap_or_default().replace('\\', "/"),
                size: file.size(),
            },
            _ => Item {
                name: String::new(),
                size: 0,
            },
        })
        .collect())
}

/// 7z 的编号是它自己清单里的，目录也占编号。
fn seven_items(path: &Path) -> Result<Vec<Item>, String> {
    let password = sevenz_rust2::Password::empty();
    let archive = sevenz_rust2::Archive::read(&mut open_file(path)?, &password)
        .map_err(|error| seven_reason(&error))?;
    let items = archive.files.iter().map(|file| Item {
        name: if file.is_directory() {
            String::new()
        } else {
            file.name().replace('\\', "/")
        },
        size: file.size(),
    });
    Ok(items.collect())
}

fn rar_items(path: &Path) -> Result<Vec<Item>, String> {
    let list = unrar::Archive::new(path)
        .open_for_listing()
        .map_err(|error| rar_reason(&error))?;
    let mut items = Vec::new();
    for entry in list {
        let entry = entry.map_err(|error| rar_reason(&error))?;
        if entry.is_encrypted() {
            return Err(locked());
        }
        if entry.is_file() && items.len() <= MAX_ITEMS {
            items.push(Item {
                name: entry.filename.to_string_lossy().replace('\\', "/"),
                size: entry.unpacked_size,
            });
        }
    }
    Ok(items)
}

fn tar_items(path: &Path) -> Result<Vec<Item>, String> {
    let mut archive = tar::Archive::new(open_file(path)?);
    let files = tar_files(&mut archive)?;
    files
        .take(MAX_ITEMS + 1)
        .map(|file| {
            let file = file?;
            Ok(Item {
                name: String::from_utf8_lossy(&file.path_bytes()).replace('\\', "/"),
                size: file.size(),
            })
        })
        .collect()
}

/// TAR 里的普通文件，编号按它们的次序。
fn tar_files<'a>(
    archive: &'a mut tar::Archive<BufReader<DiskFile>>,
) -> Result<impl Iterator<Item = Result<tar::Entry<'a, BufReader<DiskFile>>, String>>, String> {
    let entries = archive.entries_with_seek().map_err(tar_reason)?;
    Ok(entries
        .map(|entry| entry.map_err(tar_reason))
        .filter(|entry| {
            entry
                .as_ref()
                .map_or(true, |entry| entry.header().entry_type().is_file())
        }))
}

fn locked() -> String {
    "加了密码，打不开".into()
}

fn zip_reason(error: &zip::result::ZipError) -> String {
    let text = error.to_string();
    if text.to_lowercase().contains("password") {
        return locked();
    }
    format!("ZIP 已损坏或用了不支持的压缩方式（{text}）")
}

fn seven_reason(error: &sevenz_rust2::Error) -> String {
    let text = error.to_string();
    let lower = text.to_lowercase();
    if lower.contains("password") || lower.contains("aes") {
        return locked();
    }
    format!("7z 已损坏或用了不支持的压缩方式（{text}）")
}

fn rar_reason(error: &unrar::error::UnrarError) -> String {
    let text = error.to_string();
    if text.to_lowercase().contains("password") {
        return locked();
    }
    format!("RAR 已损坏或分卷不全（{text}）")
}

fn tar_reason(error: io::Error) -> String {
    format!("TAR 已损坏（{error}）")
}
