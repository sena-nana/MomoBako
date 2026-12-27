//! MSI：复合文档里存着一个小数据库。只读字符串池、属性表、启动条件表、摘要和图标。

use std::io::Read;
use std::path::Path;
use std::sync::LazyLock;

use cfb::CompoundFile;
use encoding_rs::Encoding;
use momobako_mutsuki_plugin_sdk::disk::{self, DiskFile};
use regex::Regex;

use super::{pe, signature};
use crate::facts::{self, Facts, ANY, ARM64, BITS_32, BITS_64, WINDOWS};
use crate::source::{read_capped, u16_le, u32_le, u64_le, Source};

/// 一张表或字符串池最多这么大，图标另算。
const MAX_TABLE: u64 = 32 * 1024 * 1024;
const MAX_ICON: u64 = 32 * 1024 * 1024;
const MAX_ROWS: usize = 100_000;
/// 一段文字和一张表里的文字最多取这么多字节。几万行能指着同一段长文字。
const MAX_TEXT: usize = 8 * 1024;
const MAX_TEXTS: usize = 32 * 1024 * 1024;
/// 表的名字前面有这个记号。
const TABLE_MARK: char = '\u{4840}';
const SUMMARY: &str = "\u{5}SummaryInformation";
const SIGNATURE: &str = "\u{5}DigitalSignature";

struct Package {
    file: CompoundFile<DiskFile>,
    /// 流的真名和存着的名字。
    names: Vec<(String, String)>,
    strings: Vec<String>,
    /// 编号占几个字节。
    width: usize,
}

/// 流的名字每两个字符挤成一个字，这里展开。
fn unpacked(name: &str) -> String {
    const LETTERS: &[u8; 64] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz._";
    let letter = |value: u32| char::from(LETTERS[(value & 63) as usize]);
    let mut plain = String::new();
    for c in name.chars() {
        match u32::from(c) {
            code @ 0x3800..=0x47FF => {
                plain.push(letter(code - 0x3800));
                plain.push(letter((code - 0x3800) >> 6));
            }
            code @ 0x4800..=0x483F => plain.push(letter(code - 0x4800)),
            _ => plain.push(c),
        }
    }
    plain
}

impl Package {
    fn open(path: &Path) -> Result<Self, String> {
        // 先确认是普通文件。
        Source::open(path)?;
        let bad = |error| format!("不是完整的安装包（{error}）");
        let file = CompoundFile::open(disk::open(path).map_err(bad)?).map_err(bad)?;
        let names = file
            .read_root_storage()
            .filter(cfb::Entry::is_stream)
            .map(|entry| (unpacked(entry.name()), entry.name().to_string()))
            .collect();
        let mut package = Self {
            file,
            names,
            strings: Vec::new(),
            width: 2,
        };
        package.read_strings()?;
        Ok(package)
    }

    fn stream(&mut self, name: &str, most: u64) -> Option<Vec<u8>> {
        let (_, stored) = self.names.iter().find(|(plain, _)| plain == name)?;
        let stream = self.file.open_stream(Path::new("/").join(stored)).ok()?;
        match read_capped(stream.take(most + 1), most) {
            Ok(bytes) => Some(bytes),
            Err(error) => {
                eprintln!("msi stream not read: {error}");
                None
            }
        }
    }

    fn table(&mut self, name: &str) -> Option<Vec<u8>> {
        self.stream(&format!("{TABLE_MARK}{name}"), MAX_TABLE)
    }

    fn read_strings(&mut self) -> Result<(), String> {
        let missing = "安装包里没有文字表";
        let pool = self.table("_StringPool").ok_or(missing)?;
        let data = self.table("_StringData").ok_or(missing)?;
        let head = u32_le(&pool, 0).ok_or(missing)?;
        // 最高位说明编号占三个字节，其余是代码页。
        self.width = if head & 0x8000_0000 != 0 { 3 } else { 2 };
        let page = u16::try_from(head & 0x7FFF_FFFF).unwrap_or(0);
        let encoding = code_page(page);
        self.strings.push(String::new());
        let (mut row, mut from) = (4, 0usize);
        while let (Some(len), Some(uses)) = (u16_le(&pool, row), u16_le(&pool, row + 2)) {
            row += 4;
            let mut len = usize::from(len);
            if len == 0 && uses != 0 {
                // 长文字的长度另占一行。
                len = u32_le(&pool, row).ok_or(missing)? as usize;
                row += 4;
            }
            let end = from.checked_add(len).ok_or(missing)?;
            let text = data.get(from..end).ok_or("安装包的文字表不完整")?;
            self.strings.push(encoding.decode(text).0.into_owned());
            from = end;
        }
        Ok(())
    }

