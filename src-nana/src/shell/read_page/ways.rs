//! 怎么翻页：双页、单页还是连着往下读，从哪边往哪边，第一页要不要单独放。
//!
//! 翻页方式对所有书都算，记在 `reader.json` 里；方向一套书记一份，没有选过时照文件上写的，文件上也没写时
//! 从右往左。

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::settings;
use crate::shell::media_page::menu::{Choice, Section};

/// 一次看几页。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    #[default]
    Double,
    Single,
    /// 连着往下读。
    Strip,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    /// 从右往左。
    #[default]
    Rtl,
    Ltr,
}

impl Layout {
    const NAMES: [(&str, Self); 3] = [
        ("double", Self::Double),
        ("single", Self::Single),
        ("strip", Self::Strip),
    ];
}

impl Direction {
    /// 元数据 `readingDirection` 的写法。
    pub(super) fn parse(text: &str) -> Option<Self> {
        match text {
            "rtl" => Some(Self::Rtl),
            "ltr" => Some(Self::Ltr),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Rtl => "rtl",
            Self::Ltr => "ltr",
        }
    }
}

/// 单子里选了哪一行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Layout(Layout),
    Direction(Direction),
    /// 「第一页单独放」开或关。
    CoverAlone,
}

const PICKS: [(&str, Pick); 6] = [
    ("read-double", Pick::Layout(Layout::Double)),
    ("read-single", Pick::Layout(Layout::Single)),
    ("read-strip", Pick::Layout(Layout::Strip)),
    ("read-rtl", Pick::Direction(Direction::Rtl)),
    ("read-ltr", Pick::Direction(Direction::Ltr)),
    ("read-cover", Pick::CoverAlone),
];

/// 行的键说的是哪一项。
pub(super) fn pick_of(key: &str) -> Option<Pick> {
    PICKS
        .iter()
        .find(|(known, _)| *known == key)
        .map(|(_, pick)| *pick)
}

/// 记住的翻页方式。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Ways {
    pub(super) layout: Layout,
    pub(super) cover_alone: bool,
    /// 选过方向的书，按一套书的身份。
    directions: BTreeMap<String, Direction>,
}

impl Default for Ways {
    fn default() -> Self {
        Self {
            layout: Layout::Double,
            cover_alone: true,
            directions: BTreeMap::new(),
        }
    }
}

/// 记翻页方式的文件，和 `settings.json` 放在同一个目录。
pub(crate) fn ways_path() -> PathBuf {
    settings::default_path().with_file_name("reader.json")
}

impl Ways {
    /// 读记住的翻页方式。没有这个文件或者坏了时用默认。
    pub(crate) fn load(path: &Path) -> Self {
        let raw = match std::fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(error) => {
                if error.kind() != ErrorKind::NotFound {
                    eprintln!("Nana 读取翻页方式失败：{error}");
                }
                return Self::default();
            }
        };
        match serde_json::from_str::<Value>(&raw) {
            Ok(value) => Self::from_value(&value),
            Err(error) => {
                eprintln!("Nana 翻页方式的文件看不懂，用默认：{error}");
                Self::default()
            }
        }
    }

    /// 缺了或者不认得的那几项用默认。
    fn from_value(value: &Value) -> Self {
        let mut ways = Self::default();
        let layout = value["layout"].as_str();
        if let Some((_, layout)) = Layout::NAMES.iter().find(|(name, _)| Some(*name) == layout) {
            ways.layout = *layout;
        }
        if let Some(alone) = value["coverAlone"].as_bool() {
            ways.cover_alone = alone;
        }
        for (series, direction) in value["directions"].as_object().into_iter().flatten() {
            if let Some(direction) = direction.as_str().and_then(Direction::parse) {
                ways.directions.insert(series.clone(), direction);
            }
        }
        ways
    }

    pub(crate) fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let layout = Layout::NAMES.iter().find(|(_, one)| *one == self.layout);
        let directions = self.directions.iter();
        let body = json!({
            "layout": layout.map(|(name, _)| name),
            "coverAlone": self.cover_alone,
            "directions": directions
                .map(|(series, one)| (series.clone(), json!(one.name())))
                .collect::<serde_json::Map<_, _>>(),
        });
        std::fs::write(path, format!("{body}\n")).map_err(|error| error.to_string())
    }

    pub(super) fn direction(&self, series: &str) -> Option<Direction> {
        self.directions.get(series).copied()
    }

    /// 选了一项，返回有没有变。
    pub(super) fn pick(&mut self, series: &str, pick: Pick) -> bool {
        let before = self.clone();
        match pick {
            Pick::Layout(layout) => self.layout = layout,
            Pick::Direction(direction) => {
                self.directions.insert(series.to_string(), direction);
            }
            Pick::CoverAlone => self.cover_alone = !self.cover_alone,
        }
        *self != before
    }
}

