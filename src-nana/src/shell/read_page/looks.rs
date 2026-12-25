//! 画面上的颜色。图片书的控件压在深色带上；文字书整块就是一张纸，控件用字的颜色直接写在纸上，不垫带子。

use nana_ui_core::{ColorOverrides, PaintColor, SemanticColor, SemanticColorRole};

use crate::book_text::Paper;
use crate::shell::image_view::dark_colors;
use crate::theme_map::MEDIA_CHIP;

/// 图片书翻页时的底色，和连着往下读时的底色。
const DESK: PaintColor = PaintColor::srgb([0.137, 0.145, 0.173, 1.0]);
const WELL: PaintColor = PaintColor::srgb([0.078, 0.082, 0.106, 1.0]);
/// 还没取到的页先垫这个颜色。
const BLANK: PaintColor = PaintColor::srgb([0.2, 0.21, 0.24, 1.0]);
/// 往下读时白纸会从带子底下经过，垫得更深一点。
const SHADE: PaintColor = PaintColor::srgb([0.063, 0.071, 0.102, 0.97]);
/// 往下读时字会从控件底下经过，纸色盖到这么深。
const VEIL: f32 = 0.94;

/// 画面用哪套颜色。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::shell) struct Look {
    /// 文字书的纸。
    pub paper: Option<Paper>,
    pub strip: bool,
}

impl Look {
    /// 这一片里控件取的颜色。
    pub(in crate::shell) fn colors(&self) -> ColorOverrides {
        let Some(paper) = self.paper else {
            return dark_colors();
        };
        use SemanticColorRole as Role;
        let ink = |amount: f32| rgb8(mix(paper, amount));
        let accent = if is_dark(paper) {
            SemanticColor::rgb8(0x7d, 0xb4, 0xee)
        } else {
            SemanticColor::rgb8(0x1f, 0x5f, 0x99)
        };
        [
            (Role::Background, ink(0.0)),
            (Role::Surface, ink(0.0)),
            (Role::Subtle, ink(0.06)),
            (Role::Hover, ink(0.08)),
            (Role::Active, ink(0.14)),
            (Role::Selected, ink(0.11)),
            (Role::Border, ink(0.24)),
            (Role::BorderSoft, ink(0.16)),
            (Role::Text, ink(1.0)),
            (Role::OnMedia, ink(1.0)),
            (Role::Muted, ink(0.66)),
            (Role::Faint, ink(0.5)),
            (Role::Accent, accent),
            (Role::AccentSoft, ink(0.11)),
            (Role::AccentSoftHover, ink(0.11)),
            (Role::AccentOnSoft, ink(1.0)),
            (Role::FocusSurface, ink(0.11)),
            (Role::FocusText, ink(1.0)),
        ]
        .into_iter()
        .fold(ColorOverrides::new(), |set, (role, color)| {
            set.with(role, color)
        })
    }

    /// 页后面的底色。
    pub(in crate::shell) fn desk(&self) -> PaintColor {
        match self.paper {
            Some(paper) => paint(paper.paper, 1.0),
            None if self.strip => WELL,
            None => DESK,
        }
    }

    /// 还没取到的页。
    pub(super) fn blank(&self) -> PaintColor {
        self.paper.map_or(BLANK, |paper| paint(paper.paper, 1.0))
    }

    /// 控件底下垫的：翻页时字不会到那里，纸上直接写。
    pub(in crate::shell) fn band(&self) -> PaintColor {
        match self.paper {
            Some(paper) => paint(paper.paper, if self.strip { VEIL } else { 0.0 }),
            None if self.strip => SHADE,
            None => MEDIA_CHIP,
        }
    }

    /// 左上角的返回。
    pub(super) fn corner(&self) -> PaintColor {
        self.paper
            .map_or(MEDIA_CHIP, |paper| paint(paper.paper, 0.0))
    }

    /// 压在画面中间的一句话。
    pub(super) fn note(&self) -> PaintColor {
        self.paper
            .map_or(MEDIA_CHIP, |paper| paint(mix(paper, 0.08), 1.0))
    }
}

/// 纸上盖一层字色：0 是纸，1 是字。
fn mix(paper: Paper, amount: f32) -> [u8; 3] {
    let one = |at: usize| {
        let (under, over) = (f32::from(paper.paper[at]), f32::from(paper.ink[at]));
        (under + (over - under) * amount).round() as u8
    };
    [one(0), one(1), one(2)]
}

fn is_dark(paper: Paper) -> bool {
    paper.paper.iter().map(|part| u32::from(*part)).sum::<u32>() < 384
}

fn rgb8([red, green, blue]: [u8; 3]) -> SemanticColor {
    SemanticColor::rgb8(red, green, blue)
}

pub(in crate::shell) fn paint([red, green, blue]: [u8; 3], alpha: f32) -> PaintColor {
    let part = |value: u8| f32::from(value) / 255.0;
    PaintColor::srgb([part(red), part(green), part(blue), alpha])
}