    /// 只有两列文字的表，一列存完再存下一列。
    fn pairs(&mut self, table: &str) -> Vec<(String, String)> {
        let bytes = self.table(table).unwrap_or_default();
        let rows = bytes.len() / (self.width * 2);
        let text = |at: usize| {
            let cell = bytes.get(at * self.width..(at + 1) * self.width)?;
            let id = cell
                .iter()
                .rev()
                .fold(0, |id, byte| id << 8 | usize::from(*byte));
            let text = self.strings.get(id)?;
            Some(if text.len() > MAX_TEXT { "" } else { text }.to_string())
        };
        let mut left = MAX_TEXTS;
        (0..rows.min(MAX_ROWS))
            .filter_map(|row| Some((text(row)?, text(rows + row)?)))
            .take_while(|(name, value)| {
                left = left.saturating_sub(name.len() + value.len());
                left > 0
            })
            .collect()
    }
}

fn code_page(page: u16) -> &'static Encoding {
    match page {
        932 => encoding_rs::SHIFT_JIS,
        936 => encoding_rs::GBK,
        949 => encoding_rs::EUC_KR,
        950 => encoding_rs::BIG5,
        1250 => encoding_rs::WINDOWS_1250,
        1251 => encoding_rs::WINDOWS_1251,
        1252 | 28591 => encoding_rs::WINDOWS_1252,
        _ => encoding_rs::UTF_8,
    }
}

/// 摘要里的一项：文字或时间。
fn summary(bytes: &[u8], wanted: u32) -> Option<(String, Option<i64>)> {
    let section = u32_le(bytes, 44)? as usize;
    let count = u32_le(bytes, section.checked_add(4)?)?.min(64) as usize;
    let at = (0..count).find_map(|index| {
        let row = section + 8 + index * 8;
        (u32_le(bytes, row)? == wanted).then(|| u32_le(bytes, row + 4))?
    })?;
    let at = section.checked_add(at as usize)?;
    match u32_le(bytes, at)? {
        30 => {
            let len = u32_le(bytes, at + 4)? as usize;
            let text = bytes.get(at + 8..(at + 8).checked_add(len)?)?;
            Some((crate::text::decode(text).trim_matches('\0').into(), None))
        }
        64 => Some((
            String::new(),
            Some(facts::from_file_time(u64_le(bytes, at + 4)?)),
        )),
        _ => None,
    }
}

/// `VersionNT >= 601` 这种启动条件说的就是最低系统。
fn requirement(conditions: &[(String, String)]) -> Option<String> {
    static CONDITION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)VersionNT(?:64)?\s*>=\s*v?(\d{3,4})").expect("pattern"));
    let found = conditions
        .iter()
        .find_map(|(condition, _)| CONDITION.captures(condition))?;
    let number: u16 = found[1].parse().ok()?;
    let (major, minor) = (number / 100, number % 100);
    pe::windows_name(major, minor).map(|name| format!("{name} 或更高"))
}

pub fn read(path: &Path, icon: bool) -> Result<Facts, String> {
    const TEMPLATE: u32 = 7;
    const CREATED: u32 = 12;
    let mut package = Package::open(path)?;
    let properties = package.pairs("Property");
    let property = |name: &str| {
        let found = properties.iter().find(|(key, _)| key == name);
        found
            .map(|(_, value)| value.clone())
            .filter(|value| !value.trim().is_empty())
    };
    let summed = package.stream(SUMMARY, 1024 * 1024).unwrap_or_default();
    let template = summary(&summed, TEMPLATE).unwrap_or_default().0;
    let created = summary(&summed, CREATED).and_then(|(_, at)| at);
    let signed = package.stream(SIGNATURE, 4 * 1024 * 1024);
    let signature = signed.and_then(|bytes| signature::read(&bytes));
    let conditions = package.pairs("LaunchCondition");
    let stated = property("ARPPRODUCTICON").map(|name| format!("Icon.{name}"));
    // 没写明用哪个图标的，拿包里头一个。
    let any = package
        .names
        .iter()
        .map(|(name, _)| name)
        .filter(|name| name.starts_with("Icon."));
    let icon = stated.or_else(|| any.min().cloned()).filter(|_| icon);
    let icon = icon.and_then(|name| icon_in(package.stream(&name, MAX_ICON)?));
    let released = signature
        .as_ref()
        .and_then(|signature| signature.at.clone());
    Ok(Facts {
        title: property("ProductName"),
        vendor: property("Manufacturer"),
        version: property("ProductVersion"),
        platform: Some(WINDOWS),
        architecture: match template.split(';').next().unwrap_or_default() {
            "x64" | "AMD64" => Some(BITS_64),
            "Arm64" => Some(ARM64),
            "Intel" | "" => Some(BITS_32),
            text if text.contains(',') => Some(ANY),
            _ => None,
        }
        .filter(|_| !template.is_empty()),
        installer: Some("MSI"),
        requirement: requirement(&conditions),
        released: released.or_else(|| created.and_then(facts::date)),
        signer: signature.map(|signature| signature.name),
        homepage: property("ARPURLINFOABOUT").filter(|url| url.starts_with("http")),
        icon,
        ..Facts::default()
    })
}

/// 图标流里放的是 ICO，或者一个带图标的程序。
fn icon_in(bytes: Vec<u8>) -> Option<image::RgbaImage> {
    if bytes.starts_with(b"MZ") {
        return pe::Pe::read(Source::from_bytes(bytes)).ok()?.icon();
    }
    crate::picture::from_bytes(&bytes)
}
