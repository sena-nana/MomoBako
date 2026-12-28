//! 图层混合模式：中文名（和 Photoshop 中文版一致）和算法。

/// 混合模式。算不了的留着名字，画的时候按正常来。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Blend {
    Normal,
    Dissolve,
    Darken,
    Multiply,
    ColorBurn,
    LinearBurn,
    DarkerColor,
    Lighten,
    Screen,
    ColorDodge,
    LinearDodge,
    LighterColor,
    Overlay,
    SoftLight,
    HardLight,
    VividLight,
    LinearLight,
    PinLight,
    HardMix,
    Difference,
    Exclusion,
    Subtract,
    Divide,
    Hue,
    Saturation,
    Color,
    Luminosity,
    /// 文件夹自己不合成，里面的图层直接和下面的混合。
    PassThrough,
    Other(&'static str),
}

impl Blend {
    pub fn name(self) -> &'static str {
        match self {
            Self::Normal => "正常",
            Self::Dissolve => "溶解",
            Self::Darken => "变暗",
            Self::Multiply => "正片叠底",
            Self::ColorBurn => "颜色加深",
            Self::LinearBurn => "线性加深",
            Self::DarkerColor => "深色",
            Self::Lighten => "变亮",
            Self::Screen => "滤色",
            Self::ColorDodge => "颜色减淡",
            Self::LinearDodge => "线性减淡（添加）",
            Self::LighterColor => "浅色",
            Self::Overlay => "叠加",
            Self::SoftLight => "柔光",
            Self::HardLight => "强光",
            Self::VividLight => "亮光",
            Self::LinearLight => "线性光",
            Self::PinLight => "点光",
            Self::HardMix => "实色混合",
            Self::Difference => "差值",
            Self::Exclusion => "排除",
            Self::Subtract => "减去",
            Self::Divide => "划分",
            Self::Hue => "色相",
            Self::Saturation => "饱和度",
            Self::Color => "颜色",
            Self::Luminosity => "明度",
            Self::PassThrough => "穿透",
            Self::Other(name) => name,
        }
    }

    /// PSD 里的四个字母。不认得的按正常。
    pub fn from_psd(key: &[u8]) -> Self {
        match key {
            b"diss" => Self::Dissolve,
            b"dark" => Self::Darken,
            b"mul " => Self::Multiply,
            b"idiv" => Self::ColorBurn,
            b"lbrn" => Self::LinearBurn,
            b"dkCl" => Self::DarkerColor,
            b"lite" => Self::Lighten,
            b"scrn" => Self::Screen,
            b"div " => Self::ColorDodge,
            b"lddg" => Self::LinearDodge,
            b"lgCl" => Self::LighterColor,
            b"over" => Self::Overlay,
            b"sLit" => Self::SoftLight,
            b"hLit" => Self::HardLight,
            b"vLit" => Self::VividLight,
            b"lLit" => Self::LinearLight,
            b"pLit" => Self::PinLight,
            b"hMix" => Self::HardMix,
            b"diff" => Self::Difference,
            b"smud" => Self::Exclusion,
            b"fsub" => Self::Subtract,
            b"fdiv" => Self::Divide,
            b"hue " => Self::Hue,
            b"sat " => Self::Saturation,
            b"colr" => Self::Color,
            b"lum " => Self::Luminosity,
            b"pass" => Self::PassThrough,
            _ => Self::Normal,
        }
    }

    /// Krita 和 OpenRaster 写的名字；OpenRaster 的前面带 `svg:` 或 `krita:`。
    pub fn from_word(word: &str) -> Self {
        let word = word.rsplit(':').next().unwrap_or(word);
        match word {
            "normal" | "src-over" | "" => Self::Normal,
            "dissolve" => Self::Dissolve,
            "darken" => Self::Darken,
            "multiply" => Self::Multiply,
            "burn" | "color-burn" => Self::ColorBurn,
            "linear_burn" => Self::LinearBurn,
            "darker color" => Self::DarkerColor,
            "lighten" => Self::Lighten,
            "screen" => Self::Screen,
            "dodge" | "color-dodge" => Self::ColorDodge,
            "add" | "plus" | "linear_dodge" => Self::LinearDodge,
            "lighter color" => Self::LighterColor,
            "overlay" => Self::Overlay,
            "soft_light" | "soft_light_svg" | "soft-light" => Self::SoftLight,
            "hard_light" | "hard-light" => Self::HardLight,
            "vivid_light" => Self::VividLight,
            "linear light" | "linear_light" => Self::LinearLight,
            "pin_light" => Self::PinLight,
            "hard mix" | "hard_mix_photoshop" => Self::HardMix,
            "diff" | "difference" => Self::Difference,
            "exclusion" => Self::Exclusion,
            "subtract" => Self::Subtract,
            "divide" => Self::Divide,
            "hue" => Self::Hue,
            "saturation" => Self::Saturation,
            "color" => Self::Color,
            "luminize" | "luminosity" => Self::Luminosity,
            "pass through" => Self::PassThrough,
            "erase" | "dst-out" => Self::Other("擦除"),
            "behind" | "dst-over" => Self::Other("背后"),
            "destination-in" | "dst-in" => Self::Other("目标内"),
            "destination-atop" | "dst-atop" => Self::Other("目标顶"),
            "src-atop" => Self::Other("源顶"),
            _ => Self::Other("其他"),
        }
    }

    /// GIMP 的编号。0 到 22 是 2.8 以前的老算法。
    pub fn from_xcf(code: u32) -> Self {
        match code {
            0 | 28 => Self::Normal,
            1 => Self::Dissolve,
            3 | 30 => Self::Multiply,
            4 | 31 => Self::Screen,
            5 | 23 => Self::Overlay,
            6 | 32 => Self::Difference,
            7 | 33 => Self::LinearDodge,
            8 | 34 => Self::Subtract,
            9 | 35 => Self::Darken,
            10 | 36 => Self::Lighten,
            11 | 37 => Self::Hue,
            12 | 38 => Self::Saturation,
            13 | 39 => Self::Color,
            14 | 40 => Self::Luminosity,
            15 | 41 => Self::Divide,
            16 | 42 => Self::ColorDodge,
            17 | 43 => Self::ColorBurn,
            18 | 44 => Self::HardLight,
            19 | 45 => Self::SoftLight,
            20 | 46 => Self::Other("颗粒抽出"),
            21 | 47 => Self::Other("颗粒合并"),
            48 => Self::VividLight,
            49 => Self::PinLight,
            50 => Self::LinearLight,
            51 => Self::HardMix,
            52 => Self::Exclusion,
            53 => Self::LinearBurn,
            54 => Self::DarkerColor,
            55 => Self::LighterColor,
            56 => Self::Other("亮度"),
            22 | 57 => Self::Other("颜色擦除"),
            58 => Self::Other("擦除"),
            59 => Self::Other("合并"),
            60 => Self::Other("分离"),
            2 | 29 => Self::Other("背后"),
            24..=27 => Self::Other("LCh 分量"),
            61 => Self::PassThrough,
            62 => Self::Other("替换"),
            _ => Self::Normal,
        }
    }

    /// Clip Studio Paint 的编号。
    pub fn from_clip(code: i64) -> Self {
        match code {
            1 => Self::Darken,
            2 => Self::Multiply,
            3 => Self::ColorBurn,
            4 => Self::LinearBurn,
            5 => Self::Subtract,
            6 => Self::DarkerColor,
            7 => Self::Lighten,
            8 => Self::Screen,
            9 => Self::ColorDodge,
            10 => Self::Other("发光颜色减淡"),
            11 => Self::LinearDodge,
            12 => Self::Other("发光添加"),
            13 => Self::LighterColor,
            14 => Self::Overlay,
            15 => Self::SoftLight,
            16 => Self::HardLight,
            17 => Self::VividLight,
            18 => Self::LinearLight,
            19 => Self::PinLight,
            20 => Self::HardMix,
            21 => Self::Difference,
            22 => Self::Exclusion,
            23 => Self::Hue,
            24 => Self::Saturation,
            25 => Self::Color,
            26 => Self::Luminosity,
            30 => Self::PassThrough,
            36 => Self::Divide,
            _ => Self::Normal,
        }
    }

    /// 上面的颜色 `top` 和下面的 `below` 混出来的颜色，都是 0 到 1，还没算透明度。
    pub fn mix(self, below: [f32; 3], top: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Hue => {
                with_luminosity(with_saturation(top, saturation(below)), luminosity(below))
            }
            Self::Saturation => {
                with_luminosity(with_saturation(below, saturation(top)), luminosity(below))
            }
            Self::Color => with_luminosity(top, luminosity(below)),
            Self::Luminosity => with_luminosity(below, luminosity(top)),
            Self::DarkerColor if luminosity(top) > luminosity(below) => below,
            Self::LighterColor if luminosity(top) < luminosity(below) => below,
            _ => std::array::from_fn(|at| self.one(below[at], top[at])),
        }
    }

    /// 红绿蓝分开算的那些。
    fn one(self, below: f32, top: f32) -> f32 {
        let value = match self {
            Self::Darken => below.min(top),
            Self::Multiply => below * top,
            Self::ColorBurn => color_burn(below, top),
            Self::LinearBurn => below + top - 1.0,
            Self::Lighten => below.max(top),
            Self::Screen => below + top - below * top,
            Self::ColorDodge => color_dodge(below, top),
            Self::LinearDodge => below + top,
            Self::Overlay => hard_light(top, below),
            Self::SoftLight => soft_light(below, top),
            Self::HardLight => hard_light(below, top),
            Self::VividLight if top <= 0.5 => color_burn(below, top * 2.0),
            Self::VividLight => color_dodge(below, top * 2.0 - 1.0),
            Self::LinearLight => below + top * 2.0 - 1.0,
            Self::PinLight if top <= 0.5 => below.min(top * 2.0),
            Self::PinLight => below.max(top * 2.0 - 1.0),
            Self::HardMix => f32::from(u8::from(below + top >= 1.0)),
            Self::Difference => (below - top).abs(),
            Self::Exclusion => below + top - 2.0 * below * top,
            Self::Subtract => below - top,
            Self::Divide if top <= 0.0 => f32::from(u8::from(below > 0.0)),
            Self::Divide => below / top,
            _ => top,
        };
        value.clamp(0.0, 1.0)
    }
}

