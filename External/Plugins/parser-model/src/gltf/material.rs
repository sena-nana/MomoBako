//! glTF 的材质：只取基础色和它的贴图、透明方式和双面。

use std::borrow::Cow;
use std::collections::HashMap;
use std::time::Instant;

use image::ImageFormat;
use serde_json::Value;

use super::accessor::Buffers;
use super::{index, list, numbers, Document};
use crate::files::MAX_PICTURE_BYTES;
use crate::math::V2;
use crate::model::{Material, Model};
use crate::picture::{self, Alpha, Job};

/// 一种材质画起来要用的：放在模型的第几种，贴图坐标用哪一套、怎么变。
#[derive(Clone, Copy, Debug, Default)]
pub struct Look {
    pub material: usize,
    pub set: usize,
    pub shift: Option<Shift>,
}

/// KHR_texture_transform：先缩放，再绕原点转，最后平移。
#[derive(Clone, Copy, Debug)]
pub struct Shift {
    offset: [f64; 2],
    turn: f64,
    scale: [f64; 2],
}

impl Shift {
    pub fn apply(&self, uv: V2) -> V2 {
        let (sin, cos) = self.turn.sin_cos();
        let u = f64::from(uv[0]) * self.scale[0];
        let v = f64::from(uv[1]) * self.scale[1];
        [
            (cos * u + sin * v + self.offset[0]) as f32,
            (cos * v - sin * u + self.offset[1]) as f32,
        ]
    }
}

/// 读全部材质，最后多放一种默认的给没写材质的图元。`edge` 为空时不读贴图。
pub fn read(
    document: &Document,
    buffers: &Buffers,
    model: &mut Model,
    edge: Option<u32>,
    deadline: Instant,
) -> Vec<Look> {
    let json = &document.json;
    let mut looks = Vec::new();
    let mut wanted = Vec::new();
    let mut known = HashMap::new();
    for (at, source) in list(json, "materials").iter().enumerate() {
        let gloss = &source["extensions"]["KHR_materials_pbrSpecularGlossiness"];
        let plain = &source["pbrMetallicRoughness"];
        let (color, texture) = if plain.is_null() && !gloss.is_null() {
            (&gloss["diffuseFactor"], &gloss["diffuseTexture"])
        } else {
            (&plain["baseColorFactor"], &plain["baseColorTexture"])
        };
        let mut color = numbers::<4>(color)
            .unwrap_or([1.0; 4])
            .map(|value| value.clamp(0.0, 1.0) as f32);
        let alpha = match source["alphaMode"].as_str() {
            Some("MASK") => {
                let cutoff = source["alphaCutoff"].as_f64().unwrap_or(0.5) as f32;
                Alpha::Cut((cutoff / color[3].max(0.001) * 255.0).clamp(1.0, 255.0) as u8)
            }
            Some("BLEND") => Alpha::Blended,
            _ => Alpha::Ignored,
        };
        if alpha != Alpha::Blended {
            color[3] = 1.0;
        }
        let image = image_of(json, texture).filter(|_| edge.is_some());
        let picture = image.map(|image| {
            *known.entry((image, alpha)).or_insert_with(|| {
                wanted.push((image, alpha));
                wanted.len() - 1
            })
        });
        let shift = &texture["extensions"]["KHR_texture_transform"];
        looks.push(Look {
            material: at,
            set: index(shift, "texCoord")
                .or(index(texture, "texCoord"))
                .unwrap_or(0),
            shift: shift.is_object().then(|| Shift {
                offset: numbers(&shift["offset"]).unwrap_or([0.0; 2]),
                turn: shift["rotation"].as_f64().unwrap_or(0.0),
                scale: numbers(&shift["scale"]).unwrap_or([1.0; 2]),
            }),
        });
        model.materials.push(Material {
            color,
            picture,
            double_sided: source["doubleSided"].as_bool() == Some(true),
            see_through: alpha != Alpha::Ignored,
        });
    }
    looks.push(Look {
        material: model.materials.len(),
        ..Look::default()
    });
    model.materials.push(Material::default());
    if let Some(edge) = edge {
        let jobs = wanted
            .iter()
            .map(|(image, alpha)| job(document, buffers, *image, *alpha))
            .collect::<Vec<_>>();
        model.keep_pictures(picture::load(&jobs, edge, deadline));
    }
    looks
}

/// 贴图指着第几张图片。普通的优先，其次 WebP；只有 KTX2 的解不开，之后退回材质的颜色。
fn image_of(json: &Value, texture: &Value) -> Option<usize> {
    let texture = list(json, "textures").get(index(texture, "index")?)?;
    let other = |name: &str| index(&texture["extensions"][name], "source");
    index(texture, "source")
        .or_else(|| other("EXT_texture_webp"))
        .or_else(|| other("KHR_texture_basisu"))
        .filter(|at| *at < list(json, "images").len())
}

/// 一张图片怎么取：在缓冲区里、写在网址里，或是旁边的文件。
fn job<'a>(document: &'a Document, buffers: &'a Buffers, image: usize, alpha: Alpha) -> Job<'a> {
    let image = &list(&document.json, "images")[image];
    let uri = image["uri"].as_str();
    Job {
        bytes: Box::new(move || match (uri, index(image, "bufferView")) {
            (Some(uri), _) => document.linked(uri, MAX_PICTURE_BYTES).map(Cow::Owned),
            (None, Some(view)) => Ok(Cow::Borrowed(buffers.view(view)?.0)),
            _ => Err("没有写图片在哪里".into()),
        }),
        hint: uri.and_then(|uri| ImageFormat::from_path(uri).ok()),
        alpha,
    }
}
