//! 把收拾好的模型写成一个自足的 GLB。
//!
//! 只有一个节点，每批三角形一个图元；顶点、法线和贴图坐标一样长，双面的正反各写一份。宿主直接照着上传，
//! 不再检查。

use std::path::Path;

use serde_json::{json, Value};

use crate::math::{scaled, Bounds, V3};
use crate::model::{Model, Part};

/// 写出的文件不能超过这么大，和宿主的上限一样。
const MAX_BYTES: usize = 256 * 1024 * 1024;
/// 贴图以外留给 JSON 的。
const JSON_ROOM: usize = 4 * 1024 * 1024;
/// 宿主把贴图解开以后总共最多占这么多，几批三角形用同一张要各算一份。
const MAX_OPEN_PICTURES: u64 = 256 * 1024 * 1024;
/// 最多写这么多批，一批在宿主里是一次绘制。
const MAX_PARTS: usize = 4096;
const FLOAT: u32 = 5126;
const WHOLE: u32 = 5125;

/// 边写边记的二进制段和它的目录。
#[derive(Default)]
struct Binary {
    bytes: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Binary {
    /// 收下从 `start` 写到现在的一段，补齐到四字节。
    fn view(&mut self, start: usize) -> usize {
        let length = self.bytes.len() - start;
        self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
        self.views
            .push(json!({ "buffer": 0, "byteOffset": start, "byteLength": length }));
        self.views.len() - 1
    }

    fn accessor(&mut self, start: usize, count: usize, kind: u32, shape: &str) -> usize {
        let view = self.view(start);
        self.accessors.push(json!({
            "bufferView": view, "componentType": kind, "count": count, "type": shape,
        }));
        self.accessors.len() - 1
    }

    fn floats<'a>(&mut self, values: impl Iterator<Item = &'a [f32]>, shape: &str) -> usize {
        let start = self.bytes.len();
        let mut count = 0;
        for value in values {
            count += 1;
            for number in value {
                self.bytes.extend_from_slice(&number.to_le_bytes());
            }
        }
        self.accessor(start, count, FLOAT, shape)
    }

    fn part(&mut self, part: &Part, both: bool) -> Value {
        let copies = 1 + usize::from(both);
        let twice = |values: &[V3]| {
            values
                .iter()
                .cycle()
                .take(values.len() * copies)
                .copied()
                .collect::<Vec<_>>()
        };
        let positions = twice(&part.positions);
        let mut normals = twice(&part.normals);
        for normal in normals.iter_mut().skip(part.normals.len()) {
            *normal = scaled(*normal, -1.0);
        }
        let mut bounds = Bounds::EMPTY;
        part.positions
            .iter()
            .for_each(|position| bounds.put(*position));
        let position = self.floats(positions.iter().map(|value| &value[..]), "VEC3");
        self.accessors[position]["min"] = json!(bounds.low);
        self.accessors[position]["max"] = json!(bounds.high);
        let normal = self.floats(normals.iter().map(|value| &value[..]), "VEC3");
        let uvs = part.uvs.iter().cycle().take(part.uvs.len() * copies);
        let uv = self.floats(uvs.map(|value| &value[..]), "VEC2");
        let start = self.bytes.len();
        for index in &part.indices {
            self.bytes.extend_from_slice(&index.to_le_bytes());
        }
        if both {
            let shift = part.positions.len() as u32;
            for triangle in part.indices.chunks_exact(3) {
                for index in [triangle[0], triangle[2], triangle[1]] {
                    self.bytes.extend_from_slice(&(index + shift).to_le_bytes());
                }
            }
        }
        let indices = self.accessor(start, part.indices.len() * copies, WHOLE, "SCALAR");
        json!({
            "attributes": { "POSITION": position, "NORMAL": normal, "TEXCOORD_0": uv },
            "indices": indices, "material": part.material, "mode": 4,
        })
    }
}

