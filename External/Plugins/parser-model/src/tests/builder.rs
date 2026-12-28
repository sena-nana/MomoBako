//! 测试用：一项一项拼出 glTF。

use base64::Engine as _;
use serde_json::{json, Value};

/// 一边放数据一边记目录，最后按要的样子存。
pub struct Builder {
    pub json: Value,
    pub bytes: Vec<u8>,
}

impl Builder {
    pub fn new() -> Self {
        Self {
            json: json!({
                "asset": { "version": "2.0" }, "scene": 0, "scenes": [{ "nodes": [0] }],
                "nodes": [{ "mesh": 0 }], "meshes": [], "bufferViews": [], "accessors": [],
            }),
            bytes: Vec::new(),
        }
    }

    pub fn push(&mut self, list: &str, value: Value) -> usize {
        if self.json[list].is_null() {
            self.json[list] = json!([]);
        }
        let list = self.json[list].as_array_mut().expect("list");
        list.push(value);
        list.len() - 1
    }

    pub fn view(&mut self, bytes: &[u8]) -> usize {
        self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
        let start = self.bytes.len();
        self.bytes.extend_from_slice(bytes);
        self.push(
            "bufferViews",
            json!({ "buffer": 0, "byteOffset": start, "byteLength": bytes.len() }),
        )
    }

    pub fn floats<const N: usize>(&mut self, values: &[[f32; N]]) -> usize {
        let bytes = values
            .iter()
            .flatten()
            .flat_map(|value| value.to_le_bytes());
        let view = self.view(&bytes.collect::<Vec<_>>());
        let shape = ["", "SCALAR", "VEC2", "VEC3", "VEC4"]
            .get(N)
            .copied()
            .unwrap_or("MAT4");
        let mut accessor = json!({
            "bufferView": view, "componentType": 5126, "count": values.len(), "type": shape,
        });
        if N == 3 {
            let edge = |pick: fn(f32, f32) -> f32, from: f32| {
                [0, 1, 2].map(|axis| {
                    values
                        .iter()
                        .fold(from, |edge, value| pick(edge, value[axis]))
                })
            };
            accessor["min"] = json!(edge(f32::min, f32::MAX));
            accessor["max"] = json!(edge(f32::max, f32::MIN));
        }
        self.push("accessors", accessor)
    }

    pub fn shorts(&mut self, values: &[u16]) -> usize {
        let bytes = values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect::<Vec<_>>();
        let view = self.view(&bytes);
        self.push(
            "accessors",
            json!({ "bufferView": view, "componentType": 5123, "count": values.len(), "type": "SCALAR" }),
        )
    }

    pub fn mesh(&mut self, primitives: Value) -> usize {
        self.push("meshes", json!({ "primitives": primitives }))
    }

    /// 放进一张图，交回贴图的编号。
    pub fn picture(&mut self, bytes: &[u8], kind: &str) -> usize {
        let view = self.view(bytes);
        let image = self.push("images", json!({ "bufferView": view, "mimeType": kind }));
        self.push("textures", json!({ "source": image }))
    }

    pub fn glb(mut self) -> Vec<u8> {
        self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
        self.json["buffers"] = json!([{ "byteLength": self.bytes.len() }]);
        container(&self.json, &self.bytes)
    }

    /// 数据写在网址里的 .gltf。
    pub fn inline(mut self) -> Vec<u8> {
        let data = base64::engine::general_purpose::STANDARD.encode(&self.bytes);
        let uri = format!("data:application/octet-stream;base64,{data}");
        self.json["buffers"] = json!([{ "byteLength": self.bytes.len(), "uri": uri }]);
        self.json.to_string().into_bytes()
    }

    /// 数据在旁边文件里的 .gltf。
    pub fn beside(mut self, uri: &str) -> (Vec<u8>, Vec<u8>) {
        self.json["buffers"] = json!([{ "byteLength": self.bytes.len(), "uri": uri }]);
        (self.json.to_string().into_bytes(), self.bytes)
    }
}

pub fn container(json: &Value, bytes: &[u8]) -> Vec<u8> {
    let mut text = json.to_string().into_bytes();
    text.resize(text.len().next_multiple_of(4), b' ');
    let mut out = b"glTF".to_vec();
    let total = 28 + text.len() + bytes.len();
    for number in [2, total as u32, text.len() as u32] {
        out.extend(number.to_le_bytes());
    }
    out.extend(b"JSON");
    out.extend(text);
    out.extend((bytes.len() as u32).to_le_bytes());
    out.extend(b"BIN\0");
    out.extend(bytes);
    out
}

/// 一个三角形，正面朝 +Z。
pub const TRIANGLE: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];

/// 只有一个三角形的文件，`edit` 改了再存。
pub fn single(edit: impl FnOnce(&mut Builder)) -> Builder {
    let mut builder = Builder::new();
    let position = builder.floats(&TRIANGLE);
    builder.mesh(json!([{ "attributes": { "POSITION": position } }]));
    edit(&mut builder);
    builder
}

/// 一张纯色小图。
pub fn picture(width: u32, height: u32, color: [u8; 4], format: image::ImageFormat) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    let image = image::RgbaImage::from_pixel(width, height, image::Rgba(color));
    let image = image::DynamicImage::ImageRgba8(image);
    let saved = match format {
        image::ImageFormat::Jpeg => image.into_rgb8().write_to(&mut out, format),
        _ => image.write_to(&mut out, format),
    };
    saved.expect("picture");
    out.into_inner()
}

/// 压缩包，给 3MF 用。
pub fn zipped(files: &[(&str, &str)]) -> Vec<u8> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, text) in files {
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(*name, options).expect("entry");
        zip.write_all(text.as_bytes()).expect("entry");
    }
    zip.finish().expect("zip").into_inner()
}
