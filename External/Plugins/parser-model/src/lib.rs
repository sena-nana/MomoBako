//! 3D 模型插件：把 glTF、GLB、VRM、FBX、OBJ、STL、PLY 和 3MF 换成宿主画得了的样子，画缩略图，同步时填资料。
//!
//! 各格式各自读成一批批按材质分好的三角形（`model.rs`），`prepare.rs` 收拾一遍，再由 `write.rs` 写成 GLB
//! 或由 `draw.rs` 画成图。旁边的文件只经过 `files.rs` 读，出不了模型所在的文件夹。

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use momobako_mutsuki_plugin_sdk::{
    candidates::{defaults_batch_with_entry, DefaultsEntry},
    export_mutsuki_momobako_plugin, PluginCallEnvelope,
};
use serde::Deserialize;
use serde_json::{json, Value};

mod draw;
mod fbx;
mod files;
mod gltf;
mod math;
mod meta;
mod model;
mod obj;
mod picture;
mod ply;
mod prepare;
mod simplify;
mod stl;
#[cfg(test)]
mod tests;
mod threemf;
mod write;

use model::{Facts, Model, Up};
use prepare::MOST_DRAWN;

/// 预览里贴图的长边。
const TEXTURE_EDGE: u32 = 1024;
/// 缩略图里用不着那么细的贴图。
const THUMBNAIL_TEXTURE_EDGE: u32 = 512;
/// 贴图最多解这么久，宿主单次调用限 30 秒，还要留时间写出来。
const PICTURE_TIME: Duration = Duration::from_secs(12);
/// 回复里最多列这么多张图。
const MAX_LISTED: usize = 1000;

export_mutsuki_momobako_plugin!(
    "momobako.parser.model",
    "0.1.0",
    protocols = ["metadata.defaults.batch", "model.open", "model.thumbnail"],
    requires = [],
    permissions = ["readRepository", "readMetadata", "writeCandidates"],
    handle_call
);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    absolute_path: PathBuf,
    output_path: PathBuf,
    max_edge: Option<u32>,
}

/// 哪种格式，按扩展名分。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Format {
    Gltf,
    Glb,
    Vrm,
    Fbx,
    Obj,
    Stl,
    Ply,
    ThreeMf,
}

impl Format {
    fn of(extension: &str) -> Option<Self> {
        Some(match extension.to_ascii_lowercase().as_str() {
            "gltf" => Self::Gltf,
            "glb" => Self::Glb,
            "vrm" => Self::Vrm,
            "fbx" => Self::Fbx,
            "obj" => Self::Obj,
            "stl" => Self::Stl,
            "ply" => Self::Ply,
            "3mf" => Self::ThreeMf,
            _ => return None,
        })
    }

    fn of_path(path: &Path) -> Result<Self, String> {
        let extension = path.extension().and_then(|text| text.to_str());
        extension
            .and_then(Self::of)
            .ok_or_else(|| "不认得这种模型".into())
    }

    fn name(self) -> &'static str {
        match self {
            // 1.0 的打不开，走到这里的都是 2.0；装成一个文件的也是同一种格式。
            Self::Gltf | Self::Glb => "glTF 2.0",
            Self::Vrm => "VRM",
            Self::Fbx => "FBX",
            Self::Obj => "OBJ",
            Self::Stl => "STL",
            Self::Ply => "PLY",
            Self::ThreeMf => "3MF",
        }
    }
}

/// 处理宿主的一次调用。
pub fn handle_call(request: PluginCallEnvelope) -> Result<Value, String> {
    let work = match request.method.as_str() {
        "metadata.defaults.batch" => {
            return defaults_batch_with_entry(request, wanted, |entry, path| {
                let format =
                    Format::of(&entry.extension).ok_or_else(|| "不认得这种模型".to_string())?;
                match unread(entry) {
                    true => meta::read(format, path),
                    false => meta::complete(format, path),
                }
            });
        }
        "model.open" => open,
        "model.thumbnail" => thumbnail,
        method => return Err(format!("3D 模型插件没有这个方法：{method}")),
    };
    let request: Request =
        serde_json::from_value(request.payload).map_err(|error| error.to_string())?;
    // 坏文件让解析中断时只算这一次没成，插件接着答下一个。
    catch_unwind(AssertUnwindSafe(|| work(&request))).unwrap_or_else(|_| {
        eprintln!(
            "model parser panicked on {}",
            request.absolute_path.display()
        );
        Err("文件内容异常，解析中断".into())
    })
}

/// 有面数就是读过了。读过的只有还缺着旁边的文件能补上的字段时才再看，宿主在文件夹里增减了文件时才会再问。
fn wanted(entry: &DefaultsEntry) -> bool {
    let has = |key: &str| entry.metadata.contains_key(key);
    Format::of(&entry.extension).is_some_and(|format| {
        // 没有用到材质的 OBJ，旁边放什么都没有贴图。
        unread(entry)
            || meta::from_beside(format)
                .is_some_and(|key| !has(key) && (format != Format::Obj || has("materials")))
    })
}

fn unread(entry: &DefaultsEntry) -> bool {
    !entry.metadata.contains_key("polygonCount")
}

/// 读出几何和贴图。
fn load(path: &Path, edge: u32) -> Result<Model, String> {
    let deadline = Instant::now() + PICTURE_TIME;
    match Format::of_path(path)? {
        Format::Gltf | Format::Glb | Format::Vrm => {
            gltf::Document::read(path, true)?.model(Some(edge), deadline)
        }
        Format::Fbx => fbx::read(path, Some(edge), deadline),
        Format::Obj => obj::read(path, true, Some(edge), deadline),
        Format::Stl => stl::read(path),
        Format::Ply => ply::read(path, true, Some(edge), deadline),
        Format::ThreeMf => threemf::read(path),
    }
}

/// 写成宿主画的 GLB，交回源文件的情况。
fn open(request: &Request) -> Result<Value, String> {
    let mut model = load(&request.absolute_path, TEXTURE_EDGE)?;
    let simplified = model.prepare(MOST_DRAWN);
    write::write(&model, &request.output_path)?;
    let mut reply = described(&model.facts);
    if model.faces_back {
        reply["front"] = json!("-z");
    }
    if simplified {
        reply["simplified"] = json!(true);
    }
    Ok(reply)
}

fn described(facts: &Facts) -> Value {
    let textures = facts
        .textures
        .iter()
        .take(MAX_LISTED)
        .map(|texture| match &texture.path {
            Some(path) => json!({ "name": texture.name, "path": path }),
            None => json!({ "name": texture.name, "missing": true }),
        });
    json!({
        "triangles": facts.triangles,
        "vertices": facts.vertices,
        "materials": facts.materials,
        "size": facts.size.unwrap_or_default(),
        "up": if facts.up == Up::Z { "z" } else { "y" },
        "metres": facts.metres,
        "textures": textures.collect::<Vec<_>>(),
        "embeddedTextures": facts.embedded_textures,
    })
}

fn thumbnail(request: &Request) -> Result<Value, String> {
    let mut model = load(&request.absolute_path, THUMBNAIL_TEXTURE_EDGE)?;
    model.prepare(MOST_DRAWN);
    let image = draw::draw(&model, request.max_edge.unwrap_or(512));
    let saved = image.save_with_format(&request.output_path, image::ImageFormat::Png);
    saved.map_err(|error| format!("写不出来（{error}）"))?;
    Ok(json!({ "width": image.width(), "height": image.height() }))
}