/// 现在怎么翻。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Way {
    pub layout: Layout,
    pub direction: Direction,
    pub cover_alone: bool,
}

impl Way {
    pub(super) fn picked(&self, pick: Pick) -> bool {
        match pick {
            Pick::Layout(layout) => self.layout == layout,
            Pick::Direction(direction) => self.direction == direction,
            Pick::CoverAlone => self.cover_alone,
        }
    }

    /// 按钮上的字：「双页，从右往左」。
    pub(super) fn words(&self) -> String {
        let direction = match self.direction {
            Direction::Rtl => "从右往左",
            Direction::Ltr => "从左往右",
        };
        match self.layout {
            Layout::Double => format!("双页，{direction}"),
            Layout::Single => format!("单页，{direction}"),
            Layout::Strip => "连着往下读".into(),
        }
    }

    /// 往后翻是往左。连着往下读时没有左右。
    pub(super) fn leftward(&self) -> bool {
        self.layout != Layout::Strip && self.direction == Direction::Rtl
    }

    /// 单子里的几段，用不上的不写。
    pub(super) fn sections(&self) -> Vec<Section> {
        let row = |key: &str, name: &str| Choice {
            key: key.into(),
            name: name.into(),
            note: String::new(),
        };
        let mut all = vec![Section {
            title: "翻页",
            rows: vec![
                row("read-double", "双页"),
                row("read-single", "单页"),
                row("read-strip", "连着往下读"),
            ],
        }];
        if self.layout != Layout::Strip {
            all.push(Section {
                title: "方向",
                rows: vec![row("read-rtl", "从右往左"), row("read-ltr", "从左往右")],
            });
        }
        if self.layout == Layout::Double {
            all.push(Section {
                title: "双页时",
                rows: vec![row("read-cover", "第一页单独放")],
            });
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每一行都有对应的选项。
    #[test]
    fn every_row_can_be_picked() {
        for layout in [Layout::Double, Layout::Single, Layout::Strip] {
            let way = Way {
                layout,
                ..Way::default()
            };
            for row in way.sections().into_iter().flat_map(|part| part.rows) {
                assert!(pick_of(&row.key).is_some(), "{}", row.key);
            }
        }
    }

    /// 写下去读得回来；方向只记给这一套书；坏文件用默认。
    #[test]
    fn choices_are_remembered() {
        let folder = std::env::temp_dir().join(format!("momobako-reader-{}", std::process::id()));
        let path = folder.join("reader.json");
        let mut ways = Ways::default();
        assert!(ways.pick("甲", Pick::Direction(Direction::Ltr)));
        assert!(ways.pick("甲", Pick::Layout(Layout::Single)));
        assert!(!ways.pick("甲", Pick::Layout(Layout::Single)));
        ways.save(&path).expect("写下去");
        let read = Ways::load(&path);
        assert_eq!(read, ways);
        assert_eq!(read.direction("甲"), Some(Direction::Ltr));
        assert_eq!(read.direction("乙"), None);
        std::fs::write(&path, "{").expect("写坏");
        assert_eq!(Ways::load(&path), Ways::default());
        std::fs::remove_dir_all(folder).expect("清掉");
    }
}
