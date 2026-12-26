//! 存档在哪。只说确定的：按引擎的规矩推出位置，真有这个文件夹才算。

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::folder::game::unity_names;
use crate::folder::look::{extension, stem, Look};
use crate::folder::{Found, Kind};

/// 用户自己的几个文件夹。测试里换成假的。
#[derive(Default)]
pub struct Homes {
    /// `AppData/Roaming`。
    pub roaming: Option<PathBuf>,
    /// `AppData/Local`。
    pub local: Option<PathBuf>,
    /// `AppData/LocalLow`。
    pub low: Option<PathBuf>,
    /// Linux 的 `~/.config`。
    pub config: Option<PathBuf>,
}

impl Homes {
    pub fn of_user() -> Self {
        let place = |name: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        let home = place("HOME");
        Self {
            roaming: place("APPDATA"),
            local: place("LOCALAPPDATA"),
            low: place("USERPROFILE").map(|home| home.join("AppData").join("LocalLow")),
            config: place("XDG_CONFIG_HOME").or_else(|| Some(home?.join(".config"))),
        }
    }
}

/// 名字是从游戏里读来的，只能当一层文件夹用。
fn child(home: &Option<PathBuf>, names: &[&str]) -> Option<PathBuf> {
    let plain = |name: &str| {
        !name.trim().is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', ':'])
    };
    let mut path = home.clone()?;
    if !names.iter().copied().all(plain) {
        return None;
    }
    path.extend(names);
    Some(path)
}

pub fn place(look: &Look, found: &Found, homes: &Homes) -> Option<Value> {
    if found.kind != Kind::Game {
        return None;
    }
    let answer = |path: &Path, label: String| Some(json!({ "path": path, "label": label }));
    let own = |names: &[&str]| {
        let name = names.iter().find_map(|name| look.folder(name))?;
        // 空的文件夹说明存档不在这里，或者还没玩过。
        let list = look.list(&name)?;
        (!list.files.is_empty() || !list.folders.is_empty()).then_some(name)
    };
    let inside = match found.engine {
        Some("RPG Maker MV" | "RPG Maker MZ") => own(&["save", "www/save", "resources/app/save"]),
        Some("Ren'Py") => own(&["game/saves"]),
        _ => own(&[
            "save",
            "saves",
            "savedata",
            "SaveData",
            "UserData",
            "セーブ",
            "存档",
        ]),
    };
    if let Some(name) = inside {
        return answer(&look.path(&name), format!("游戏文件夹里的 {name}"));
    }
    let list = look.list("")?;
    let saved = |name: &String| {
        let extension = extension(name);
        ["lsd", "rxdata", "rvdata", "rvdata2"].contains(&extension.as_str())
            && name.to_lowercase().starts_with("save")
    };
    if found
        .engine
        .is_some_and(|engine| engine.starts_with("RPG Maker"))
        && list.files.iter().any(saved)
    {
        return answer(&look.root, "和游戏放在一起".into());
    }
    let (path, label) = match found.engine? {
        "Unity" => {
            let (company, product) = unity_names(look, &found.lead)?;
            let names = [company.as_str(), product.as_str()];
            let low = child(&homes.low, &names).filter(|path| path.is_dir());
            let path = low.or_else(|| child(&homes.config, &["unity3d", names[0], names[1]]))?;
            (path, format!("LocalLow/{company}/{product}"))
        }
        "Unreal Engine" => {
            let name = stem(&found.lead);
            let path = child(&homes.local, &[name, "Saved", "SaveGames"])?;
            (path, format!("AppData/Local/{name}"))
        }
        "Ren'Py" => {
            let options = look.text("game/options.rpy")?;
            let line = options
                .lines()
                .find(|line| line.contains("config.save_directory"))?;
            let name = line.split(['"', '\'']).nth(1)?;
            (
                child(&homes.roaming, &["RenPy", name])?,
                format!("AppData/Roaming/RenPy/{name}"),
            )
        }
        _ => return None,
    };
    path.is_dir().then(|| answer(&path, label))?
}