/// 贴图的长边要除以几，解开以后才放得下；和放不放得下调色板。调色板不能缩，光是它就太多时不要，
/// 免得别的贴图被缩没了还是放不下。
fn shrink(model: &Model) -> (u32, bool) {
    let used = model.parts.iter();
    let used = used.filter_map(|part| model.materials[part.material].picture);
    let (palettes, pictures) = used
        .map(|at| &model.pictures[at])
        .partition::<Vec<_>, _>(|picture| picture.is_palette());
    let open = |pictures: &[&crate::picture::Picture], by: u32| {
        let bytes = pictures.iter().map(|picture| {
            let (width, height) = picture.image.dimensions();
            u64::from((width / by).max(1)) * u64::from((height / by).max(1)) * 4
        });
        bytes.sum::<u64>()
    };
    let colored = open(&palettes, 1);
    let fits = colored <= MAX_OPEN_PICTURES / 2;
    let room = MAX_OPEN_PICTURES - if fits { colored } else { 0 };
    let mut by = 1;
    while by < 4096 && open(&pictures, by) > room {
        by *= 2;
    }
    (by, fits)
}

/// 写到宿主给的位置。
pub fn write(model: &Model, path: &Path) -> Result<(), String> {
    if model.parts.len() > MAX_PARTS {
        return Err("材质的种类太多，画不出来".into());
    }
    let (shrink, palettes_fit) = shrink(model);
    let mut binary = Binary::default();
    let mut primitives = Vec::new();
    for part in &model.parts {
        let both = model.materials[part.material].double_sided;
        primitives.push(binary.part(part, both));
        if binary.bytes.len() + JSON_ROOM > MAX_BYTES {
            return Err("模型太大，写不成预览".into());
        }
    }
    let (mut images, mut textures) = (Vec::new(), Vec::new());
    let mut places = Vec::new();
    for picture in &model.pictures {
        // 写不出来的和放不下的不要，用它的材质只剩颜色。
        let room = (MAX_BYTES - JSON_ROOM).saturating_sub(binary.bytes.len());
        let encoded = picture.encoded(shrink).and_then(|(kind, bytes)| {
            if picture.is_palette() && !palettes_fit {
                return Err("用顶点色的材质太多，解开以后放不下".into());
            }
            if bytes.len() > room {
                return Err("放进去预览就太大了".into());
            }
            Ok((kind, bytes))
        });
        let (kind, bytes) = match encoded {
            Ok(encoded) => encoded,
            Err(error) => {
                eprintln!("model texture left out: {error}");
                places.push(None);
                continue;
            }
        };
        let start = binary.bytes.len();
        binary.bytes.extend_from_slice(&bytes);
        let view = binary.view(start);
        textures.push(json!({ "source": images.len() }));
        images.push(json!({ "bufferView": view, "mimeType": kind }));
        places.push(Some(textures.len() - 1));
    }
    let material = |material: &crate::model::Material| {
        let mut surface = json!({
            "baseColorFactor": material.color, "metallicFactor": 0.0, "roughnessFactor": 0.8,
        });
        let texture = material
            .picture
            .and_then(|at| places.get(at).copied().flatten());
        if let Some(texture) = texture {
            surface["baseColorTexture"] = json!({ "index": texture });
        }
        let mode = if material.see_through {
            "BLEND"
        } else {
            "OPAQUE"
        };
        json!({ "pbrMetallicRoughness": surface, "alphaMode": mode })
    };
    let mut document = json!({
        "asset": { "version": "2.0", "generator": "MomoBako" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0 }],
        "meshes": [{ "primitives": primitives }],
        "materials": model.materials.iter().map(material).collect::<Vec<_>>(),
        "buffers": [{ "byteLength": binary.bytes.len() }],
        "bufferViews": binary.views,
        "accessors": binary.accessors,
    });
    // 规范不许写空的数组。
    if !images.is_empty() {
        document["images"] = json!(images);
        document["textures"] = json!(textures);
    }
    let mut text = document.to_string().into_bytes();
    text.resize(text.len().next_multiple_of(4), b' ');
    let total = 12 + 8 + text.len() + 8 + binary.bytes.len();
    if total > MAX_BYTES {
        return Err("模型太大，写不成预览".into());
    }
    let mut out = Vec::with_capacity(28 + text.len());
    out.extend_from_slice(b"glTF");
    for number in [2, total as u32, text.len() as u32] {
        out.extend_from_slice(&number.to_le_bytes());
    }
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&text);
    out.extend_from_slice(&(binary.bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    let save = || {
        use std::io::Write;
        let mut file = std::fs::File::create(path)?;
        file.write_all(&out)?;
        file.write_all(&binary.bytes)
    };
    save().map_err(|error| format!("写不出来（{error}）"))
}
