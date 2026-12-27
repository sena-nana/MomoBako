//! 掌机和卡带机的游戏文件：标题、地区和图标在固定位置的头里。
//!
//! 老卡带的标题只有十来个大写字母，文件名说的是同一个名字时用文件名。加了密的只看文件名。

use std::path::Path;
use std::sync::LazyLock;

use encoding_rs::SHIFT_JIS;
use image::{Rgba, RgbaImage};
use momobako_mutsuki_plugin_sdk::disk;
use regex::Regex;

use super::disc;
use crate::facts::Facts;
use crate::naming;
use crate::source::{u16_le, u32_be, u32_le, u64_le, Source};
use crate::text::{ascii, one_line, utf16};

/// 文件名里括号后面都是附注：地区、修订、语言、来源。
static NOTES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[(\[（【].*$").expect("pattern"));
static REGION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[(\[（【,]\s*(japan|jpn|jp|j|usa|us|u|europe|eur|eu|e|korea|kor|kr|china|chn|cn|world|asia|日本|美国|欧洲|韩国|中国|日版|美版|欧版|国行)\s*[)\]）】,]")
        .expect("pattern")
});
static REVISION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bv(\d+(?:\.\d+)*)\b|\brev\s?(\w)\b").expect("pattern"));

pub fn read(path: &Path, extension: &str, stem: &str, icon: bool) -> Result<Facts, String> {
    let platform = platform(extension);
    let read = Source::open(path).and_then(|source| match extension {
        "nes" => nes(&source),
        "gb" | "gbc" => game_boy(&source),
        "gba" => advance(&source),
        "sfc" | "smc" => super_famicom(&source),
        "n64" | "z64" | "v64" => nintendo_64(&source),
        "nds" => ds(&source, icon),
        "3ds" | "cia" => three_ds(&source, icon),
        "iso" | "cso" | "gcm" | "rvz" | "wia" | "wbfs" => {
            disc::read(source, icon)?.ok_or_else(|| NOT_A_GAME.to_string())
        }
        _ => Ok(Facts::default()),
    });
    let mut facts = match read {
        Ok(facts) => facts,
        // 普通的光盘镜像是压缩包，不归这里。
        Err(error) if extension == "iso" => return Err(error),
        Err(error) if disk::is_lost(path) => return Err(error),
        Err(error) => {
            eprintln!("only the name of {} is used: {error}", path.display());
            Facts::default()
        }
    };
    let name = one_line(&NOTES.replace(stem, "").replace('_', " "));
    let name = if name.is_empty() {
        one_line(stem)
    } else {
        name
    };
    // 头里的是截短的大写字母时，文件名更全。
    let same = facts.title.as_ref().is_some_and(|title| {
        let title = naming::key(title);
        title.is_empty() || naming::key(&name).starts_with(&title)
    });
    if facts.title.is_none() || (same && title_is_code(extension)) {
        facts.title = Some(name);
    }
    if facts.version.is_none() {
        let found = REVISION.captures(stem);
        facts.version =
            found.and_then(|found| Some(found.get(1).or(found.get(2))?.as_str().into()));
    }
    facts.region = facts.region.or_else(|| region_of_name(stem));
    facts.platform = facts.platform.or(platform);
    facts.game = true;
    Ok(facts)
}

const NOT_A_GAME: &str = "不是认得的游戏光盘";

fn title_is_code(extension: &str) -> bool {
    ["gb", "gbc", "gba", "sfc", "smc", "n64", "z64", "v64"].contains(&extension)
}

fn platform(extension: &str) -> Option<&'static str> {
    Some(match extension {
        "nes" => "NES",
        "sfc" | "smc" => "SFC",
        "gb" => "Game Boy",
        "gbc" => "Game Boy Color",
        "gba" => "GBA",
        "nds" => "NDS",
        "3ds" | "cia" => "3DS",
        "n64" | "z64" | "v64" => "N64",
        "cso" => "PSP",
        "nsp" | "xci" | "nsz" | "xcz" => "Switch",
        "wbfs" => "Wii",
        "gcm" => "GameCube",
        _ => return None,
    })
}

fn region_of_name(stem: &str) -> Option<&'static str> {
    let found = REGION.captures(stem)?[1].to_lowercase();
    Some(match found.as_str() {
        "japan" | "jpn" | "jp" | "j" | "日本" | "日版" => "日本",
        "usa" | "us" | "u" | "美国" | "美版" => "美国",
        "europe" | "eur" | "eu" | "e" | "欧洲" | "欧版" => "欧洲",
        "korea" | "kor" | "kr" | "韩国" => "韩国",
        "china" | "chn" | "cn" | "中国" | "国行" => "中国",
        "asia" => "亚洲",
        _ => "全球",
    })
}

/// 任天堂编号的最后一个字母说在哪里卖。
pub fn region_of_letter(letter: u8) -> Option<&'static str> {
    Some(match letter {
        b'J' => "日本",
        b'E' | b'N' => "美国",
        b'P' | b'D' | b'F' | b'I' | b'S' | b'H' | b'U' | b'V' | b'X' | b'Y' => "欧洲",
        b'K' => "韩国",
        b'C' => "中国",
        b'A' | b'O' | b'W' => "全球",
        _ => return None,
    })
}

