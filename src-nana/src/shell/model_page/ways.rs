//! 怎么看模型：显示方式、光从哪边来、画不画尺寸、全屏的背景。对所有模型都算，记在 `models.json` 里。

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::settings;

/// 怎么显示。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Show {
    /// 带颜色和贴图。
    #[default]
    Full,
    /// 白模。
    Plain,
    /// 线框。
    Wire,
}

impl Show {
    pub(super) const ALL: [(&'static str, &'static str, Self); 3] = [
        ("full", "贴图", Self::Full),
        ("plain", "白模", Self::Plain),
        ("wire", "线框", Self::Wire),
    ];

    pub(super) fn name(self) -> &'static str {
        let mut all = Self::ALL.iter();
        all.find(|(.., one)| *one == self)
            .map_or("", |(_, name, _)| name)
    }
}

/// 全屏的背景。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Back {
    /// 跟主题，和页面上一样。
    #[default]
    Theme,
    White,
    Grey,
    Dark,
}

impl Back {
    pub(super) const ALL: [(&'static str, &'static str, Self); 4] = [
        ("theme", "跟主题", Self::Theme),
        ("white", "白", Self::White),
        ("grey", "浅灰", Self::Grey),
        ("dark", "深色", Self::Dark),
    ];

    /// 顶上和底下的颜色。
    pub(super) fn colors(self, dark: bool) -> ([u8; 3], [u8; 3]) {
        let flat = |color| (color, color);
        match self {
            Self::Theme if dark => ([0x2c, 0x2d, 0x32], [0x1d, 0x1e, 0x22]),
            Self::Theme => ([0xf4, 0xf5, 0xf7], [0xe2, 0xe5, 0xea]),
            Self::White => flat([0xff, 0xff, 0xff]),
            Self::Grey => flat([0xdf, 0xe2, 0xe7]),
            Self::Dark => flat([0x1b, 0x1b, 0x1d]),
        }
    }
}

/// 记住的看法。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Ways {
    pub(super) show: Show,
    /// 光从哪边来，-1 是左，1 是右。
    pub(super) light: f32,
    /// 全屏时画出尺寸。
    pub(super) sides: bool,
    pub(super) back: Back,
}

/// 记看法的文件，和 `settings.json` 放在同一个目录。
pub(crate) fn ways_path() -> PathBuf {
    settings::default_path().with_file_name("models.json")
}

impl Ways {
    /// 画面顶上和底下的颜色。页面上总是跟主题。
    pub(super) fn backdrop(&self, full: bool, dark: bool) -> ([u8; 3], [u8; 3]) {
        let back = if full { self.back } else { Back::Theme };
        back.colors(dark)
    }

    /// 读记住的看法。没有这个文件或者坏了时用默认。
    pub(crate) fn load(path: &Path) -> Self {
        let raw = match std::fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(error) => {
                if error.kind() != ErrorKind::NotFound {
                    eprintln!("Nana 读取 3D 模型的看法失败：{error}");
                }
                return Self::default();
            }
        };
        match serde_json::from_str::<Value>(&raw) {
            Ok(value) => Self::from_value(&value),
            Err(error) => {
                eprintln!("Nana 3D 模型看法的文件看不懂，用默认：{error}");
                Self::default()
            }
        }
    }

    /// 缺了或者不认得的那几项用默认。
    fn from_value(value: &Value) -> Self {
        let named = |key: &str| value[key].as_str().unwrap_or_default().to_string();
        let (show, back) = (named("show"), named("background"));
        let show = Show::ALL.iter().find(|(name, ..)| *name == show);
        let back = Back::ALL.iter().find(|(name, ..)| *name == back);
        let light = value["light"].as_f64().unwrap_or_default();
        Self {
            show: show.map(|(.., one)| *one).unwrap_or_default(),
            light: light.clamp(-1.0, 1.0) as f32,
            sides: value["size"].as_bool().unwrap_or_default(),
            back: back.map(|(.., one)| *one).unwrap_or_default(),
        }
    }

    pub(crate) fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let show = Show::ALL.iter().find(|(.., one)| *one == self.show);
        let back = Back::ALL.iter().find(|(.., one)| *one == self.back);
        let body = json!({
            "show": show.map(|(name, ..)| *name),
            "light": self.light,
            "size": self.sides,
            "background": back.map(|(name, ..)| *name),
        });
        std::fs::write(path, format!("{body}\n")).map_err(|error| error.to_string())
    }
}

/// 屏幕上的颜色换成渲染器用的线性值。
pub(super) fn linear(value: u8) -> f32 {
    let value = f32::from(value) / 255.0;
    if value <= 0.040_45 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// 这个底色上该用浅色的字。
pub(super) fn is_dark(color: [u8; 3]) -> bool {
    color.iter().map(|part| u32::from(*part)).sum::<u32>() < 384
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 写下去读得回来，坏文件和不认得的值用默认。
    #[test]
    fn choices_are_remembered() {
        let folder = std::env::temp_dir().join(format!("momobako-models-{}", std::process::id()));
        let path = folder.join("models.json");
        let ways = Ways {
            show: Show::Wire,
            light: -0.5,
            sides: true,
            back: Back::Grey,
        };
        ways.save(&path).expect("写下去");
        assert_eq!(Ways::load(&path), ways);
        std::fs::write(&path, r#"{"show": "glass", "light": 7, "size": 1}"#).expect("改掉");
        let read = Ways::load(&path);
        assert_eq!(
            (read.show, read.light, read.sides),
            (Show::Full, 1.0, false)
        );
        std::fs::write(&path, "{").expect("写坏");
        assert_eq!(Ways::load(&path), Ways::default());
        std::fs::remove_dir_all(folder).expect("清掉");
    }
}
