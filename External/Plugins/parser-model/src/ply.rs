//! PLY，文字和大小端二进制。每个元素有哪些属性由文件头说，按说的逐项读。
//!
//! PLY 不写单位和朝向；现在多半来自扫描、摄影测量和 Blender，都是 Z 朝上，照这个当。

use std::borrow::Cow;
use std::path::Path;
use std::time::Instant;

use image::ImageFormat;

use crate::files::{self, Folder, MAX_BYTES, MAX_PICTURE_BYTES};
use crate::math::{V2, V3};
use crate::model::{
    is_position, triangulate, Facts, Material, Model, Part, Up, Vertex, MAX_TRIANGLES,
    MAX_VERTICES, TOO_BIG,
};
use crate::picture::{self, Alpha, Job};

const MAX_HEADER: usize = 64 * 1024;
/// 一个面最多这么多角。
const MAX_CORNERS: usize = 100_000;
const CUT_SHORT: &str = "文件不完整";

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}

impl Kind {
    fn of(name: &str) -> Option<Self> {
        Some(match name {
            "char" | "int8" => Self::I8,
            "uchar" | "uint8" => Self::U8,
            "short" | "int16" => Self::I16,
            "ushort" | "uint16" => Self::U16,
            "int" | "int32" => Self::I32,
            "uint" | "uint32" => Self::U32,
            "float" | "float32" => Self::F32,
            "double" | "float64" => Self::F64,
            _ => return None,
        })
    }
}

struct Property {
    name: String,
    kind: Kind,
    /// 列表的长度用什么存；不是列表的没有。
    length: Option<Kind>,
}

struct Element {
    name: String,
    count: usize,
    properties: Vec<Property>,
}

#[derive(Clone, Copy, PartialEq)]
enum Encoding {
    Text,
    Little,
    Big,
}

struct Header {
    encoding: Encoding,
    elements: Vec<Element>,
    texture: Option<String>,
    /// 头有多长，后面就是数据。
    length: usize,
}

impl Header {
    fn read(bytes: &[u8]) -> Result<Self, String> {
        let mut encoding = None;
        let mut elements: Vec<Element> = Vec::new();
        let mut texture = None;
        let mut length = 0;
        let head = &bytes[..bytes.len().min(MAX_HEADER)];
        for (at, line) in head.split_inclusive(|byte| *byte == b'\n').enumerate() {
            length += line.len();
            let line = files::decode(line);
            let line = line.trim();
            if at == 0 && line != "ply" {
                break;
            }
            let words = line.split_whitespace().collect::<Vec<_>>();
            match words[..] {
                ["format", name, ..] => {
                    encoding = match name {
                        "ascii" => Some(Encoding::Text),
                        "binary_little_endian" => Some(Encoding::Little),
                        "binary_big_endian" => Some(Encoding::Big),
                        _ => None,
                    }
                }
                ["comment", "TextureFile", ..] => {
                    texture = line
                        .split_once("TextureFile")
                        .map(|(_, name)| name.trim().into());
                }
                ["element", name, count] => elements.push(Element {
                    name: name.into(),
                    count: count.parse().map_err(|_| "文件头里的数量不对")?,
                    properties: Vec::new(),
                }),
                ["property", ref kinds @ .., name] => {
                    let (length, kind) = match kinds {
                        ["list", length, kind] => (Some(*length), *kind),
                        [kind] => (None, *kind),
                        _ => return Err("文件头看不懂".into()),
                    };
                    let known = |name| Kind::of(name).ok_or("文件头里有不认得的数据类型");
                    elements
                        .last_mut()
                        .ok_or("文件头看不懂")?
                        .properties
                        .push(Property {
                            name: name.into(),
                            kind: known(kind)?,
                            length: length.map(known).transpose()?,
                        });
                }
                ["end_header"] => {
                    return Ok(Self {
                        encoding: encoding.ok_or("不认得的 PLY 写法")?,
                        elements,
                        texture,
                        length,
                    });
                }
                _ => {}
            }
        }
        Err("不是能认的 PLY".into())
    }
}

/// 按顺序往下取数，三种写法取出来的都一样。
struct Data<'a> {
    bytes: &'a [u8],
    encoding: Encoding,
}

