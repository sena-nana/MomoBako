//! glTF、GLB 和 VRM：拆容器、读 JSON，不碰几何就把资料数出来。
//!
//! 不用现成的解析库：它会照着文件里写的路径去读任意位置，遇到不认识的扩展又整份报错，而多数扩展只影响
//! 材质，不认识也能画。取数在 `accessor.rs`，节点和骨骼在 `scene.rs`，材质和贴图在 `material.rs`。

use std::borrow::Cow;
use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Instant;

use base64::Engine as _;
use momobako_mutsuki_plugin_sdk::disk::{self, DiskFile};
use serde_json::Value;

use crate::files::{self, Folder, MAX_BYTES};
use crate::math::{Affine, Bounds, V3};
use crate::model::{Facts, Model, Up, MAX_TRIANGLES, TOO_BIG, TOO_MANY};

mod accessor;
mod material;
mod scene;

/// JSON 部分最多这么大。内嵌数据的 .gltf 全在 JSON 里，放得宽些。
const MAX_JSON_BYTES: u64 = 512 * 1024 * 1024;
const JSON_CHUNK: u32 = 0x4E4F_534A;
const BIN_CHUNK: u32 = 0x004E_4942;
/// 照着做了的扩展。别的多半只影响材质，记一条日志照常画。
const KNOWN: [&str; 4] = [
    "KHR_mesh_quantization",
    "KHR_texture_transform",
    "KHR_materials_pbrSpecularGlossiness",
    "EXT_texture_webp",
];
/// 场景走一遍最多看这么多图元、权重和骨头。
const MAX_WORK: usize = 2_000_000;
/// 名字和许可最多留这么多字。
const MAX_WORDS: usize = 200;

/// 拆开的一份：JSON，和 GLB 里那块二进制（只读资料时不读）。
pub struct Document {
    json: Value,
    binary: Option<Vec<u8>>,
    folder: Folder,
}

