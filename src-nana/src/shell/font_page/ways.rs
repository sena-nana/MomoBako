//! 怎么试排：写什么字、字号（页面上和全屏各一个）、行距、横排竖排、纸和墨。对所有字体都算，记在 `fonts.json` 里。

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::book_text::{Leading, Paper};
use crate::settings;

/// 试排的字号能选多小、多大。
pub(super) const SIZES: (u16, u16) = (12, 300);
/// 记下来的样张最长这么多字。
const LONGEST: usize = 2_000;

/// 纸和墨。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PaperPick {
    /// 跟主题。
    #[default]
    Theme,
    Cream,
    /// 砖红底米色字。
    Brick,
    Dark,
}

impl PaperPick {
    pub(super) const ALL: [(&'static str, &'static str, Self); 4] = [
        ("font-paper-theme", "跟主题", Self::Theme),
        ("font-paper-cream", "米黄", Self::Cream),
        ("font-paper-brick", "砖红", Self::Brick),
        ("font-paper-dark", "深色", Self::Dark),
    ];

    /// 现在的纸色和字色。
    pub(super) fn paper(self, dark: bool) -> Paper {
        let (paper, ink) = match self {
            Self::Theme if !dark => ([0xff, 0xff, 0xff], [0x1a, 0x1a, 0x1f]),
            Self::Cream => ([0xf3, 0xeb, 0xd9], [0x2c, 0x26, 0x1c]),
            Self::Brick => ([0x8f, 0x3f, 0x35], [0xf6, 0xe7, 0xd0]),
            Self::Theme | Self::Dark => ([0x1b, 0x1b, 0x1d], [0xec, 0xec, 0xee]),
        };
        Paper { paper, ink }
    }
}

/// 一行多高，是字号的几倍。
pub(super) fn line_ratio(leading: Leading) -> f32 {
    match leading {
        Leading::Tight => 1.05,
        Leading::Normal => 1.25,
        Leading::Loose => 1.6,
    }
}

const LEADINGS: [(&str, Leading); 3] = [
    ("tight", Leading::Tight),
    ("normal", Leading::Normal),
    ("loose", Leading::Loose),
];
const PAPERS: [(&str, PaperPick); 4] = [
    ("theme", PaperPick::Theme),
    ("cream", PaperPick::Cream),
    ("brick", PaperPick::Brick),
    ("dark", PaperPick::Dark),
];

/// 记住的试排方式。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Ways {
    /// 用户写的样张，没写过时没有。
    pub(super) sample: Option<String>,
    /// 页面上和全屏的字号。
    pub(super) sizes: [u16; 2],
    pub(super) leading: Leading,
    pub(super) upright: bool,
    pub(super) paper: PaperPick,
}

impl Default for Ways {
    fn default() -> Self {
        Self {
            sample: None,
            sizes: [108, 152],
            leading: Leading::Normal,
            upright: false,
            paper: PaperPick::Theme,
        }
    }
}

/// 记试排方式的文件，和 `settings.json` 放在同一个目录。
pub(crate) fn ways_path() -> PathBuf {
    settings::default_path().with_file_name("fonts.json")
}

impl Ways {
    /// 读记住的试排方式。没有这个文件或者坏了时用默认。
    pub(crate) fn load(path: &Path) -> Self {
        let raw = match std::fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(error) => {
                if error.kind() != ErrorKind::NotFound {
                    eprintln!("Nana 读取字体试排方式失败：{error}");
                }
                return Self::default();
            }
        };
        match serde_json::from_str::<Value>(&raw) {
            Ok(value) => Self::from_value(&value),
            Err(error) => {
                eprintln!("Nana 字体试排方式的文件看不懂，用默认：{error}");
                Self::default()
            }
        }
    }

    /// 缺了或者不认得的那几项用默认。
    fn from_value(value: &Value) -> Self {
        let mut ways = Self::default();
        let sample = value["sample"].as_str().unwrap_or_default();
        if !sample.trim().is_empty() {
            ways.sample = Some(sample.chars().take(LONGEST).collect());
        }
        for (size, key) in ways.sizes.iter_mut().zip(["size", "fullSize"]) {
            if let Some(written) = value[key].as_u64() {
                *size = written.clamp(SIZES.0.into(), SIZES.1.into()) as u16;
            }
        }
        let leading = value["leading"].as_str().unwrap_or_default();
        if let Some((_, one)) = LEADINGS.iter().find(|(name, _)| *name == leading) {
            ways.leading = *one;
        }
        let paper = value["paper"].as_str().unwrap_or_default();
        if let Some((_, one)) = PAPERS.iter().find(|(name, _)| *name == paper) {
            ways.paper = *one;
        }
        ways.upright = value["vertical"].as_bool().unwrap_or_default();
        ways
    }

    pub(crate) fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let leading = LEADINGS.iter().find(|(_, one)| *one == self.leading);
        let paper = PAPERS.iter().find(|(_, one)| *one == self.paper);
        let sample = self.sample.as_deref().unwrap_or_default();
        let body = json!({
            "sample": sample.chars().take(LONGEST).collect::<String>(),
            "size": self.sizes[0],
            "fullSize": self.sizes[1],
            "leading": leading.map(|(name, _)| *name),
            "vertical": self.upright,
            "paper": paper.map(|(name, _)| *name),
        });
        std::fs::write(path, format!("{body}\n")).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 写下去读得回来，坏文件和不认得的值用默认。
    #[test]
    fn choices_are_remembered() {
        let folder = std::env::temp_dir().join(format!("momobako-fonts-{}", std::process::id()));
        let path = folder.join("fonts.json");
        let ways = Ways {
            sample: Some("信写给守灯的人\nLighthouse 1938".into()),
            sizes: [72, 300],
            leading: Leading::Loose,
            upright: true,
            paper: PaperPick::Brick,
        };
        ways.save(&path).expect("写下去");
        assert_eq!(Ways::load(&path), ways);
        std::fs::write(&path, r#"{"size": 9000, "paper": "pink", "sample": "  "}"#).expect("改掉");
        let read = Ways::load(&path);
        assert_eq!(read.sizes, [SIZES.1, 152]);
        assert_eq!((read.paper, read.sample), (PaperPick::Theme, None));
        std::fs::write(&path, "{").expect("写坏");
        assert_eq!(Ways::load(&path), Ways::default());
        std::fs::remove_dir_all(folder).expect("清掉");
    }
}
