//! Windows 程序：头、资源目录、图标、版本信息和签名都按位置取，不整个读进来。

use std::io::Cursor;
use std::path::Path;

use image::RgbaImage;

use super::{installer, pe_version, signature};
use crate::facts::{self, Facts, ANY, ARM, ARM64, BITS_32, BITS_64, WINDOWS};
use crate::naming;
use crate::source::{u16_le, u32_le, Source};

const RESOURCE_ICON: u32 = 3;
const RESOURCE_DATA: u32 = 10;
const RESOURCE_ICON_GROUP: u32 = 14;
const RESOURCE_VERSION: u32 = 16;
/// 一层资源目录最多看这么多项。
const MAX_ENTRIES: usize = 4096;
const MAX_ICON: usize = 4 * 1024 * 1024;
const MAX_VERSION: usize = 256 * 1024;
const MAX_SIGNATURE: usize = 4 * 1024 * 1024;

pub struct Section {
    pub name: String,
    address: u32,
    size: u32,
    pub raw: u64,
    pub raw_size: u32,
}

/// 资源编号：数字，或者名字。
#[derive(Debug, PartialEq)]
pub enum Id {
    Number(u32),
    Name(String),
}

pub struct Pe {
    pub source: Source,
    machine: u16,
    pub gui: bool,
    system: (u16, u16),
    stamp: u32,
    pub sections: Vec<Section>,
    directories: Vec<(u32, u32)>,
    plus: bool,
}

impl Pe {
    pub fn open(path: &Path) -> Result<Self, String> {
        Self::read(Source::open(path)?)
    }

    pub fn read(source: Source) -> Result<Self, String> {
        let bad = || "不是完整的 Windows 程序".to_string();
        let head = source.read_some(0, 64)?;
        if !head.starts_with(b"MZ") {
            return Err(bad());
        }
        let at = u64::from(u32_le(&head, 60).ok_or_else(bad)?);
        // 文件头 24 字节，可选头不会超过 240 加上目录。
        let head = source.read_some(at, 24 + 512)?;
        if !head.starts_with(b"PE\0\0") {
            return Err(bad());
        }
        let u16_at = |at| u16_le(&head, at).ok_or_else(bad);
        let u32_at = |at| u32_le(&head, at).ok_or_else(bad);
        let optional = usize::from(u16_at(20)?);
        let plus = match u16_at(24)? {
            0x20B => true,
            0x10B => false,
            _ => return Err(bad()),
        };
        let table = 24 + if plus { 112 } else { 96 };
        let count = u32_at(table - 4)?.min(16) as usize;
        let directories = (0..count)
            .filter(|index| table - 24 + (index + 1) * 8 <= optional)
            .map_while(|index| {
                let at = table + index * 8;
                Some((u32_le(&head, at)?, u32_le(&head, at + 4)?))
            })
            .collect();
        let rows = source.read_some(
            at + 24 + optional as u64,
            usize::from(u16_at(6)?.min(96)) * 40,
        )?;
        let sections = rows
            .chunks_exact(40)
            .filter_map(|row| {
                Some(Section {
                    name: String::from_utf8_lossy(&row[..8])
                        .trim_end_matches('\0')
                        .into(),
                    size: u32_le(row, 8)?,
                    address: u32_le(row, 12)?,
                    raw_size: u32_le(row, 16)?,
                    raw: u64::from(u32_le(row, 20)?),
                })
            })
            .collect();
        Ok(Self {
            machine: u16_at(4)?,
            stamp: u32_at(8)?,
            system: (u16_at(24 + 48)?, u16_at(24 + 50)?),
            gui: u16_at(24 + 68)? == 2,
            sections,
            directories,
            plus,
            source,
        })
    }

    fn directory(&self, index: usize) -> Option<(u32, u32)> {
        let found = self.directories.get(index).copied();
        found.filter(|(at, size)| *at > 0 && *size > 0)
    }

    /// 内存里的位置换成文件里的。
    fn place(&self, address: u32) -> Option<u64> {
        let section = self.sections.iter().find(|section| {
            let size = section.size.max(section.raw_size);
            address >= section.address && address - section.address < size
        })?;
        Some(section.raw + u64::from(address - section.address))
    }

    /// 各段之后、签名之前的部分：安装程序把要装的东西接在这里。
    pub fn overlay(&self) -> u64 {
        let ends = self.sections.iter().filter(|section| section.raw_size > 0);
        ends.map(|section| section.raw + u64::from(section.raw_size))
            .max()
            .unwrap_or(0)
    }