impl Document {
    /// 读一份。`whole` 为假时只读 JSON，几百 MB 的 GLB 也是一瞬间。
    pub fn read(path: &Path, whole: bool) -> Result<Self, String> {
        let failed = |error: std::io::Error| format!("读不出文件（{error}）");
        let mut file = disk::open(path).map_err(failed)?;
        let mut head = [0; 4];
        let is_binary = file.read_exact(&mut head).is_ok() && head == *b"glTF";
        let (text, binary) = if is_binary {
            read_chunks(&mut file, whole)?
        } else {
            (files::read(path, MAX_JSON_BYTES)?, None)
        };
        let text = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&text);
        let json: Value =
            serde_json::from_slice(text).map_err(|error| format!("不是能认的 glTF（{error}）"))?;
        if json["asset"]["version"]
            .as_str()
            .is_some_and(|version| version.starts_with('1'))
        {
            return Err("这是 glTF 1.0 的旧文件，只能打开 2.0".into());
        }
        Ok(Self {
            json,
            binary,
            folder: Folder::of(path),
        })
    }

    /// 需要解压才有几何的扩展，用的是哪一种。
    fn packed(&self) -> Option<&'static str> {
        let draco = list(&self.json, "meshes")
            .iter()
            .flat_map(|mesh| list(mesh, "primitives"))
            .filter(|primitive| !primitive["extensions"]["KHR_draco_mesh_compression"].is_null())
            .any(|primitive| {
                // 也带着没压缩的一份时照常画。
                index(&primitive["attributes"], "POSITION")
                    .and_then(|at| list(&self.json, "accessors").get(at))
                    .is_none_or(|accessor| accessor["bufferView"].is_null())
            });
        if draco {
            return Some("Draco 压缩");
        }
        let needed = |name: &str| {
            let required = list(&self.json, "extensionsRequired");
            required.iter().any(|value| value.as_str() == Some(name))
        };
        if needed("EXT_meshopt_compression") || needed("KHR_meshopt_compression") {
            return Some("meshopt 压缩");
        }
        needed("EXT_mesh_gpu_instancing").then_some("实例化扩展")
    }

    /// 有没有几何数据放在旁边的文件里。
    pub fn has_outside_buffers(&self) -> bool {
        let buffers = list(&self.json, "buffers").iter();
        let mut written = buffers.filter_map(|buffer| buffer["uri"].as_str());
        written.any(|uri| !uri.starts_with("data:"))
    }

    /// 一个缓冲区的字节：GLB 自带的、写在网址里的，或旁边的文件。
    fn buffer(&self, at: usize) -> Result<Cow<'_, [u8]>, String> {
        let buffer = list(&self.json, "buffers")
            .get(at)
            .ok_or("缓冲区的编号不对")?;
        match buffer["uri"].as_str() {
            None if at == 0 => match &self.binary {
                Some(binary) => Ok(Cow::Borrowed(binary)),
                None => Err("缺少几何数据".into()),
            },
            // 压缩扩展的占位缓冲区，本来就没有内容。
            None => Ok(Cow::Borrowed(&[])),
            Some(uri) => self.linked(uri, MAX_BYTES).map(Cow::Owned),
        }
    }

    /// 网址指着的内容：`data:` 开头的就地解开，其余只在模型的文件夹里找。
    fn linked(&self, uri: &str, most: u64) -> Result<Vec<u8>, String> {
        if let Some(data) = inline(uri) {
            return data;
        }
        let name = files::unescape(uri);
        let path = self.folder.find(&name);
        files::read(&path.ok_or_else(|| format!("找不到旁边的 {name}"))?, most)
    }

    /// 只看 JSON 数出来的资料。大小在不用读几何就准的时候才有。
    pub fn facts(&self) -> Result<Facts, String> {
        let json = &self.json;
        let scene = scene::Scene::of(json);
        if scene.work(json) > MAX_WORK {
            return Err(TOO_MANY.into());
        }
        let accessors = list(json, "accessors");
        let count = |at: Option<usize>| {
            let accessor = at.and_then(|at| accessors.get(at));
            accessor
                .and_then(|accessor| accessor["count"].as_u64())
                .unwrap_or(0)
        };
        let (mut triangles, mut vertices) = (0_u64, 0_u64);
        let mut bounds = Some(Bounds::EMPTY);
        for instance in &scene.instances {
            let Some(mesh) = list(json, "meshes").get(instance.mesh) else {
                continue;
            };
            let straight = instance.skin.is_none()
                && instance.world.keeps_boxes()
                && scene::weights(json, instance).is_empty();
            // 同一个网格的几个图元常常共用一份顶点，只算一次。
            let mut counted = HashSet::new();
            for primitive in list(mesh, "primitives") {
                let position = index(&primitive["attributes"], "POSITION");
                let corners = match index(primitive, "indices") {
                    Some(indices) => count(Some(indices)),
                    None => count(position),
                };
                let drawn = match primitive["mode"].as_u64().unwrap_or(4) {
                    4 => corners / 3,
                    5 | 6 => corners.saturating_sub(2),
                    _ => continue,
                };
                triangles = triangles.saturating_add(drawn);
                if counted.insert(position) {
                    vertices = vertices.saturating_add(count(position));
                }
                let corners = position
                    .and_then(|at| accessors.get(at))
                    .and_then(|accessor| {
                        Some((triple(&accessor["min"])?, triple(&accessor["max"])?))
                    })
                    .filter(|_| straight);
                bounds = bounds.zip(corners).map(|(mut bounds, (low, high))| {
                    bounds.put(instance.world.point(low));
                    bounds.put(instance.world.point(high));
                    bounds
                });
            }
        }
        let images = list(json, "images");
        let textures = images
            .iter()
            .filter_map(|image| image["uri"].as_str())
            .filter(|uri| !uri.starts_with("data:"))
            .map(|uri| self.folder.texture(&files::unescape(uri)))
            .collect::<Vec<_>>();
        let animations = list(json, "animations");
        let names = animations
            .iter()
            .filter_map(|animation| animation["name"].as_str());
        let (title, license) = words(json);
        Ok(Facts {
            title,
            license,
            triangles,
            vertices,
            materials: list(json, "materials").len(),
            embedded_textures: images.len() - textures.len(),
            textures,
            rigged: Some(!list(json, "skins").is_empty()),
            animations: names.map(str::to_string).collect(),
            animation_count: animations.len(),
            up: Up::Y,
            metres: Some(1.0),
            unit: "米",
            size: bounds.and_then(|bounds| bounds.size()),
            waiting: false,
        })
    }

    /// 连几何一起读。`edge` 是贴图的长边，为空时不读贴图。
    pub fn model(&self, edge: Option<u32>, deadline: Instant) -> Result<Model, String> {
        if let Some(packed) = self.packed() {
            return Err(format!("这个模型用了 {packed}，打不开"));
        }
        for name in list(&self.json, "extensionsRequired")
            .iter()
            .filter_map(Value::as_str)
        {
            if !KNOWN.contains(&name) {
                eprintln!("gltf requires {name}, drawn without it");
            }
        }
        let mut model = Model::new(self.facts()?);
        if model.facts.triangles > MAX_TRIANGLES as u64 {
            return Err(TOO_BIG.into());
        }
        model.faces_back = !self.json["extensions"]["VRM"].is_null();
        let buffers = accessor::Buffers::read(self)?;
        let looks = material::read(self, &buffers, &mut model, edge, deadline);
        scene::fill(&self.json, &buffers, &mut model, &looks)?;
        model.finish()
    }
}