fn nes(source: &Source) -> Result<Facts, String> {
    match source.read(0, 16)?.starts_with(b"NES\x1A") {
        true => Ok(Facts::default()),
        false => Err("文件头不对".into()),
    }
}

fn game_boy(source: &Source) -> Result<Facts, String> {
    let head = source.read(0x100, 0x50)?;
    // 开机时比对的标志图案，每张卡带都一样。
    if !head[4..].starts_with(&[0xCE, 0xED, 0x66, 0x66]) {
        return Err("文件头不对".into());
    }
    let color = head[0x43] & 0x80 != 0;
    // 彩色卡带的标题只有 11 个字，后面是编号。
    let title = &head[0x34..if color { 0x3F } else { 0x44 }];
    Ok(Facts {
        title: ascii(title),
        platform: Some(if color { "Game Boy Color" } else { "Game Boy" }),
        region: (head[0x4A] == 0).then_some("日本"),
        ..Facts::default()
    })
}

fn advance(source: &Source) -> Result<Facts, String> {
    let head = source.read(0, 0xC0)?;
    if head[0xB2] != 0x96 {
        return Err("文件头不对".into());
    }
    Ok(Facts {
        title: ascii(&head[0xA0..0xAC]),
        region: region_of_letter(head[0xAF]),
        ..Facts::default()
    })
}

fn super_famicom(source: &Source) -> Result<Facts, String> {
    // 有的前面多 512 字节复制机的头。
    let extra = if source.len() % 1024 == 512 { 512 } else { 0 };
    for at in [0x7FC0, 0xFFC0, 0x40_FFC0] {
        let Ok(head) = source.read(extra + at, 0x20) else {
            continue;
        };
        let sum = |at| u16_le(&head, at).unwrap_or(0);
        if sum(0x1C) ^ sum(0x1E) != 0xFFFF {
            continue;
        }
        let (title, _, _) = SHIFT_JIS.decode(&head[..21]);
        let title = one_line(title.trim_matches(['\0', ' ']));
        return Ok(Facts {
            title: Some(title).filter(|title| !title.is_empty()),
            region: match head[0x19] {
                0 => Some("日本"),
                1 => Some("美国"),
                2..=12 => Some("欧洲"),
                13 => Some("韩国"),
                _ => None,
            },
            ..Facts::default()
        });
    }
    Err("找不到文件头".into())
}

fn nintendo_64(source: &Source) -> Result<Facts, String> {
    let mut head = source.read(0, 0x40)?;
    // 三种存法：大端、每两字节对调、小端。
    match u32_be(&head, 0) {
        Some(0x8037_1240) => {}
        Some(0x3780_4012) => head.chunks_exact_mut(2).for_each(|pair| pair.reverse()),
        Some(0x4012_3780) => head.chunks_exact_mut(4).for_each(|four| four.reverse()),
        _ => return Err("文件头不对".into()),
    }
    let (title, _, _) = SHIFT_JIS.decode(&head[0x20..0x34]);
    let title = one_line(title.trim_matches(['\0', ' ']));
    Ok(Facts {
        title: Some(title).filter(|title| !title.is_empty()),
        region: region_of_letter(head[0x3E]),
        ..Facts::default()
    })
}

/// 头里指向一份横幅：图标加各种语言的标题，最后一行是出品方。
fn ds(source: &Source, icon: bool) -> Result<Facts, String> {
    let head = source.read(0, 0x200)?;
    let region = region_of_letter(head[0x0F]);
    let mut facts = Facts {
        title: ascii(&head[..12]),
        region,
        ..Facts::default()
    };
    let banner = u64::from(u32_le(&head, 0x68).unwrap_or(0));
    if banner == 0 {
        return Ok(facts);
    }
    let Ok(banner) = source.read(banner, 0x840) else {
        return Err("横幅不完整".into());
    };
    let titled = |index: usize| {
        let at = 0x240 + index * 0x100;
        Some(utf16(banner.get(at..at + 0x100)?)).filter(|text| !text.trim().is_empty())
    };
    // 0 日文，1 英文。
    let order = if region == Some("日本") {
        [0, 1]
    } else {
        [1, 0]
    };
    if let Some(text) = order.into_iter().find_map(titled) {
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        if let [name @ .., maker] = &lines[..] {
            if name.is_empty() {
                facts.title = Some(maker.to_string());
            } else {
                facts.title = Some(one_line(&name.join(" ")));
                facts.vendor = Some(maker.to_string());
            }
        }
    }
    if icon {
        facts.icon = ds_icon(&banner[0x20..0x240]);
    }
    Ok(facts)
}

