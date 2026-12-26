//! 用现造的小文件走一遍每种格式。
//!
//! `samples/` 里的都是自己做的：`boards.psd`、`z16.psd` 由 psd-tools 写出，`layers.xcf` 由 GIMP 2.10 写出，
//! `layers.kra`、`layers.ora` 由 Krita 5.2 从它转存，`three.ai` 由 Ghostscript 写出，`canvas.plist` 由 Python 写出。

use std::path::{Path, PathBuf};

use image::RgbaImage;
use momobako_mutsuki_plugin_sdk::PluginCallEnvelope;
use serde_json::{json, Value};

use crate::handle_call;

mod attacks;
mod builder;
mod defaults;
mod drawings;
mod others;
mod packages;
mod psd_files;

/// 一个测试一个文件夹，结束时删掉。
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("momobako-design-{name}-{}", std::process::id()));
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

fn call(method: &str, payload: Value) -> Result<Value, String> {
    handle_call(PluginCallEnvelope {
        method: method.into(),
        payload,
        runtime: Default::default(),
    })
}

fn open(path: &Path) -> Result<Value, String> {
    call("design.open", json!({ "absolutePath": path }))
}

/// 画一张再读回来。`what` 里写 `board`、`layer`、`maxEdge`。
fn draw(path: &Path, what: Value) -> Result<(RgbaImage, Value), String> {
    let output = path.with_extension("out");
    let mut payload = json!({ "absolutePath": path, "maxEdge": 8192, "outputPath": output });
    let fields = payload.as_object_mut().expect("payload");
    fields.extend(what.as_object().expect("fields").clone());
    let size = call("design.draw", payload)?;
    let bytes = std::fs::read(&output).expect("drawn");
    let picture = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png);
    Ok((picture.expect("png").into_rgba8(), size))
}

/// 某个图层，按名字找。
fn layer<'a>(document: &'a Value, name: &str) -> &'a Value {
    let layers = document["layers"].as_array().expect("layers");
    let found = layers.iter().find(|layer| layer["name"] == name);
    found.unwrap_or_else(|| panic!("no layer {name}"))
}

/// 每个分量差不多就行，全透明的地方颜色不算。
#[track_caller]
fn near(picture: &RgbaImage, (x, y): (u32, u32), wanted: [u8; 4]) {
    let found = picture.get_pixel(x, y).0;
    let close = found.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 3);
    let close = close || found[3] == 0 && wanted[3] == 0;
    assert!(close, "at {x}, {y}: {found:?}, wanted {wanted:?}");
}

fn png(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let picture = RgbaImage::from_fn(width, height, |x, y| image::Rgba(pixel(x, y)));
    encoded(&picture.into(), image::ImageFormat::Png)
}

fn jpeg(width: u32, height: u32, color: [u8; 3]) -> Vec<u8> {
    let picture = image::RgbImage::from_pixel(width, height, image::Rgb(color));
    encoded(&picture.into(), image::ImageFormat::Jpeg)
}

fn encoded(picture: &image::DynamicImage, format: image::ImageFormat) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut bytes, format).expect("encoded");
    bytes.into_inner()
}

fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write;
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in files {
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer.start_file(*name, options).expect("entry");
        writer.write_all(bytes).expect("content");
    }
    writer.finish().expect("zip").into_inner()
}
