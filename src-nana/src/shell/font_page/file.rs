//! 打开好的一个字体文件：登记给界面排字用，关掉时自动撤掉；还有每一款收了哪些字、大字下面两条线画在哪。

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use nana_ui::HostFontScope;
use nana_ui_core::{FontVariationSetting, LayoutStyle};

use crate::backend::services::mutsuki_host::{FontFace, FontFile, GlyphSet};
use crate::theme_map::face_weight;

/// 字重那根轴。
const WEIGHT_AXIS: &str = "wght";
/// 汉字的字身框从基线上 0.88 到基线下 0.12，正中间在这。
const IDEOGRAPHIC_MIDDLE: f32 = 0.38;

/// 登记好的字体文件。
#[derive(Clone, Debug)]
pub struct LoadedFont(Arc<Loaded>);

#[derive(Debug)]
struct Loaded {
    /// 丢掉时字体跟着撤掉。
    _scope: HostFontScope,
    faces: Vec<LoadedFace>,
    /// 占多少内存。
    bytes: usize,
}

/// 文件里的一款。
#[derive(Debug)]
pub(super) struct LoadedFace {
    pub about: FontFace,
    /// 排字时用的族名。
    family: Arc<str>,
    /// 收了的码位，从小到大不重叠。
    covered: Vec<(u32, u32)>,
    pub guides: Guides,
    /// 按族名找这一款时还要报的字宽，单独登记的不用。
    width: Option<f32>,
}

/// 大字下面的两条线，都是离基线多少个字号；`middle` 是一行字正中间在基线上面多高。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Guides {
    /// 大写字母的顶。
    pub cap: f32,
    pub middle: f32,
}

impl Default for Guides {
    fn default() -> Self {
        Self {
            cap: 0.72,
            middle: 0.34,
        }
    }
}

/// 用哪一款、哪一档字重排字。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct Cut {
    family: Arc<str>,
    weight: f32,
    italic: bool,
    /// 字重由可变字体的轴定。
    varies: bool,
    /// 集合里同一族同一档字重可能又有普通的又有窄的，要说清要哪一个。
    width: Option<f32>,
}

impl Cut {
    pub(in crate::shell) fn apply(&self, layout: &mut LayoutStyle) {
        layout.text_ext.font_family = Some(self.family.to_string());
        face_weight(layout, self.weight.round().clamp(1.0, 1000.0) as u16);
        layout.font_italic = Some(self.italic);
        let weight = self.varies.then_some((*b"wght", self.weight));
        let width = self.width.map(|width| (*b"wdth", width));
        let settings = weight.into_iter().chain(width);
        let settings = settings
            .map(|(tag, value)| FontVariationSetting { tag, value })
            .collect::<Vec<_>>();
        layout.text_ext.font_variation_settings = (!settings.is_empty()).then_some(settings);
    }
}

impl LoadedFont {
    /// 登记一个文件里的字体。单款文件起一个不会重的名字（集合文件只能整份登记），同一款字装在系统里也不会用错。
    pub(crate) fn register(file: FontFile) -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let bytes = file.bytes.len();
        let guides = guides(&file.bytes).unwrap_or_default();
        let mut scope = HostFontScope::new();
        let own = (file.faces.len() == 1 && !file.bytes.starts_with(b"ttcf")).then(|| {
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            Arc::<str>::from(format!("momobako-font-{number}"))
        });
        let added = match &own {
            Some(family) => scope.add_face(family, &*file.bytes, None, None, None),
            None => scope.add_bytes(&*file.bytes),
        };
        if let Err(error) = added {
            eprintln!("Nana 登记字体失败：{error}");
            return Err(format!("界面用不了这款字：{error}"));
        }
        let faces = file.faces.into_iter().map(|about| {
            let mut face = LoadedFace {
                family: own
                    .clone()
                    .unwrap_or_else(|| Arc::from(about.family.as_str())),
                covered: covered(&about.sets),
                guides,
                width: (own.is_none() && about.width > 0.0).then_some(about.width),
                about,
            };
            // 排版引擎把中日韩字体摆在字身框的正中间，不看 `hhea`。
            if ['一', 'あ', '가'].into_iter().any(|one| face.covers(one)) {
                face.guides.middle = IDEOGRAPHIC_MIDDLE;
            }
            face
        });
        Ok(Self(Arc::new(Loaded {
            faces: faces.collect(),
            _scope: scope,
            bytes,
        })))
    }

    /// 写一两个字的样张：有「永」写「永」，没有时写「Ag」。
    pub(in crate::shell) fn sample(&self) -> Option<(String, Cut)> {
        let face = self.faces().first()?;
        let words = if face.covers('永') { "永" } else { "Ag" };
        Some((words.to_string(), face.cut(face.usual())))
    }

    pub(super) fn faces(&self) -> &[LoadedFace] {
        &self.0.faces
    }

    pub(super) fn bytes(&self) -> usize {
        self.0.bytes
    }
}

impl LoadedFace {
    /// 这一款有没有收这个字。
    pub(super) fn covers(&self, one: char) -> bool {
        let code = one as u32;
        let after = self.covered.partition_point(|(first, _)| *first <= code);
        after > 0 && self.covered[after - 1].1 >= code
    }

    /// 这段字里除了空白，这一款没有的，不重复。
    pub(super) fn lacks(&self, words: &str) -> Vec<char> {
        let mut lacks = Vec::new();
        for one in words.chars().filter(|one| !one.is_whitespace()) {
            if !self.covers(one) && !lacks.contains(&one) {
                lacks.push(one);
            }
        }
        lacks
    }

