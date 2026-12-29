//! 合集和文件夹能选的图标和颜色：库里只存键名，认不出的（别的程序带来的）当没选。
//!
//! 颜色是用户挑的内容色，不走主题角色；深色主题里提亮一档，和底色分得开。

use nana_ui::Icon;
use nana_ui::icons_tabler::{
    BOOK, CAMERA, COPY, DEVICE_TV, FLAG, FOLDER, HEART, HOME, MUSIC, PENCIL, PHOTO, STAR, SUN,
};
use nana_ui::runtime::{IconGlyph, NodeStyle, PaintColor, PaintContext, Painter};

use nana_ui_core::{PaintTransform, SemanticColorRole};

use crate::theme_map::is_dark;

/// 一个能选的图标。
#[derive(Clone, Copy, Debug)]
pub(crate) struct LookIcon {
    pub key: &'static str,
    pub label: &'static str,
    pub icon: Icon,
}

/// 合集没选图标时的样子：两张叠着的方片，前面那张在左下。图标库里只有朝右的，画的时候左右翻过来。
pub(crate) const COLLECTION: Icon = COPY;

const fn icon(key: &'static str, label: &'static str, icon: Icon) -> LookIcon {
    LookIcon { key, label, icon }
}

/// 能选的图标。第一个是默认的，存的时候写成没选；合集那里它换成合集的样子。
pub(crate) const ICONS: [LookIcon; 12] = [
    icon("folder", "文件夹", FOLDER),
    icon("sun", "太阳", SUN),
    icon("star", "星", STAR),
    icon("heart", "心", HEART),
    icon("flag", "旗", FLAG),
    icon("book", "书", BOOK),
    icon("pen", "笔", PENCIL),
    icon("home", "家", HOME),
    icon("music", "音符", MUSIC),
    icon("tv", "电视", DEVICE_TV),
    icon("image", "图片", PHOTO),
    icon("camera", "相机", CAMERA),
];

/// 一种能选的颜色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tint {
    pub key: &'static str,
    pub label: &'static str,
    pub rgb: [u8; 3],
}

const fn tint(key: &'static str, label: &'static str, rgb: [u8; 3]) -> Tint {
    Tint { key, label, rgb }
}

/// 不上色的那个点画成这个颜色。
pub(crate) const PLAIN: Tint = tint("", "不上色", [0x5b, 0x62, 0x70]);

pub(crate) const TINTS: [Tint; 6] = [
    tint("red", "红", [0xb3, 0x43, 0x4a]),
    tint("orange", "橙", [0xc8, 0x55, 0x3d]),
    tint("yellow", "黄", [0xc9, 0x8a, 0x12]),
    tint("green", "绿", [0x5e, 0x8c, 0x61]),
    tint("blue", "蓝", [0x3f, 0x6f, 0xa8]),
    tint("purple", "紫", [0x7a, 0x5a, 0xa0]),
];

/// 选了哪个图标。没选和认不出时是 `None`。
pub(crate) fn icon_of(key: Option<&str>) -> Option<LookIcon> {
    let key = key?;
    ICONS.into_iter().find(|icon| icon.key == key)
}

/// 选了哪种颜色。没选和认不出时是 `None`。
pub(crate) fn tint_of(key: Option<&str>) -> Option<Tint> {
    let key = key?;
    TINTS.into_iter().find(|tint| tint.key == key)
}

/// 一个地方的图标和颜色，存的键名原样留着。
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Look {
    pub icon: Option<String>,
    pub color: Option<String>,
}

impl Look {
    pub(crate) fn of(icon: &Option<String>, color: &Option<String>) -> Self {
        Self {
            icon: icon.clone(),
            color: color.clone(),
        }
    }

    /// 图标或颜色选过一样。认不出的不算。
    pub(crate) fn chosen(&self) -> bool {
        icon_of(self.icon.as_deref()).is_some() || self.tint().is_some()
    }

    /// 画哪个图标，没选时是 `plain`。
    pub(crate) fn glyph(&self, plain: Icon) -> Icon {
        icon_of(self.icon.as_deref()).map_or(plain, |icon| icon.icon)
    }

    pub(crate) fn tint(&self) -> Option<Tint> {
        tint_of(self.color.as_deref())
    }
}

