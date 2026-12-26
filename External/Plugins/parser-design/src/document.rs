//! 各种格式读出来都换成同一份说明：画面多大、有哪些画板和图层、用了什么字体、链接着哪些文件。
//! 交给宿主的样子也在这里定。

use std::collections::HashSet;
use std::path::PathBuf;

use serde_json::{json, Map, Value};

use crate::blend::Blend;

/// 最多交回这么多个图层，合同里定的。
const MAX_LAYERS: usize = 5000;
/// 画板、字体、链接各最多交回这么多。
const MAX_LISTED: usize = 1000;
/// 名字和文字图层的内容最多这么多个字。
const MAX_NAME: usize = 200;
const MAX_TEXT: usize = 2000;

/// 画得出什么样的画面。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Picture {
    /// 原尺寸的整张画面。
    Full,
    /// 只有文件里自带的小图。
    Preview,
    #[default]
    None,
}

impl Picture {
    fn word(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Preview => "preview",
            Self::None => "none",
        }
    }
}

/// 一块长方形，单位是画面的像素。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: i64,
    pub y: i64,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub fn new(x: i64, y: i64, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// 由上左下右四条边来，边写反了的当成空的。
    pub fn from_edges(top: i64, left: i64, bottom: i64, right: i64) -> Self {
        let side = |from: i64, to: i64| {
            u32::try_from(to.saturating_sub(from).clamp(0, i64::from(u32::MAX))).unwrap_or(0)
        };
        Self::new(left, top, side(left, right), side(top, bottom))
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// 把几块都包住的最小一块。
    pub fn around(all: impl IntoIterator<Item = Self>) -> Option<Self> {
        all.into_iter().reduce(|a, b| {
            Self::from_edges(
                a.y.min(b.y),
                a.x.min(b.x),
                (a.y + i64::from(a.height)).max(b.y + i64::from(b.height)),
                (a.x + i64::from(a.width)).max(b.x + i64::from(b.width)),
            )
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Board {
    /// 文件里认不出名字时是空的，不编。
    pub name: String,
    pub place: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Group,
    Pixel,
    Text,
    Shape,
    Adjustment,
    Other,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Self::Group => "group",
            Self::Pixel => "pixel",
            Self::Text => "text",
            Self::Shape => "shape",
            Self::Adjustment => "adjustment",
            Self::Other => "other",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub id: String,
    pub name: String,
    pub level: usize,
    pub kind: Kind,
    pub blend: Blend,
    /// 0 到 1。
    pub opacity: f32,
    pub visible: bool,
    pub drawable: bool,
    pub text: Option<String>,
}

impl Layer {
    pub fn new(id: impl ToString, name: impl Into<String>, level: usize, kind: Kind) -> Self {
        Self {
            id: id.to_string(),
            name: name.into(),
            level,
            kind,
            blend: Blend::Normal,
            opacity: 1.0,
            visible: true,
            drawable: false,
            text: None,
        }
    }

    fn value(&self) -> Value {
        let mut value = json!({
            "id": self.id,
            "name": short(&self.name, MAX_NAME),
            "level": self.level,
            "kind": self.kind.word(),
            "opacity": (self.opacity.clamp(0.0, 1.0) * 100.0).round() as u32,
            "visible": self.visible,
            "drawable": self.drawable,
        });
        if self.blend != Blend::Normal {
            value["blend"] = json!(self.blend.name());
        }
        if let Some(text) = &self.text {
            value["text"] = json!(short(text, MAX_TEXT));
        }
        value
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Font {
    pub name: String,
    pub family: String,
    pub style: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub name: String,
    /// 在设计稿的文件夹或下面找到了才有。
    pub path: Option<PathBuf>,
}

/// 一份设计稿的说明。
#[derive(Clone, Debug, Default)]
pub struct Document {
    pub format: &'static str,
    pub tool: Option<&'static str>,
    pub width: u32,
    pub height: u32,
    pub color_mode: Option<&'static str>,
    pub dpi: Option<f64>,
    pub picture: Picture,
    pub reason: Option<String>,
    pub boards: Vec<Board>,
    /// 画板总数；有的画板不在预览图上，不列在 `boards` 里，这里照算。
    pub board_count: usize,
    pub layers: Vec<Layer>,
    pub fonts: Vec<Font>,
    pub links: Vec<Link>,
}

impl Document {
    /// 照合同交给宿主。
    pub fn value(&self) -> Value {
        let mut value = Map::new();
        value.insert("format".into(), json!(self.format));
        if let Some(tool) = self.tool {
            value.insert("tool".into(), json!(tool));
        }
        value.insert("width".into(), json!(self.width));
        value.insert("height".into(), json!(self.height));
        if let Some(mode) = self.color_mode {
            value.insert("colorMode".into(), json!(mode));
        }
        if let Some(dpi) = self.dpi.filter(|dpi| dpi.is_finite() && *dpi > 0.0) {
            value.insert("dpi".into(), json!((dpi * 100.0).round() / 100.0));
        }
        value.insert("picture".into(), json!(self.picture.word()));
        if let Some(reason) = &self.reason {
            value.insert("reason".into(), json!(reason));
        }
        let boards = self.boards.iter().take(MAX_LISTED).map(|board| {
            let place = board.place;
            json!({
                "name": short(&board.name, MAX_NAME),
                "x": place.x, "y": place.y, "width": place.width, "height": place.height,
            })
        });
        value.insert("boards".into(), boards.collect());
        let layers = self.layers.iter().take(MAX_LAYERS).map(Layer::value);
        value.insert("layers".into(), layers.collect());
        let mut seen = HashSet::new();
        let fonts = self.fonts.iter().filter(|font| seen.insert(&font.name));
        let fonts = fonts.take(MAX_LISTED).map(|font| {
            let mut value = json!({ "name": font.name, "family": font.family });
            if let Some(style) = &font.style {
                value["style"] = json!(style);
            }
            value
        });
        value.insert("fonts".into(), fonts.collect());
        let mut seen = HashSet::new();
        let links = self.links.iter();
        let links = links.filter(|link| seen.insert((&link.name, &link.path)));
        let links = links.take(MAX_LISTED).map(|link| match &link.path {
            Some(path) => json!({ "name": short(&link.name, MAX_NAME), "path": path }),
            None => json!({ "name": short(&link.name, MAX_NAME), "missing": true }),
        });
        value.insert("links".into(), links.collect());
        Value::Object(value)
    }

    /// 把画板挪到以画面左上角为原点。
    pub fn move_boards(&mut self, x: i64, y: i64) {
        for board in &mut self.boards {
            board.place.x -= x;
            board.place.y -= y;
        }
    }

    pub fn whole(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }

    /// 第几个画板在哪里。
    pub fn board(&self, index: usize) -> Result<Rect, String> {
        let board = self.boards.get(index).ok_or("没有这个画板")?;
        if board.place.is_empty() {
            return Err("这个画板是空的".into());
        }
        Ok(board.place)
    }
}

fn short(text: &str, most: usize) -> String {
    text.chars().take(most).collect()
}

/// 要画什么。
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Whole,
    Board(usize),
    Layer(String),
}
