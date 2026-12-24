//! 素材展示方式（瀑布流、段落、版面、自适应、网格、列表），以及它和缩略图大小、排序、详情开合的持久化。
//!
//! 这些和每种类型选的视图一起存在 `file-display.json`：文件缺失、损坏或值未知时一律
//! 用自适应和名称升序，不把错误带到页面上。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::settings;

use super::{FileSort, FilesState};

/// 素材展示方式。未知值回到自适应。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DisplayMode {
    #[default]
    Adaptive,
    Masonry,
    /// 段落：按收集时间分段。
    Timeline,
    /// 版面：不同类型占不同形状的格子。
    Modular,
    Grid,
    List,
}

impl DisplayMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Adaptive => "自适应",
            Self::Masonry => "瀑布流",
            Self::Timeline => "段落",
            Self::Modular => "版面",
            Self::Grid => "网格",
            Self::List => "列表",
        }
    }

    pub fn storage_value(self) -> &'static str {
        match self {
            Self::Adaptive => "adaptive",
            Self::Masonry => "masonry",
            Self::Timeline => "timeline",
            Self::Modular => "modular",
            Self::Grid => "grid",
            Self::List => "list",
        }
    }

    /// 只接受英文值（`adaptive` 等）和中文标签。空串和其他值都是自适应。
    pub fn parse(raw: &str) -> Self {
        match raw.trim() {
            "adaptive" | "自适应" => Self::Adaptive,
            "masonry" | "瀑布流" => Self::Masonry,
            "timeline" | "段落" => Self::Timeline,
            "modular" | "版面" => Self::Modular,
            "grid" | "网格" => Self::Grid,
            "list" | "列表" => Self::List,
            other => {
                if !other.is_empty() {
                    eprintln!("Nana 未知的素材展示方式，改用自适应：{other}");
                }
                Self::Adaptive
            }
        }
    }

    pub fn is_list(self) -> bool {
        self == Self::List
    }
}

/// 缩略图大小相对设计尺寸的倍数，夹到能看清又放得下的范围。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThumbnailScale(f32);

impl ThumbnailScale {
    pub const MIN: f32 = 0.6;
    pub const MAX: f32 = 2.0;

    /// 不是有限数时用默认大小。
    pub fn new(value: f32) -> Self {
        if value.is_finite() {
            Self(value.clamp(Self::MIN, Self::MAX))
        } else {
            Self::default()
        }
    }

    pub fn get(self) -> f32 {
        self.0
    }
}

impl Default for ThumbnailScale {
    fn default() -> Self {
        Self(1.0)
    }
}

impl FilesState {
    /// 从偏好文件读展示方式、排序和详情开合。文件缺失、损坏或值未知时都用默认。
    pub fn load_display_mode_file(&mut self, path: &Path) {
        (
            self.display_mode,
            self.sort,
            self.detail_hidden,
            self.thumbnail_scale,
            self.views,
        ) = match fs::read_to_string(path) {
            Ok(raw) => preferences_from_file(&raw),
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("Nana 读取展示方式失败：{error}");
                }
                Default::default()
            }
        };
    }

    pub fn save_display_mode_file(&self, path: &Path) {
        if let Some(parent) = path.parent() {
            if let Err(error) = fs::create_dir_all(parent) {
                eprintln!("Nana 创建展示方式目录失败：{error}");
            }
        }
        let body = serde_json::json!({
            "detailClosed": self.detail_hidden,
            "mode": self.display_mode.storage_value(),
            "views": self.views,
            "thumbnailScale": self.thumbnail_scale.get(),
            "sort": {
                "field": self.sort.field.value(),
                "direction": self.sort.direction(),
            },
        });
        if let Err(error) = fs::write(path, format!("{body}\n")) {
            eprintln!("Nana 保存展示方式失败：{error}");
        }
    }
}

/// 展示方式、排序、详情收没收起、缩略图大小和每种类型的视图。
type Preferences = (
    DisplayMode,
    FileSort,
    bool,
    ThumbnailScale,
    BTreeMap<String, String>,
);

/// 旧文件只有 `mode`，别的缺了用默认，不算损坏。以前的 `detailHidden` 不再读：那时页头有开关，现在详情
/// 只在选中时出现，沿用旧值的话选中什么都没有反应。
fn preferences_from_file(raw: &str) -> Preferences {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) else {
        eprintln!("Nana 展示方式文件不是 JSON");
        return Default::default();
    };
    let mode = match value.get("mode").and_then(|item| item.as_str()) {
        Some(mode) => DisplayMode::parse(mode),
        None => {
            eprintln!("Nana 展示方式文件缺少 mode");
            DisplayMode::Adaptive
        }
    };
    let sort = value.get("sort").map_or_else(FileSort::default, |sort| {
        let text = |key: &str| sort.get(key).and_then(|item| item.as_str()).unwrap_or("");
        FileSort::parse(text("field"), text("direction"))
    });
    let detail_hidden = value
        .get("detailClosed")
        .and_then(|item| item.as_bool())
        .unwrap_or(false);
    let scale = value
        .get("thumbnailScale")
        .and_then(|item| item.as_f64())
        .map_or_else(ThumbnailScale::default, |scale| {
            ThumbnailScale::new(scale as f32)
        });
    let views = value
        .get("views")
        .and_then(|item| serde_json::from_value(item.clone()).ok())
        .unwrap_or_default();
    (mode, sort, detail_hidden, scale, views)
}

pub fn display_mode_path() -> PathBuf {
    settings::default_path().with_file_name("file-display.json")
}