    /// 资源目录的一层：编号和指向，指向的最高位说明是不是还有下一层。
    fn resource_level(&self, root: u64, offset: u32) -> Vec<(Id, u32)> {
        let at = root + u64::from(offset);
        let Ok(head) = self.source.read(at, 16) else {
            return Vec::new();
        };
        let count = [12, 14].map(|at| usize::from(u16_le(&head, at).unwrap_or(0)));
        let count = (count[0] + count[1]).min(MAX_ENTRIES);
        let rows = self
            .source
            .read_some(at + 16, count * 8)
            .unwrap_or_default();
        rows.chunks_exact(8)
            .filter_map(|row| {
                let (id, to) = (u32_le(row, 0)?, u32_le(row, 4)?);
                if id & 0x8000_0000 == 0 {
                    return Some((Id::Number(id), to));
                }
                let at = root + u64::from(id & 0x7FFF_FFFF);
                let len = u16_le(&self.source.read(at, 2).ok()?, 0)?.min(64);
                let name = self.source.read(at + 2, usize::from(len) * 2).ok()?;
                Some((Id::Name(crate::text::utf16(&name)), to))
            })
            .collect()
    }

    fn resource_root(&self) -> Option<u64> {
        self.place(self.directory(2)?.0)
    }

    /// 有哪些类型的资源。
    pub fn resource_types(&self) -> Vec<Id> {
        let levels = self
            .resource_root()
            .map(|root| self.resource_level(root, 0));
        levels.into_iter().flatten().map(|(id, _)| id).collect()
    }

    /// 一种资源的各个编号，取第一种语言的那份，`(编号, 文件里的位置, 大小)`。
    fn resources(&self, kind: u32) -> Vec<(Id, u64, usize)> {
        const DEEPER: u32 = 0x8000_0000;
        let Some(root) = self.resource_root() else {
            return Vec::new();
        };
        let types = self.resource_level(root, 0).into_iter();
        let mut types = types.filter(|(id, to)| *id == Id::Number(kind) && to & DEEPER != 0);
        let Some((_, names)) = types.next() else {
            return Vec::new();
        };
        let names = self.resource_level(root, names & !DEEPER).into_iter();
        names
            .filter_map(|(id, to)| {
                let to = match to & DEEPER {
                    0 => to,
                    _ => self.resource_level(root, to & !DEEPER).first()?.1,
                };
                let leaf = self.source.read(root + u64::from(to & !DEEPER), 16).ok()?;
                let place = self.place(u32_le(&leaf, 0)?)?;
                Some((id, place, u32_le(&leaf, 4)? as usize))
            })
            .collect()
    }

    pub fn has_data_resource(&self, id: u32) -> bool {
        let found = self.resources(RESOURCE_DATA);
        found.iter().any(|(found, ..)| *found == Id::Number(id))
    }

    /// 图标组里最大的一张。第一组就是资源管理器里看到的那个。
    pub fn icon(&self) -> Option<RgbaImage> {
        let (_, at, size) = self.resources(RESOURCE_ICON_GROUP).into_iter().next()?;
        let group = self.source.read(at, size.min(64 * 1024)).ok()?;
        let count = usize::from(u16_le(&group, 4)?);
        let side = |byte: u8| if byte == 0 { 256 } else { u32::from(byte) };
        let rows = group.get(6..)?.chunks_exact(14).take(count);
        let best = rows.max_by_key(|row| {
            let area = side(row[0]) * side(row[1]);
            (area, u16_le(row, 6).unwrap_or(0))
        })?;
        let id = u32::from(u16_le(best, 12)?);
        let icons = self.resources(RESOURCE_ICON);
        let (_, at, size) = icons
            .into_iter()
            .find(|(found, ..)| *found == Id::Number(id))?;
        let data = self
            .source
            .read(at, Some(size).filter(|size| *size <= MAX_ICON)?)
            .ok()?;
        if data.starts_with(b"\x89PNG") {
            // 解码库只收带透明的 PNG 图标，单独当 PNG 解就没有这个限制。
            return crate::picture::from_bytes(&data);
        }
        // 包成只有一张的 ICO 交给解码库：文件头 6 字节，目录 16 字节，后面就是图。
        let mut ico = vec![0, 0, 1, 0, 1, 0];
        ico.extend(&best[..8]);
        ico.extend(u32::try_from(data.len()).ok()?.to_le_bytes());
        ico.extend(22u32.to_le_bytes());
        ico.extend(data);
        crate::picture::decode(Cursor::new(ico))
    }

    pub fn version_info(&self) -> pe_version::Info {
        let first = self.resources(RESOURCE_VERSION).into_iter().next();
        first
            .and_then(|(_, at, size)| self.source.read_some(at, size.min(MAX_VERSION)).ok())
            .map(|bytes| pe_version::read(&bytes))
            .unwrap_or_default()
    }