/// 画出来的一个图标：几何、颜色和翻没翻。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Drawn {
    pub icon: Icon,
    pub tint: Option<Tint>,
    mirrored: bool,
    quiet: bool,
}

impl Look {
    /// 合集画成什么。
    pub(crate) fn collection(&self) -> Drawn {
        self.drawn(COLLECTION)
    }

    /// 画成什么，没选图标时是 `plain`。
    pub(crate) fn drawn(&self, plain: Icon) -> Drawn {
        let icon = self.glyph(plain);
        Drawn {
            icon,
            tint: self.tint(),
            mirrored: icon == COLLECTION,
            quiet: false,
        }
    }
}

impl Drawn {
    /// 没选颜色时画成灰的，放在字前面不抢眼。
    pub(crate) fn muted(mut self) -> Self {
        self.quiet = true;
        self
    }

    /// 图标节点，没选颜色时继承前景色。
    pub(crate) fn node(self, size: f32) -> IconGlyph {
        IconGlyph::new(self.icon).size(size).style(self.style())
    }

    /// 图标节点的样式，图标或颜色变了时和图标一起写。
    pub(crate) fn style(self) -> NodeStyle {
        let mut style = NodeStyle::default();
        if self.quiet {
            style.set_foreground(Some(SemanticColorRole::Muted));
        }
        if let Some(tint) = self.tint {
            style.painter = Some(
                TintedIcon {
                    icon: self.icon,
                    tint,
                }
                .into(),
            );
        }
        if self.mirrored {
            let layout = std::sync::Arc::make_mut(&mut style.layout);
            layout.transforms.transform = Some(PaintTransform {
                a: -1.0,
                ..PaintTransform::IDENTITY
            });
        }
        style
    }
}

/// 用内容色画的图标，占满它那一格。
#[derive(Clone, Copy, Debug)]
struct TintedIcon {
    icon: Icon,
    tint: Tint,
}

impl Painter for TintedIcon {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let color = shown_rgb(self.tint, is_dark(cx.theme_appearance()));
        let [red, green, blue] = color;
        let bounds = cx.bounds();
        cx.icon(bounds, self.icon, PaintColor::Rgba([red, green, blue, 1.0]));
    }

    fn paint_key(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        (format!("{:?}", self.icon), self.tint.rgb).hash(&mut hasher);
        hasher.finish()
    }
}

/// 深色主题里往白里提多少。
const LIFT: f32 = 0.35;

/// 这种颜色在这个主题里实际画成什么。
pub(crate) fn shown_rgb(tint: Tint, dark: bool) -> [f32; 3] {
    tint.rgb.map(|channel| {
        let value = f32::from(channel) / 255.0;
        if dark {
            value + (1.0 - value) * LIFT
        } else {
            value
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 对比度按 WCAG 算。
    fn contrast(a: [f32; 3], b: [f32; 3]) -> f32 {
        let light = |rgb: [f32; 3]| {
            let [r, g, b] = rgb.map(|value| {
                if value <= 0.040_45 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (a, b) = (light(a), light(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// 图标要在深浅两种底色上都看得清（非文字内容 3:1；黄色在白底上天生浅，放到 2.7）。
    #[test]
    fn colors_are_readable_on_both_themes() {
        use nana_ui_core::ThemeAppearance;
        for appearance in [ThemeAppearance::Light, ThemeAppearance::Dark] {
            let [r, g, b, _] = crate::theme_map::background_rgba(appearance);
            for tint in TINTS {
                let shown = shown_rgb(tint, is_dark(appearance));
                let ratio = contrast(shown, [r, g, b]);
                assert!(ratio >= 2.7, "{appearance:?} {}：{ratio}", tint.label);
            }
        }
    }

    /// 别的程序带来的名字认不出时当没选，不算选过。
    #[test]
    fn unknown_names_fall_back_to_the_default() {
        let look = Look {
            icon: Some("rocket".into()),
            color: Some("aqua".into()),
        };
        assert!(!look.chosen());
        assert_eq!(look.glyph(COLLECTION), COLLECTION);
        assert_eq!(look.tint(), None);
        let sun = Look::of(&Some("sun".into()), &None);
        assert!(sun.chosen());
        assert_eq!(sun.glyph(COLLECTION), SUN);
    }
}