    /// 字重能从多少调到多少，不能调时没有。
    pub(super) fn weights(&self) -> Option<(f32, f32)> {
        let axis = self
            .about
            .axes
            .iter()
            .find(|axis| axis.tag == WEIGHT_AXIS)?;
        (axis.max > axis.min).then_some((axis.min, axis.max))
    }

    /// 没选过字重时用的那一档：可变字体用最接近常规的命名字重，别的就是它自己的。
    pub(super) fn usual(&self) -> f32 {
        let instances = self.about.instances.iter().map(|one| f32::from(one.weight));
        let own = f32::from(self.about.weight);
        match self.weights() {
            Some((least, most)) => instances
                .min_by(|a, b| (a - 400.0).abs().total_cmp(&(b - 400.0).abs()))
                .unwrap_or(own)
                .clamp(least, most),
            None => own,
        }
    }

    pub(super) fn cut(&self, weight: f32) -> Cut {
        Cut {
            family: self.family.clone(),
            weight,
            italic: self.about.italic,
            varies: self.weights().is_some(),
            width: self.width,
        }
    }
}

/// 各个区块收的码位并成一份。
fn covered(sets: &[GlyphSet]) -> Vec<(u32, u32)> {
    let blocks = sets.iter().flat_map(|set| &set.blocks);
    let mut ranges = blocks
        .flat_map(|block| block.ranges.iter().copied())
        .filter(|(first, last)| first <= last)
        .collect::<Vec<_>>();
    ranges.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
    for (first, last) in ranges {
        match merged.last_mut() {
            Some(open) if first <= open.1.saturating_add(1) => open.1 = open.1.max(last),
            _ => merged.push((first, last)),
        }
    }
    merged
}

/// 从字体的 `head`、`hhea` 和 `OS/2` 表读出大写字母多高、一行的正中间在哪。集合只看第一款，读不出来时没有。
fn guides(bytes: &[u8]) -> Option<Guides> {
    let short = |at: usize| Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
    let long = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let signed = |at: usize| Some(f32::from(short(at)? as i16));
    let start = if bytes.get(..4)? == b"ttcf" {
        long(12)? as usize
    } else {
        0
    };
    let table = |tag: &[u8; 4]| {
        (0..usize::from(short(start + 4)?)).find_map(|index| {
            let record = start + 12 + index * 16;
            (bytes.get(record..record + 4)? == tag).then_some(long(record + 8)? as usize)
        })
    };
    let em = f32::from(short(table(b"head")? + 18)?);
    let line = table(b"hhea")?;
    let (above, below) = (signed(line + 4)?, signed(line + 6)?);
    if em < 16.0 {
        return None;
    }
    // `OS/2` 第二版才有大写字母的高。
    let cap = table(b"OS/2")
        .filter(|at| short(*at).is_some_and(|version| version >= 2))
        .and_then(|at| signed(at + 88))
        .map(|cap| cap / em)
        .filter(|cap| (0.3..1.2).contains(cap));
    let middle = (above + below) / 2.0 / em;
    Some(Guides {
        cap: cap.unwrap_or(Guides::default().cap),
        middle: if (-1.0..1.5).contains(&middle) {
            middle
        } else {
            Guides::default().middle
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::services::mutsuki_host::GlyphBlock;

    /// 区块并起来，头尾都算；空白不算缺字。
    #[test]
    fn coverage_joins_the_blocks() {
        let block = |ranges: &[(u32, u32)]| GlyphBlock {
            title: String::new(),
            ranges: ranges.to_vec(),
        };
        let sets = [
            GlyphSet {
                title: "拉丁".into(),
                blocks: vec![block(&[(0x61, 0x7a), (0x41, 0x5a)]), block(&[(0x5b, 0x5f)])],
            },
            GlyphSet::default(),
        ];
        let covered = covered(&sets);
        assert_eq!(covered, [(0x41, 0x5f), (0x61, 0x7a)]);
        let face = LoadedFace {
            about: FontFace::default(),
            family: Arc::from("甲"),
            covered,
            guides: Guides::default(),
            width: Some(75.0),
        };
        // 集合里的窄体按字宽找，不能调字重时也要报。
        let mut layout = LayoutStyle::default();
        face.cut(400.0).apply(&mut layout);
        let settings = layout.text_ext.font_variation_settings.as_deref();
        let settings = settings.expect("width");
        assert_eq!((settings.len(), &settings[0].tag), (1, b"wdth"));
        assert_eq!(settings[0].value, 75.0);
        assert!(face.covers('A') && face.covers('_') && face.covers('z'));
        assert!(!face.covers('`') && !face.covers('{') && !face.covers('0'));
        assert_eq!(face.lacks("Az 灯塔 灯"), ['灯', '塔']);
    }

    /// 界面自带的字体读得出两条线，坏字节不会越界。
    #[test]
    fn guides_come_from_the_tables() {
        let [font] = nana_ui_core::fonts::ui_font_sources();
        let found = guides(font).expect("读得出");
        assert!((0.7..0.76).contains(&found.cap), "{found:?}");
        assert!((0.2..0.6).contains(&found.middle), "{found:?}");
        assert_eq!(guides(&font[..200]), None);
        assert_eq!(guides(b"ttcf"), None);
    }
}
