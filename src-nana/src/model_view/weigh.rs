//! 解开插件写的 GLB 以前，先算贴图解开要占多少。
//!
//! 视口给每批三角形各放一份贴图，材质很多、共用一张图的模型会占到图片大小的几百倍。插件写的时候已经压过，
//! 这里再挡一道，免得哪个插件没压就把内存占满。

use std::io::Cursor;

use serde_json::Value;

/// 贴图解开以后总共最多这么多字节，比模型插件自己的上限宽一倍。
const MAX_PICTURES: u64 = 512 * 1024 * 1024;
/// 最多几批三角形。
const MAX_BATCHES: usize = 16_384;

/// 占得太多时交回原因。结构不对的不在这里报，读网格时会说。
pub(super) fn weigh(glb: &[u8]) -> Result<(), String> {
    let Some((json, binary)) = split(glb) else {
        return Ok(());
    };
    let list = |key: &str| json[key].as_array().map(Vec::as_slice).unwrap_or_default();
    let at = |value: &Value| value.as_u64().and_then(|at| usize::try_from(at).ok());
    // 每张图解开多大，只读图片的头。
    let picture = |image: &Value| {
        let view = list("bufferViews").get(at(&image["bufferView"])?)?;
        let start = at(&view["byteOffset"]).unwrap_or(0);
        let end = start.checked_add(at(&view["byteLength"])?)?;
        let reader = image::ImageReader::new(Cursor::new(binary.get(start..end)?));
        let size = reader.with_guessed_format().ok()?.into_dimensions().ok()?;
        Some(u64::from(size.0) * u64::from(size.1) * 4)
    };
    let pictures = list("images")
        .iter()
        .map(|image| picture(image).unwrap_or(0));
    let pictures = pictures.collect::<Vec<_>>();
    let texture_of = |primitive: &Value| {
        let material = list("materials").get(at(&primitive["material"])?)?;
        let texture = &material["pbrMetallicRoughness"]["baseColorTexture"]["index"];
        let source = &list("textures").get(at(texture)?)?["source"];
        pictures.get(at(source)?).copied()
    };
    // 每个网格几批、贴图共多大，节点指到一次算一次。
    let meshes = list("meshes").iter().map(|mesh| {
        let batches = mesh["primitives"].as_array().map(Vec::as_slice);
        let batches = batches.unwrap_or_default();
        let bytes = batches.iter().filter_map(texture_of);
        (batches.len(), bytes.fold(0, u64::saturating_add))
    });
    let meshes = meshes.collect::<Vec<_>>();
    let (mut batches, mut bytes) = (0_usize, pictures.iter().sum::<u64>());
    for node in list("nodes") {
        if let Some(mesh) = at(&node["mesh"]).and_then(|at| meshes.get(at)) {
            batches = batches.saturating_add(mesh.0);
            bytes = bytes.saturating_add(mesh.1);
        }
    }
    if batches > MAX_BATCHES || bytes > MAX_PICTURES {
        eprintln!("Nana 不打开这个 GLB：{batches} 批三角形，贴图解开以后 {bytes} 字节");
        return Err("这个模型的贴图或材质太多，画不出来".into());
    }
    Ok(())
}

/// GLB 里的 JSON 和二进制两块。
fn split(glb: &[u8]) -> Option<(Value, &[u8])> {
    let chunk = |at: usize| {
        let length = u32::from_le_bytes(glb.get(at..at + 4)?.try_into().ok()?);
        glb.get(at + 8..(at + 8).checked_add(length as usize)?)
    };
    let json = chunk(12)?;
    let binary = chunk(20 + json.len()).unwrap_or_default();
    Some((serde_json::from_slice(json).ok()?, binary))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glb(json: &Value, binary: &[u8]) -> Vec<u8> {
        let json = json.to_string().into_bytes();
        let mut glb = b"glTF\x02\0\0\0\0\0\0\0".to_vec();
        for (kind, bytes) in [(b"JSON", json.as_slice()), (b"BIN\0", binary)] {
            glb.extend((bytes.len() as u32).to_le_bytes());
            glb.extend(kind);
            glb.extend(bytes);
        }
        glb
    }

    /// 一千批三角形用同一张 1024 见方的图要 4 GB；十批就放得下。
    #[test]
    fn a_picture_counts_once_for_every_batch() {
        let mut picture = Cursor::new(Vec::new());
        image::RgbImage::new(1024, 1024)
            .write_to(&mut picture, image::ImageFormat::Png)
            .expect("png");
        let picture = picture.into_inner();
        let weighed = |batches: usize, nodes: usize| {
            let json = serde_json::json!({
                "bufferViews": [{ "buffer": 0, "byteLength": picture.len() }],
                "images": [{ "bufferView": 0, "mimeType": "image/png" }],
                "textures": [{ "source": 0 }],
                "materials": [{ "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } } }],
                "meshes": [{ "primitives": vec![serde_json::json!({ "material": 0 }); batches] }],
                "nodes": vec![serde_json::json!({ "mesh": 0 }); nodes],
            });
            weigh(&glb(&json, &picture))
        };
        assert_eq!(weighed(10, 1), Ok(()));
        assert!(weighed(1000, 1).is_err());
        assert!(weighed(10, 100).is_err());
        assert_eq!(weigh(b"glTF"), Ok(()));
    }
}