    pub fn architecture(&self) -> Option<&'static str> {
        Some(match self.machine {
            0x8664 => BITS_64,
            0xAA64 => ARM64,
            0x1C0 | 0x1C4 => ARM,
            0x14C if self.any_cpu() => ANY,
            0x14C => BITS_32,
            _ => return None,
        })
    }

    /// .NET 程序没有写明只能 32 位跑的，在哪种机器上就是哪种。
    fn any_cpu(&self) -> bool {
        let head = self.directory(14).and_then(|(at, _)| self.place(at));
        let head = head.and_then(|at| self.source.read(at, 20).ok());
        let flags = head.and_then(|head| u32_le(&head, 16));
        !self.plus && flags.is_some_and(|flags| flags & 1 != 0 && flags & 2 == 0)
    }

    /// 签名那一段的原文。
    pub fn signature(&self) -> Option<signature::Signature> {
        // 这一项写的是文件里的位置，不是内存里的。
        let (at, size) = self.directory(4)?;
        let bytes = self
            .source
            .read_some(u64::from(at), (size as usize).min(MAX_SIGNATURE))
            .ok()?;
        let len = u32_le(&bytes, 0)? as usize;
        signature::read(bytes.get(8..len.min(bytes.len()))?)
    }

    /// 最低系统。Vista 和更早的是各编译器的默认值，说明不了什么。
    fn requirement(&self) -> Option<String> {
        let system = Some(self.system).filter(|system| *system > (6, 0))?;
        let name = windows_name(system.0, system.1)?;
        Some(format!("{name} 或更高"))
    }

    /// 链接的时间。写着「可重现」的程序，这个位置放的是哈希。
    fn built(&self) -> Option<String> {
        const REPRODUCIBLE: u32 = 16;
        let debug = self.directory(6).and_then(|(at, size)| {
            let at = self.place(at)?;
            self.source.read(at, (size as usize).min(28 * 32)).ok()
        });
        let rows = debug.unwrap_or_default();
        let hashed = rows
            .chunks_exact(28)
            .any(|row| u32_le(row, 12) == Some(REPRODUCIBLE));
        if hashed {
            return None;
        }
        facts::date(i64::from(self.stamp))
    }
}

/// 内部版本号对应的系统名字。
pub fn windows_name(major: u16, minor: u16) -> Option<&'static str> {
    Some(match (major, minor) {
        (5, 1 | 2) => "Windows XP",
        (6, 0) => "Windows Vista",
        (6, 1) => "Windows 7",
        (6, 2) => "Windows 8",
        (6, 3) => "Windows 8.1",
        (10, _) => "Windows 10",
        _ => return None,
    })
}

/// 打包工具和引擎自己的名字，不是软件的名字。
fn is_generic(name: &str) -> bool {
    const NAMES: [&str; 31] = [
        "setup",
        "install",
        "installer",
        "installshield",
        "installshieldr",
        "setupuninstall",
        "setuplauncher",
        "setupapplication",
        "setupbootstrapper",
        "7zipsfx",
        "7zsfx",
        "7zssfx",
        "wixtoolset",
        "electron",
        "nwjs",
        "game",
        "application",
        "app",
        "launcher",
        "bootstrapper",
        "godotengine",
        "unityplayer",
        "microsoftwindowsoperatingsystem",
        "todoproductname",
        "productname",
        "win32cabinetselfextractor",
        "internetexplorer",
        "安装程序",
        "renpy",
        "productname1",
        "python",
    ];
    let key = naming::key(name);
    key.is_empty()
        || NAMES.contains(&key.as_str())
        || key.starts_with("tvpkirikiri")
        || key.starts_with("todo")
        || key.starts_with("installshield")
        || key.starts_with("安装")
}

/// 厂商名里的占位。
fn is_vendor(name: &str) -> bool {
    let key = naming::key(name);
    !key.is_empty() && !key.starts_with("todo") && key != "companyname" && key != "epicgamesinc"
}

/// 版本信息里的产品名；写的是打包工具名字的不算。`python.exe` 自己的产品名就叫 Python，所以看文件描述。
pub fn product_name(info: &pe_version::Info) -> Option<String> {
    let names = [info.get("ProductName"), info.get("FileDescription")];
    let mut names = names.into_iter().flatten();
    names.find(|name| !is_generic(name)).map(String::from)
}

pub fn vendor(info: &pe_version::Info) -> Option<String> {
    // 有人把邮箱也写进公司名。
    let words = info
        .get("CompanyName")?
        .split_whitespace()
        .filter(|word| !word.contains('@'));
    let name = words.collect::<Vec<_>>().join(" ");
    is_vendor(&name).then_some(name)
}

pub fn read(path: &Path, icon: bool) -> Result<Facts, String> {
    let pe = Pe::open(path)?;
    let info = pe.version_info();
    let stem = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let installer = installer::kind(&pe, &info, &stem);
    let signature = pe.signature();
    // 安装程序的壳是打包工具编好的，它的架构、最低系统和编译时间都不是软件的。
    let own = installer.is_none();
    let signed = signature
        .as_ref()
        .and_then(|signature| signature.at.clone());
    Ok(Facts {
        title: product_name(&info),
        vendor: vendor(&info),
        version: info.version(),
        platform: Some(WINDOWS),
        architecture: match naming::architecture(&stem) {
            named if !own => named,
            named => pe.architecture().or(named),
        },
        installer,
        requirement: pe.requirement().filter(|_| own),
        released: signed.or_else(|| pe.built().filter(|_| own)),
        signer: signature.map(|signature| signature.name),
        icon: if icon { pe.icon() } else { None },
        ..Facts::default()
    })
}
