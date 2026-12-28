//! 用网页做的游戏：Electron、NW.js 套着的，和直接用浏览器打开的。

use super::asar::Asar;
use super::look::{join, Look};
use crate::formats::msix::{entry, open_zip};

/// 网页部分在哪，和从什么特征认出的引擎。
pub enum Page {
    Folder(String),
    Asar(Asar),
    /// NW.js 的 `package.nw`，一个 ZIP。
    Zip(String),
}

/// 有哪个文件就是哪个引擎。
const SIGNS: [(&str, &str); 6] = [
    ("js/rmmz_core.js", "RPG Maker MZ"),
    ("js/rpg_core.js", "RPG Maker MV"),
    ("tyrano/plugins/kag/kag.js", "TyranoBuilder"),
    ("c3runtime.js", "Construct 3"),
    ("scripts/c3runtime.js", "Construct 3"),
    ("c2runtime.js", "Construct 2"),
];

impl Page {
    /// 找到网页部分。顺序固定：解开的在前。
    pub fn find(look: &Look) -> Option<Self> {
        for folder in ["resources/app", "www", ""] {
            let Some(folder) = look.folder(folder) else {
                continue;
            };
            let page = |name: &str| look.file(&join(&folder, name)).is_some();
            if page("index.html") || page("package.json") {
                return Some(Self::Folder(folder));
            }
        }
        if let Some(file) = look.file("resources/app.asar") {
            match Asar::open(&look.opened(&file)) {
                Ok(asar) => return Some(Self::Asar(asar)),
                Err(error) => eprintln!("app.asar not read: {error}"),
            }
        }
        look.file("package.nw").map(Self::Zip)
    }

    /// 是哪个引擎；不像游戏的没有。
    pub fn engine(&self, look: &Look) -> Option<&'static str> {
        match self {
            Self::Folder(folder) => {
                // 有的 `www` 外面还有一层。
                let bases = [folder.clone(), join(folder, "www")];
                let has = |sign: &str| {
                    bases
                        .iter()
                        .any(|base| look.file(&join(base, sign)).is_some())
                };
                let found = SIGNS.iter().find(|(sign, _)| has(sign));
                let scenario = || look.folder(&join(folder, "data/scenario")).is_some();
                let tyrano = || look.folder(&join(folder, "tyrano")).is_some() && scenario();
                found
                    .map(|(_, engine)| *engine)
                    .or_else(|| tyrano().then_some("TyranoBuilder"))
            }
            Self::Asar(asar) => {
                let found = SIGNS
                    .iter()
                    .find(|(sign, _)| asar.holds(sign.rsplit('/').next().unwrap_or(sign)));
                let native = asar.holds("greenworks") || asar.holds("steamworks.js");
                let phaser = || asar.holds("phaser.min.js") || asar.holds("phaser.js");
                found.map(|(_, engine)| *engine).or_else(|| {
                    let scenario = asar.holds("tyrano") && asar.holds("scenario");
                    if scenario {
                        Some("TyranoBuilder")
                    } else if phaser() {
                        Some("Phaser")
                    } else {
                        native.then_some("Electron")
                    }
                })
            }
            Self::Zip(file) => {
                let zip = open_zip(&look.opened(file)).ok()?;
                let found = SIGNS
                    .iter()
                    .find(|(sign, _)| zip.file_names().flatten().any(|name| name.ends_with(sign)));
                found.map(|(_, engine)| *engine)
            }
        }
    }

    /// 网页部分里的一份文字。
    pub fn text(&self, look: &Look, name: &str) -> Option<String> {
        const MOST: u64 = 4 * 1024 * 1024;
        match self {
            Self::Folder(folder) => look.text(&join(folder, name)),
            Self::Asar(asar) => asar.text(name),
            Self::Zip(file) => {
                let mut zip = open_zip(&look.path(file)).ok()?;
                Some(crate::text::decode(&entry(&mut zip, name, MOST)?))
            }
        }
    }

    pub fn json(&self, look: &Look, name: &str) -> Option<serde_json::Value> {
        let text = self.text(look, name)?;
        match serde_json::from_str(text.trim_start_matches('\u{FEFF}')) {
            Ok(value) => Some(value),
            Err(error) => {
                eprintln!("{name} is not valid json: {error}");
                None
            }
        }
    }
}
