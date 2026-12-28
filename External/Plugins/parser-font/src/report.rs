//! 打开字体时交回宿主的内容：每一款叫什么、有哪些轴和字重、收了哪些字。

use serde::Serialize;
use ttf_parser::{name_id, Face, Tag};

use crate::{
    blocks::{self, SetReport},
    charset::{u16_at, u32_at, Charset},
    names, sample,
    source::FontFile,
};

const MAX_AXES: usize = 32;
const MAX_INSTANCES: usize = 256;
/// 一个文件里各款收字的段数合起来最多这么多。最大的中日韩字体一款也就一万段上下。
const MAX_RANGES: usize = 200_000;

const WEIGHT: Tag = Tag::from_bytes(b"wght");

#[derive(Debug, Serialize)]
pub struct Report {
    pub faces: Vec<FaceReport>,
}

#[derive(Debug, Serialize)]
pub struct FaceReport {
    pub family: String,
    pub style: String,
    pub weight: u16,
    /// 字宽是普通的百分之几。
    pub width: f32,
    pub italic: bool,
    pub glyphs: u32,
    pub axes: Vec<Axis>,
    pub instances: Vec<Instance>,
    pub sample: String,
    pub sets: Vec<SetReport>,
}

#[derive(Debug, Serialize)]
pub struct Axis {
    pub tag: String,
    pub name: String,
    pub min: f32,
    pub default: f32,
    pub max: f32,
}

#[derive(Debug, Serialize)]
pub struct Instance {
    pub name: String,
    pub weight: u16,
}

/// 逐款读。集合里坏了的和宿主字体库不收的跳过，其余的照样能看；一款都没有才算打不开。
pub fn read(file: &FontFile) -> Result<Report, String> {
    let mut faces = Vec::new();
    let mut problem = None;
    let mut ranges = MAX_RANGES;
    for index in 0..file.faces() {
        let report = file.face(index).and_then(|face| {
            let family = names::host_family(&face).ok_or("字体里没有写名字，打不开")?;
            Ok(face_report(&face, family, &mut ranges))
        });
        match report {
            Ok(report) => faces.push(report),
            Err(error) => {
                eprintln!("font face {index} skipped: {error}");
                problem = problem.or(Some(error));
            }
        }
    }
    match problem {
        Some(error) if faces.is_empty() => Err(error),
        _ => Ok(Report { faces }),
    }
}

/// `OS/2` 里的字宽档位换成百分比，按 OpenType 规范里的对照。
fn width(face: &Face) -> f32 {
    [50.0, 62.5, 75.0, 87.5, 100.0, 112.5, 125.0, 150.0, 200.0]
        [usize::from(face.width().to_number().clamp(1, 9)) - 1]
}

fn face_report(face: &Face, family: String, ranges: &mut usize) -> FaceReport {
    let charset = Charset::read(face);
    FaceReport {
        family,
        style: names::style(face).unwrap_or_default(),
        weight: face.weight().to_number().clamp(1, 1000),
        width: width(face),
        italic: slanted(face),
        glyphs: charset.len(),
        axes: axes(face),
        instances: instances(face),
        sample: sample::pick(face, &charset).text,
        sets: blocks::group(&charset, ranges),
    }
}

/// 是不是斜的，和宿主字体库的认法一样：标记、倾斜角，都没有时看 PostScript 名的结尾。
fn slanted(face: &Face) -> bool {
    let named = || {
        let name = names::text(face, name_id::POST_SCRIPT_NAME)?;
        let (_, style) = name.rsplit_once('-')?;
        Some(style.ends_with("Italic") || style.ends_with("Oblique"))
    };
    face.is_italic() || face.is_oblique() || named().unwrap_or_default()
}

fn axes(face: &Face) -> Vec<Axis> {
    let axes = face.variation_axes().into_iter().take(MAX_AXES);
    axes.map(|axis| {
        let tag = axis.tag.to_string();
        // 登记过的几种轴有固定的叫法，自定义的轴用字体里写的名字。
        let name = match tag.as_str() {
            "wght" => "字重".into(),
            "wdth" => "字宽".into(),
            "ital" => "斜体".into(),
            "slnt" => "倾斜".into(),
            "opsz" => "视觉字号".into(),
            _ => names::text(face, axis.name_id).unwrap_or_else(|| tag.clone()),
        };
        Axis {
            tag,
            name,
            min: axis.min_value,
            default: axis.def_value,
            max: axis.max_value,
        }
    })
    .collect()
}

/// 可变字体里起了名字的字重。只要别的轴都在默认位置的，一个字重一个名字；ttf-parser 不读这部分，从 `fvar` 表自己读。
fn instances(face: &Face) -> Vec<Instance> {
    let axes = face.variation_axes();
    let weight = axes.into_iter().position(|axis| axis.tag == WEIGHT);
    let Some((weight, table)) = weight.zip(face.raw_face().table(Tag::from_bytes(b"fvar"))) else {
        return Vec::new();
    };
    let [Some(start), Some(count), Some(size)] = [4, 12, 14].map(|at| u16_at(table, at)) else {
        return Vec::new();
    };
    let start = usize::from(start) + usize::from(axes.len()) * 20;
    let records = table.get(start..).unwrap_or_default();
    let mut instances = Vec::<Instance>::new();
    let records = records.chunks_exact(usize::from(size).max(4));
    for record in records.take(usize::from(count).min(MAX_INSTANCES)) {
        // 坐标是 16.16 的定点数。
        let coordinate = |index: usize| {
            let raw = u32_at(record, 4 + index * 4)?;
            Some(raw as i32 as f32 / 65536.0)
        };
        let elsewhere = axes.into_iter().enumerate().any(|(index, axis)| {
            index != weight && coordinate(index).is_none_or(|at| (at - axis.def_value).abs() > 0.01)
        });
        let Some(at) = coordinate(weight).filter(|_| !elsewhere) else {
            continue;
        };
        let at = at.round().clamp(1.0, 1000.0) as u16;
        if instances.iter().any(|known| known.weight == at) {
            continue;
        }
        let name = u16_at(record, 0).and_then(|id| names::text(face, id));
        instances.push(Instance {
            name: name.unwrap_or_else(|| at.to_string()),
            weight: at,
        });
    }
    instances.sort_by_key(|instance| instance.weight);
    instances
}