/// 一段一段读 GLB。每段都写着长度，按真正读到的算，写得比文件还长的不会先占内存。
fn read_chunks(file: &mut DiskFile, whole: bool) -> Result<(Vec<u8>, Option<Vec<u8>>), String> {
    let failed = |error: std::io::Error| format!("文件不完整（{error}）");
    let mut word = || {
        let mut bytes = [0; 4];
        file.read_exact(&mut bytes)
            .map(|()| u32::from_le_bytes(bytes))
    };
    let version = word().map_err(failed)?;
    if version != 2 {
        return Err(format!("这是 glTF {version}.0 的文件，只能打开 2.0"));
    }
    word().map_err(failed)?;
    let mut json = None;
    loop {
        let mut head = [0; 8];
        if let Err(error) = file.read_exact(&mut head) {
            // 没有几何数据的段也是合格的文件，等用到时再报错。
            return json.map(|json| (json, None)).ok_or_else(|| failed(error));
        }
        let word =
            |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
        let (length, kind) = (u64::from(word(0)), word(4));
        let most = if kind == JSON_CHUNK {
            MAX_JSON_BYTES
        } else {
            MAX_BYTES
        };
        if kind != JSON_CHUNK && kind != BIN_CHUNK {
            file.seek(SeekFrom::Current(length as i64))
                .map_err(failed)?;
            continue;
        }
        if length > most {
            return Err("文件太大".into());
        }
        let mut bytes = Vec::new();
        file.by_ref()
            .take(length)
            .read_to_end(&mut bytes)
            .map_err(failed)?;
        match (kind, json.take()) {
            (JSON_CHUNK, _) if !whole => return Ok((bytes, None)),
            (JSON_CHUNK, _) => json = Some(bytes),
            (_, Some(json)) => return Ok((json, Some(bytes))),
            (_, None) => return Err("文件的次序不对".into()),
        }
    }
}

/// 写在网址里的内容；不是 `data:` 的没有。
fn inline(uri: &str) -> Option<Result<Vec<u8>, String>> {
    let (head, data) = uri.strip_prefix("data:")?.split_once(',')?;
    Some(if head.ends_with(";base64") {
        base64::engine::general_purpose::STANDARD
            .decode(data.trim())
            .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(data.trim()))
            .map_err(|error| format!("内嵌的数据有错（{error}）"))
    } else {
        Ok(files::unescape(data).into_bytes())
    })
}

/// 标题和许可。VRM 写在自己的扩展里，Sketchfab 写在 `asset.extras` 里，其余的只有 `asset.copyright`。
fn words(json: &Value) -> (String, String) {
    let old = &json["extensions"]["VRM"]["meta"];
    let new = &json["extensions"]["VRMC_vrm"]["meta"];
    let asset = &json["asset"];
    let first = |values: &[&Value]| {
        let text = values
            .iter()
            .filter_map(|value| value.as_str())
            .map(str::trim);
        let text = text
            .filter(|text| !text.is_empty())
            .map(str::to_string)
            .next();
        text.unwrap_or_default()
            .chars()
            .take(MAX_WORDS)
            .collect::<String>()
    };
    let title = first(&[&new["name"], &old["title"], &asset["extras"]["title"]]);
    let license = match old["licenseName"].as_str() {
        Some("Redistribution_Prohibited") => "禁止再分发".to_string(),
        Some("Other") | None => first(&[
            &old["otherLicenseUrl"],
            &new["copyrightInformation"],
            &new["licenseUrl"],
            &asset["extras"]["license"],
            &asset["copyright"],
        ]),
        Some(name) => name.replacen('_', " ", 1).replace('_', "-"),
    };
    (title, license)
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

fn index(value: &Value, key: &str) -> Option<usize> {
    value[key].as_u64().and_then(|at| usize::try_from(at).ok())
}

fn numbers<const N: usize>(value: &Value) -> Option<[f64; N]> {
    let items = value.as_array().filter(|items| items.len() == N)?;
    let mut out = [0.0; N];
    for (slot, item) in out.iter_mut().zip(items) {
        *slot = item.as_f64().filter(|number| number.is_finite())?;
    }
    Some(out)
}

fn triple(value: &Value) -> Option<V3> {
    numbers::<3>(value).map(|value| value.map(|number| number as f32))
}

/// 节点自己的变换：写了矩阵的用矩阵，否则由平移、旋转和缩放拼。写坏的当没写。
fn local(node: &Value) -> Affine {
    if let Some(matrix) = numbers::<16>(&node["matrix"]) {
        return Affine::from_columns(&matrix);
    }
    Affine::from_parts(
        numbers(&node["translation"]).unwrap_or([0.0; 3]),
        numbers(&node["rotation"]).unwrap_or([0.0, 0.0, 0.0, 1.0]),
        numbers(&node["scale"]).unwrap_or([1.0; 3]),
    )
}