fn color_burn(below: f32, top: f32) -> f32 {
    if below >= 1.0 {
        1.0
    } else if top <= 0.0 {
        0.0
    } else {
        (1.0 - (1.0 - below) / top).max(0.0)
    }
}

fn color_dodge(below: f32, top: f32) -> f32 {
    if below <= 0.0 {
        0.0
    } else if top >= 1.0 {
        1.0
    } else {
        (below / (1.0 - top)).min(1.0)
    }
}

fn hard_light(below: f32, top: f32) -> f32 {
    if top <= 0.5 {
        2.0 * below * top
    } else {
        1.0 - 2.0 * (1.0 - below) * (1.0 - top)
    }
}

fn soft_light(below: f32, top: f32) -> f32 {
    if top <= 0.5 {
        return below - (1.0 - 2.0 * top) * below * (1.0 - below);
    }
    let curve = if below <= 0.25 {
        ((16.0 * below - 12.0) * below + 4.0) * below
    } else {
        below.sqrt()
    };
    below + (2.0 * top - 1.0) * (curve - below)
}

fn luminosity(color: [f32; 3]) -> f32 {
    0.3 * color[0] + 0.59 * color[1] + 0.11 * color[2]
}

fn saturation(color: [f32; 3]) -> f32 {
    let (low, high) = ends(color);
    high - low
}

fn ends(color: [f32; 3]) -> (f32, f32) {
    let low = color[0].min(color[1]).min(color[2]);
    (low, color[0].max(color[1]).max(color[2]))
}

/// 换掉亮度，超出范围的往灰里收。
fn with_luminosity(color: [f32; 3], wanted: f32) -> [f32; 3] {
    let move_by = wanted - luminosity(color);
    let color = color.map(|value| value + move_by);
    let light = luminosity(color);
    let (low, high) = ends(color);
    if low < 0.0 {
        color.map(|value| (light + (value - light) * light / (light - low)).clamp(0.0, 1.0))
    } else if high > 1.0 {
        let room = (1.0 - light) / (high - light);
        color.map(|value| (light + (value - light) * room).clamp(0.0, 1.0))
    } else {
        color
    }
}

/// 换掉饱和度：最小的变 0，最大的变成要的值，中间的照比例。
fn with_saturation(color: [f32; 3], wanted: f32) -> [f32; 3] {
    let (low, high) = ends(color);
    if high <= low {
        return [0.0; 3];
    }
    color.map(|value| (value - low) * wanted / (high - low))
}