/// 32 见方，八乘八一块，每点四位，零号颜色是透明。
fn ds_icon(bytes: &[u8]) -> Option<RgbaImage> {
    let (tiles, palette) = bytes.split_at(0x200);
    let mut image = RgbaImage::new(32, 32);
    for (index, pair) in tiles.iter().enumerate() {
        for (side, color) in [pair & 15, pair >> 4].into_iter().enumerate() {
            let point = index * 2 + side;
            let (tile, inside) = (point / 64, point % 64);
            let (x, y) = (tile % 4 * 8 + inside % 8, tile / 4 * 8 + inside / 8);
            let packed = u16_le(palette, usize::from(color) * 2)?;
            let part = |shift: u16| ((packed >> shift & 31) as u32 * 255 / 31) as u8;
            let alpha = if color == 0 { 0 } else { 255 };
            image.put_pixel(
                x as u32,
                y as u32,
                Rgba([part(0), part(5), part(10), alpha]),
            );
        }
    }
    Some(image)
}

/// 没加密的卡带镜像和安装包里有一份 SMDH：标题、出品方和图标。
fn three_ds(source: &Source, icon: bool) -> Result<Facts, String> {
    let head = source.read_some(0, 0x200)?;
    let card = if head.get(0x100..0x104) == Some(b"NCSD") {
        // 位置以 512 字节为单位。
        let first = u64::from(u32_le(&head, 0x120).unwrap_or(0)) * 0x200;
        Some(source.read(first, 0x200).map(|head| (first, head))?)
    } else if head.get(0x100..0x104) == Some(b"NCCH") {
        Some((0, head.clone()))
    } else {
        None
    };
    let (smdh, letter) = match card {
        Some((start, head)) => {
            let folder = start + u64::from(u32_le(&head, 0x1A0).unwrap_or(0)) * 0x200;
            let rows = source.read(folder, 0x200)?;
            let row = rows[..160]
                .chunks_exact(16)
                .find(|row| row.starts_with(b"icon\0"));
            let place = row.and_then(|row| u32_le(row, 8));
            let place = place.ok_or("加了密，或者没有标题")?;
            (folder + 0x200 + u64::from(place), head.get(0x159).copied())
        }
        None => (installed(&head)?, None),
    };
    let smdh = source.read_some(smdh, 0x36C0)?;
    if smdh.len() < 0x36C0 || !smdh.starts_with(b"SMDH") {
        return Err("加了密，读不到标题".into());
    }
    let titled = |index: usize| {
        let at = 8 + index * 0x200;
        let long = utf16(&smdh[at + 0x80..at + 0x180]);
        let short = utf16(&smdh[at..at + 0x80]);
        let title = one_line(if long.trim().is_empty() {
            &short
        } else {
            &long
        });
        (!title.is_empty()).then(|| (title, utf16(&smdh[at + 0x180..at + 0x200])))
    };
    // 0 日文，1 英文，6 简体中文，11 繁体中文。
    let found = [6, 11, 1, 0]
        .into_iter()
        .find_map(titled)
        .or_else(|| (0..12).find_map(titled));
    let sold = u32_le(&smdh, 0x2018).unwrap_or(0) & 0x7F;
    let (title, vendor) = found.unzip();
    Ok(Facts {
        title,
        vendor,
        region: match sold {
            1 => Some("日本"),
            2 => Some("美国"),
            4 | 8 | 12 => Some("欧洲"),
            16 => Some("中国"),
            32 => Some("韩国"),
            0x7F => Some("全球"),
            _ => letter.and_then(region_of_letter),
        },
        icon: if icon {
            three_ds_icon(&smdh[0x24C0..0x36C0])
        } else {
            None
        },
        ..Facts::default()
    })
}

/// 安装包（CIA）分几段，各补齐到 64 字节，图标在最后一段里。
fn installed(head: &[u8]) -> Result<u64, String> {
    let size = |at| u64::from(u32_le(head, at).unwrap_or(0));
    if size(0) != 0x2020 || size(0x14) < 0x400 {
        return Err("文件头不对，或者没有标题".into());
    }
    let content = u64_le(head, 0x18).unwrap_or(0);
    let parts = [size(0), size(8), size(12), size(16), content];
    let end = parts.iter().try_fold(0u64, |at, part| {
        at.checked_add(part.checked_next_multiple_of(64)?)
    });
    Ok(end.ok_or("文件头不对")? + 0x400)
}

/// 48 见方，八乘八一块，块里按之字形排，每点十六位。
fn three_ds_icon(bytes: &[u8]) -> Option<RgbaImage> {
    let mut image = RgbaImage::new(48, 48);
    for (index, point) in bytes.chunks_exact(2).enumerate().take(48 * 48) {
        let packed = u16_le(point, 0)?;
        let (tile, inside) = (index / 64, index % 64);
        let weave = |shift: usize| {
            (0..3).fold(0, |value, bit| {
                value | (inside >> (bit * 2 + shift) & 1) << bit
            })
        };
        let (x, y) = (tile % 6 * 8 + weave(0), tile / 6 * 8 + weave(1));
        let part = |shift: u16, bits: u16| {
            let most = (1u32 << bits) - 1;
            (u32::from(packed >> shift) & most) * 255 / most
        };
        let color = [part(11, 5), part(5, 6), part(0, 5)].map(|part| part as u8);
        image.put_pixel(
            x as u32,
            y as u32,
            Rgba([color[0], color[1], color[2], 255]),
        );
    }
    Some(image)
}
