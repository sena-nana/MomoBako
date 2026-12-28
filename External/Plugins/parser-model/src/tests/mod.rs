//! 用现造的小模型走一遍每种格式，写出的 GLB 照宿主的读法再读回来核对。

use std::path::{Path, PathBuf};

use momobako_mutsuki_plugin_sdk::candidates::batch_request;
use momobako_mutsuki_plugin_sdk::PluginCallEnvelope;
use serde_json::{json, Value};

use crate::handle_call;

mod attacks;
mod beside;
mod builder;
mod drawing;
mod fbx_files;
mod formats;
mod gltf_files;

/// 一个测试一个文件夹，结束时删掉。
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("momobako-model-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("temp dir");
        Self(root)
    }

    fn put(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("sample folder");
        std::fs::write(&path, bytes).expect("sample");
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn call(method: &str, path: &Path, more: Value) -> Result<Value, String> {
    let mut payload = json!({ "absolutePath": path });
    let fields = payload.as_object_mut().expect("payload");
    fields.extend(more.as_object().expect("fields").clone());
    handle_call(PluginCallEnvelope {
        method: method.into(),
        payload,
        runtime: Default::default(),
    })
}

/// 同步时读出的字段；读不出来的是空的。
fn fields(path: &Path) -> Value {
    synced(path)["defaultsByPath"]["模型/a"].clone()
}

/// 同步一个文件的整个答复。
fn synced(path: &Path) -> Value {
    let mut request = batch_request([("模型/a", path)]);
    request.method = "metadata.defaults.batch".into();
    let extension = path.extension().and_then(|text| text.to_str());
    request.payload["entries"][0]["extension"] = json!(extension);
    handle_call(request).expect("batch")
}

/// 写出的一个图元。
struct Drawn {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
    color: [f32; 4],
    see_through: bool,
    picture: Option<gltf::image::Data>,
}

impl Drawn {
    /// 每个三角形三个角的位置，角的次序照旧。
    fn faces(&self) -> Vec<[[f32; 3]; 3]> {
        let corner = |index: &u32| self.positions[*index as usize];
        let triangles = self.indices.chunks_exact(3);
        triangles
            .map(|three| [corner(&three[0]), corner(&three[1]), corner(&three[2])])
            .collect()
    }

    /// 三角形的朝向（由绕向定）和它的法线是不是一边。
    fn faces_agree(&self) -> bool {
        self.indices.chunks_exact(3).all(|three| {
            let [a, b, c] = [0, 1, 2].map(|at| self.positions[three[at] as usize]);
            let face = crate::math::face(a, b, c);
            three
                .iter()
                .all(|at| crate::math::dot(face, self.normals[*at as usize]) > 0.0)
        })
    }
}

/// 打开，再照宿主的读法把 GLB 读回来；顺便核对合同里的每一条。
fn opened(path: &Path) -> Result<(Value, Vec<Drawn>), String> {
    let output = path.with_extension("out");
    let reply = call("model.open", path, json!({ "outputPath": output }))?;
    let bytes = std::fs::read(&output).expect("glb");
    let (document, buffers, images) = gltf::import_slice(&bytes).expect("valid glb");
    assert_eq!(document.extensions_used().count(), 0);
    assert_eq!(document.skins().count() + document.animations().count(), 0);
    let mut drawn = Vec::new();
    for node in document.default_scene().expect("scene").nodes() {
        assert_eq!(
            node.transform().decomposed(),
            gltf::scene::Transform::Decomposed {
                translation: [0.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0; 3],
            }
            .decomposed()
        );
        for primitive in node.mesh().expect("mesh").primitives() {
            assert_eq!(primitive.mode(), gltf::mesh::Mode::Triangles);
            let reader = primitive.reader(|buffer| Some(&buffers[buffer.index()]));
            let surface = primitive.material().pbr_metallic_roughness();
            let texture = surface.base_color_texture();
            let picture = texture.map(|info| images[info.texture().source().index()].clone());
            let part = Drawn {
                positions: reader.read_positions().expect("positions").collect(),
                normals: reader.read_normals().expect("normals").collect(),
                uvs: reader.read_tex_coords(0).expect("uvs").into_f32().collect(),
                indices: reader.read_indices().expect("indices").into_u32().collect(),
                color: surface.base_color_factor(),
                see_through: primitive.material().alpha_mode() == gltf::material::AlphaMode::Blend,
                picture,
            };
            let count = part.positions.len();
            assert_eq!((part.normals.len(), part.uvs.len()), (count, count));
            assert!(part.indices.len() >= 3 && part.indices.len().is_multiple_of(3));
            assert!(part.indices.iter().all(|index| (*index as usize) < count));
            let numbers = part
                .positions
                .iter()
                .flatten()
                .chain(part.uvs.iter().flatten());
            assert!(numbers.into_iter().all(|value| value.is_finite()));
            for normal in &part.normals {
                let length = crate::math::dot(*normal, *normal).sqrt();
                assert!((length - 1.0).abs() < 1e-3, "{normal:?}");
            }
            if let Some(picture) = &part.picture {
                assert!(picture.width.max(picture.height) <= 1024);
            }
            drawn.push(part);
        }
    }
    Ok((reply, drawn))
}

/// 每个分量都差不多。
fn close<const N: usize>(a: [f32; N], b: [f32; N]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3)
}