impl Data<'_> {
    fn next(&mut self, kind: Kind) -> Result<f64, String> {
        if self.encoding == Encoding::Text {
            let bytes = self.bytes.trim_ascii_start();
            let end = bytes
                .iter()
                .position(u8::is_ascii_whitespace)
                .unwrap_or(bytes.len());
            let (word, rest) = bytes.split_at(end);
            self.bytes = rest;
            if word.is_empty() {
                return Err(CUT_SHORT.into());
            }
            let value = std::str::from_utf8(word)
                .ok()
                .and_then(|word| word.parse().ok());
            return Ok(value.unwrap_or(f64::NAN));
        }
        let little = self.encoding == Encoding::Little;
        macro_rules! take {
            ($type:ty) => {{
                let (head, rest) = self.bytes.split_first_chunk().ok_or(CUT_SHORT)?;
                self.bytes = rest;
                f64::from(if little {
                    <$type>::from_le_bytes(*head)
                } else {
                    <$type>::from_be_bytes(*head)
                })
            }};
        }
        Ok(match kind {
            Kind::I8 => take!(i8),
            Kind::U8 => take!(u8),
            Kind::I16 => take!(i16),
            Kind::U16 => take!(u16),
            Kind::I32 => take!(i32),
            Kind::U32 => take!(u32),
            Kind::F32 => take!(f32),
            Kind::F64 => take!(f64),
        })
    }

    /// 取一个列表放进 `out`。长度不可信，一项一项取，取不到就停。
    fn list(&mut self, length: Kind, kind: Kind, out: &mut Vec<f64>) -> Result<(), String> {
        out.clear();
        let count = self.next(length)?;
        if !(0.0..=MAX_CORNERS as f64).contains(&count) {
            return Err("列表的长度不对".into());
        }
        for _ in 0..count as usize {
            out.push(self.next(kind)?);
        }
        Ok(())
    }
}

/// 顶点的一个属性放到哪里。
#[derive(Clone, Copy)]
enum Slot {
    Position(usize),
    Normal(usize),
    Uv(usize),
    Color(usize),
    Skipped,
}

impl Slot {
    fn of(name: &str) -> Self {
        match name {
            "x" => Self::Position(0),
            "y" => Self::Position(1),
            "z" => Self::Position(2),
            "nx" => Self::Normal(0),
            "ny" => Self::Normal(1),
            "nz" => Self::Normal(2),
            "u" | "s" | "texture_u" | "texture_s" => Self::Uv(0),
            "v" | "t" | "texture_v" | "texture_t" => Self::Uv(1),
            "red" | "r" | "diffuse_red" => Self::Color(0),
            "green" | "g" | "diffuse_green" => Self::Color(1),
            "blue" | "b" | "diffuse_blue" => Self::Color(2),
            _ => Self::Skipped,
        }
    }
}

/// 读 PLY。`geometry` 为假时只数面，不交回顶点。
pub fn read(
    path: &Path,
    geometry: bool,
    edge: Option<u32>,
    deadline: Instant,
) -> Result<Model, String> {
    let bytes = files::read(path, MAX_BYTES)?;
    let header = Header::read(&bytes)?;
    let mut model = Model::new(Facts {
        up: Up::Z,
        ..Facts::default()
    });
    model.sides_unknown = true;
    let folder = Folder::of(path);
    let texture = header.texture.as_ref().map(|name| folder.texture(name));
    let file = texture.as_ref().and_then(|texture| texture.path.clone());
    model.materials.push(Material {
        picture: file.is_some().then_some(0),
        color: Material::PLAIN,
        double_sided: true,
        ..Material::default()
    });
    if let Some((file, edge)) = file.zip(edge) {
        let job = Job {
            hint: ImageFormat::from_path(&file).ok(),
            bytes: Box::new(move || files::read(&file, MAX_PICTURE_BYTES).map(Cow::Owned)),
            alpha: Alpha::Ignored,
        };
        model.keep_pictures(picture::load(&[job], edge, deadline));
    }
    model.facts.textures.extend(texture);
    let colored = |element: &Element| {
        let mut names = element
            .properties
            .iter()
            .map(|property| Slot::of(&property.name));
        element.name == "vertex" && names.any(|slot| matches!(slot, Slot::Color(2)))
    };
    if model.materials[0].picture.is_some() || header.elements.iter().any(colored) {
        model.materials[0].color = [1.0; 4];
    }
    let mut data = Data {
        bytes: &bytes[header.length..],
        encoding: header.encoding,
    };
    let mut vertices = Part::default();
    let mut list = Vec::new();
    for element in &header.elements {
        // 每一项至少占一个字节，写着的数量比剩下的字节还多就是坏的；没有属性的什么都不用读。
        if element.properties.is_empty() {
            continue;
        }
        if element.count > data.bytes.len() {
            return Err(CUT_SHORT.into());
        }
        match element.name.as_str() {
            "vertex" => {
                if element.count > MAX_VERTICES {
                    return Err(TOO_BIG.into());
                }
                model.facts.vertices = element.count as u64;
                read_vertices(&mut data, element, &mut vertices, geometry)?;
            }
            "face" => read_faces(&mut data, element, &vertices, &mut model, geometry)?,
            _ => {
                for _ in 0..element.count {
                    for property in &element.properties {
                        match property.length {
                            Some(length) => data.list(length, property.kind, &mut list)?,
                            None => drop(data.next(property.kind)?),
                        }
                    }
                }
            }
        }
    }
    if geometry {
        return model.finish();
    }
    Ok(model)
}

