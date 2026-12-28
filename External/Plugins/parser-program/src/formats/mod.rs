//! 单个文件：安装包、程序和游戏机的文件。按扩展名分给各格式，读出 [`Facts`]。

use std::path::Path;

use crate::facts::{Facts, MACOS, PORTABLE, WINDOWS};
use crate::naming;
use momobako_mutsuki_plugin_sdk::disk;

pub mod apk;
pub mod appimage;
pub mod arsc;
pub mod axml;
pub mod deb;
pub mod disc;
pub mod installer;
pub mod msi;
pub mod msix;
pub mod pe;
pub mod pe_version;
pub mod pkg;
pub mod rom;
pub mod rpm;
pub mod signature;
pub mod squashfs;

/// 归软件的扩展名。
pub const SOFTWARE: [&str; 12] = [
    "exe",
    "msi",
    "msix",
    "msixbundle",
    "appx",
    "appxbundle",
    "apk",
    "dmg",
    "pkg",
    "deb",
    "rpm",
    "appimage",
];
/// 归游戏的扩展名。`iso` 归压缩包，认出是游戏机的光盘才写类型。
pub const GAMES: [&str; 23] = [
    "nes", "sfc", "smc", "gb", "gbc", "gba", "nds", "3ds", "cia", "n64", "z64", "v64", "cso",
    "chd", "nsp", "xci", "wbfs", "rvz", "wia", "gcm", "nsz", "xcz", "iso",
];

pub fn known(extension: &str) -> bool {
    SOFTWARE.contains(&extension) || GAMES.contains(&extension)
}

/// 读一个文件。`stem` 是它在库里的名字（去掉扩展名），`icon` 说要不要读图标。
///
/// 内容坏了或加了密的只凭文件名，仍然有标题和平台；`iso` 里认不出是哪种游戏机的没有结果。
pub fn read(path: &Path, extension: &str, stem: &str, icon: bool) -> Result<Facts, String> {
    let extension = extension.to_ascii_lowercase();
    let read = match extension.as_str() {
        "exe" => pe::read(path, icon),
        "msi" => msi::read(path, icon),
        "msix" | "appx" | "msixbundle" | "appxbundle" => msix::read(path, icon),
        "apk" => apk::read(path, icon),
        "deb" => deb::read(path, icon),
        "rpm" => rpm::read(path),
        "appimage" => appimage::read(path, icon),
        "pkg" => pkg::read(path),
        "dmg" => Ok(Facts {
            platform: Some(MACOS),
            ..Facts::default()
        }),
        extension if GAMES.contains(&extension) => return rom::read(path, extension, stem, icon),
        _ => return Err("不认得这种文件".into()),
    };
    // 坏文件也要有平台：宿主靠它知道读过了，不会每次同步都再读一遍。
    let mut facts = match read {
        Ok(facts) => facts,
        Err(error) if disk::is_lost(path) => return Err(error),
        Err(error) => {
            eprintln!("only the name of {} is used: {error}", path.display());
            Facts {
                platform: Some(platform(&extension)),
                ..Facts::default()
            }
        }
    };
    if naming::key(stem).contains("portable") || stem.contains("便携") || stem.contains("绿色版")
    {
        facts.installer = Some(PORTABLE);
    }
    Ok(facts.finish(stem))
}

fn platform(extension: &str) -> &'static str {
    match extension {
        "apk" => crate::facts::ANDROID,
        "deb" | "rpm" | "appimage" => crate::facts::LINUX,
        "pkg" | "dmg" => MACOS,
        _ => WINDOWS,
    }
}