/// 读顶点。`keep` 为假时只走过去，不留下。
fn read_vertices(
    data: &mut Data,
    element: &Element,
    out: &mut Part,
    keep: bool,
) -> Result<(), String> {
    let slots = element
        .properties
        .iter()
        .map(|property| Slot::of(&property.name));
    let slots = slots.collect::<Vec<_>>();
    let normals = slots.iter().any(|slot| matches!(slot, Slot::Normal(2)));
    let colors = slots.iter().any(|slot| matches!(slot, Slot::Color(2)));
    let mut list = Vec::new();
    for _ in 0..element.count {
        let (mut position, mut normal): (V3, V3) = ([f32::NAN; 3], [0.0; 3]);
        let mut uv: V2 = [0.0; 2];
        let mut color = [255; 3];
        for (property, slot) in element.properties.iter().zip(&slots) {
            if let Some(length) = property.length {
                data.list(length, property.kind, &mut list)?;
                continue;
            }
            let value = data.next(property.kind)?;
            match *slot {
                Slot::Position(axis) => position[axis] = value as f32,
                Slot::Normal(axis) => normal[axis] = value as f32,
                Slot::Uv(axis) => uv[axis] = value as f32,
                Slot::Color(channel) => {
                    let whole = !matches!(property.kind, Kind::F32 | Kind::F64);
                    color[channel] = if whole { value } else { value * 255.0 } as u8;
                }
                Slot::Skipped => {}
            }
        }
        if !keep {
            continue;
        }
        out.put(Vertex {
            position,
            normal: normals.then_some(normal),
            uv: [uv[0], 1.0 - uv[1]],
            color: colors.then_some(color),
        });
    }
    Ok(())
}

/// 读面。MeshLab 把每个角的贴图坐标写在面里，这时顶点要按角分开。
fn read_faces(
    data: &mut Data,
    element: &Element,
    vertices: &Part,
    model: &mut Model,
    geometry: bool,
) -> Result<(), String> {
    let (normals, colors) = (!vertices.normals.is_empty(), !vertices.colors.is_empty());
    let named = |names: &[&str]| {
        let mut properties = element.properties.iter();
        properties.position(|property| {
            property.length.is_some() && names.contains(&property.name.as_str())
        })
    };
    let corners_at = named(&["vertex_indices", "vertex_index"]);
    let uvs_at = named(&["texcoord"]);
    let mut lists = vec![Vec::new(); element.properties.len()];
    let mut placed = vec![
        u32::MAX;
        if uvs_at.is_none() {
            vertices.positions.len()
        } else {
            0
        }
    ];
    for _ in 0..element.count {
        for (property, list) in element.properties.iter().zip(&mut lists) {
            match property.length {
                Some(length) => data.list(length, property.kind, list)?,
                None => drop(data.next(property.kind)?),
            }
        }
        let Some(corners) = corners_at
            .map(|at| &lists[at])
            .filter(|list| list.len() > 2)
        else {
            continue;
        };
        model.facts.triangles += corners.len() as u64 - 2;
        if model.facts.triangles > MAX_TRIANGLES as u64 {
            return Err(TOO_BIG.into());
        }
        if !geometry {
            continue;
        }
        let count = vertices.positions.len();
        let inside = corners
            .iter()
            .filter(|index| (0.0..count as f64).contains(*index));
        let corners = inside.map(|index| *index as usize).collect::<Vec<_>>();
        let points = corners
            .iter()
            .map(|at| vertices.positions[*at])
            .collect::<Vec<_>>();
        let whole = lists[corners_at.unwrap_or(0)].len() == corners.len();
        if !whole || !points.iter().all(|point| is_position(*point)) {
            continue;
        }
        let uvs = uvs_at
            .map(|at| &lists[at])
            .filter(|uvs| uvs.len() == corners.len() * 2);
        let part = model.part(0, normals, colors);
        let copy = |part: &mut Part, at: usize, uv: Option<V2>| {
            part.put(Vertex {
                position: vertices.positions[at],
                normal: vertices.normals.get(at).copied(),
                uv: uv.unwrap_or(vertices.uvs[at]),
                color: vertices.colors.get(at).copied(),
            })
        };
        let put = corners.iter().enumerate().map(|(corner, at)| {
            if uvs_at.is_some() {
                let uv = uvs.map(|uvs| [uvs[corner * 2] as f32, 1.0 - uvs[corner * 2 + 1] as f32]);
                return copy(part, *at, uv);
            }
            if placed[*at] == u32::MAX {
                placed[*at] = copy(part, *at, None);
            }
            placed[*at]
        });
        let put = put.collect::<Vec<_>>();
        triangulate(&points, |triangle| {
            part.indices.extend(triangle.map(|corner| put[corner]));
        });
    }
    Ok(())
}
