//! glTF 的各种写法：节点、绕向、带和扇、交错和稀疏、归一化、骨骼、材质、压缩。

use image::ImageFormat;
use serde_json::json;

use super::builder::{picture, single, Builder, TRIANGLE};
use super::{close, fields, opened, Folder};

/// 三种存法读出来一样；节点的变换套起来算，负缩放翻回绕向。
#[test]
fn containers_and_nodes() {
    let folder = Folder::new("containers");
    let build = || {
        single(|file| {
            file.json["nodes"] = json!([
                { "children": [1], "translation": [10, 0, 0], "scale": [-2, 2, 2] },
                { "mesh": 0, "matrix": [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 5, 1] },
                { "mesh": 0, "name": "不在场景里" },
            ]);
        })
    };
    let (text, bytes) = build().beside("%E6%95%B0%E6%8D%AE/a%20b.bin");
    folder.put("数据/a b.bin", bytes);
    for path in [
        folder.put("a.glb", build().glb()),
        folder.put("b.gltf", build().inline()),
        folder.put("c.gltf", text),
    ] {
        let (reply, parts) = opened(&path).expect("open");
        assert_eq!(parts.len(), 1);
        assert!(parts[0].faces_agree());
        let face = parts[0].faces()[0];
        assert!(
            face.iter().any(|corner| close(*corner, [8.0, 0.0, 10.0])),
            "{face:?}"
        );
        // 镜像以后三角形还朝 +Z。
        assert!(parts[0]
            .normals
            .iter()
            .all(|normal| close(*normal, [0.0, 0.0, 1.0])));
        assert_eq!(reply["size"], json!([2.0, 2.0, 0.0]));
        assert_eq!(
            (&reply["triangles"], &reply["vertices"]),
            (&json!(1), &json!(3))
        );
        assert_eq!((&reply["up"], &reply["metres"]), (&json!("y"), &json!(1.0)));
        assert_eq!(reply["simplified"], json!(null));
    }
}

/// 三角带和三角扇拆成三角形，朝向一致；点和线不画。
#[test]
fn strips_fans_and_lines() {
    let folder = Folder::new("strips");
    let square = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [1.0, 1.0, 0.0],
    ];
    let build = |mode: u32, order: &[u16]| {
        let mut file = Builder::new();
        let (position, indices) = (file.floats(&square), file.shorts(order));
        file.mesh(json!([
            { "attributes": { "POSITION": position }, "indices": indices, "mode": mode },
            { "attributes": { "POSITION": position }, "mode": 1 },
        ]));
        file.glb()
    };
    for (mode, order) in [(5, &[0, 1, 2, 3][..]), (6, &[0, 1, 3, 2])] {
        let path = folder.put("a.glb", build(mode, order));
        let (reply, parts) = opened(&path).expect("open");
        assert_eq!(reply["triangles"], 2);
        assert_eq!(parts[0].faces().len(), 2);
        assert!(parts[0]
            .normals
            .iter()
            .all(|normal| close(*normal, [0.0, 0.0, 1.0])));
        assert!(parts[0].faces_agree());
    }
    assert!(
        opened(&folder.put("b.glb", build(0, &[0, 1]))).is_err_and(|e| e.contains("没有能画的面"))
    );
}

/// 交错存放、稀疏修改和归一化的整数。
#[test]
fn accessors_of_every_kind() {
    let folder = Folder::new("accessors");
    let mut file = Builder::new();
    // 位置（三个 i16，量化）和贴图坐标（两个归一化的 u8）交错，步长 12。
    let mut mixed = Vec::new();
    for (position, uv) in [
        ([0, 0, 0], [0, 0]),
        ([100, 0, 0], [255, 0]),
        ([0, 100, 0], [0, 255]),
    ] {
        mixed.extend(position.iter().flat_map(|value: &i16| value.to_le_bytes()));
        mixed.extend([0, 0]);
        mixed.extend(uv.map(|value: i32| value as u8));
        mixed.extend([0, 0]);
    }
    let view = file.view(&mixed);
    file.json["bufferViews"][view]["byteStride"] = json!(12);
    // 稀疏：第 2 个顶点换成 (0, 200, 0)。
    let place = file.view(&[2, 0]);
    let value = file.view(&[0, 0, 200, 0, 0, 0]);
    let position = file.push(
        "accessors",
        json!({
            "bufferView": view, "componentType": 5122, "count": 3, "type": "VEC3",
            "sparse": {
                "count": 1,
                "indices": { "bufferView": place, "componentType": 5123 },
                "values": { "bufferView": value },
            },
        }),
    );
    let uv = file.push(
        "accessors",
        json!({
            "bufferView": view, "byteOffset": 8, "componentType": 5121, "normalized": true,
            "count": 3, "type": "VEC2",
        }),
    );
    let material = file.push(
        "materials",
        json!({ "pbrMetallicRoughness": { "baseColorTexture": {
        "index": 0,
        "extensions": { "KHR_texture_transform": { "offset": [0.5, 0], "scale": [2, 1] } },
    } } }),
    );
    let red = picture(8, 8, [255, 0, 0, 255], ImageFormat::Png);
    file.picture(&red, "image/png");
    file.json["extensionsRequired"] = json!(["KHR_mesh_quantization", "KHR_texture_transform"]);
    file.mesh(json!([{
        "attributes": { "POSITION": position, "TEXCOORD_0": uv }, "material": material,
    }]));
    let (_, parts) = opened(&folder.put("a.glb", file.glb())).expect("open");
    let at = |spot: [f32; 3]| {
        let found = parts[0]
            .positions
            .iter()
            .position(|position| close(*position, spot));
        parts[0].uvs[found.expect("vertex")]
    };
    assert_eq!(at([0.0, 0.0, 0.0]), [0.5, 0.0]);
    assert_eq!(at([100.0, 0.0, 0.0]), [2.5, 0.0]);
    assert_eq!(at([0.0, 200.0, 0.0]), [0.5, 1.0]);
    assert!(parts[0].picture.is_some());
}

/// 同一材质的图元并成一批；双面的正反各一份；写坏的法线补上。
#[test]
fn materials_are_merged_and_doubled() {
    let folder = Folder::new("materials");
    let mut file = Builder::new();
    let position = file.floats(&TRIANGLE);
    let normal = file.floats(&[[0.0, 0.0, 2.0], [0.0; 3], [f32::NAN, 0.0, 0.0]]);
    let one = json!({ "attributes": { "POSITION": position, "NORMAL": normal }, "material": 0 });
    let two = json!({ "attributes": { "POSITION": position, "NORMAL": normal }, "material": 1 });
    file.mesh(json!([one, two, one, one]));
    let color = |values: [f32; 4]| json!({ "baseColorFactor": values });
    file.json["materials"] = json!([
        { "pbrMetallicRoughness": color([0.5, 0.25, 0.125, 0.5]), "doubleSided": true },
        { "pbrMetallicRoughness": color([1.0, 1.0, 1.0, 0.5]), "alphaMode": "BLEND" },
    ]);
    file.json["nodes"] = json!([{ "mesh": 0 }, { "mesh": 0, "translation": [0, 0, 1] }]);
    file.json["scenes"] = json!([{ "nodes": [0, 1] }]);
    let (reply, parts) = opened(&folder.put("a.glb", file.glb())).expect("open");
    assert_eq!(
        (&reply["triangles"], &reply["materials"]),
        (&json!(8), &json!(2))
    );
    assert_eq!(parts.len(), 2);
    assert_eq!(
        parts
            .iter()
            .map(|part| part.faces().len())
            .collect::<Vec<_>>(),
        [12, 2]
    );
    assert!(parts.iter().all(|part| part.faces_agree()));
    let up = parts[0]
        .normals
        .iter()
        .filter(|normal| normal[2] > 0.9)
        .count();
    assert_eq!(up * 2, parts[0].normals.len());
    // 不透明的材质不看不透明度。
    assert_eq!(
        (parts[0].color, parts[0].see_through),
        ([0.5, 0.25, 0.125, 1.0], false)
    );
    assert_eq!((parts[1].color[3], parts[1].see_through), (0.5, true));
}

/// 贴图：太大的缩到 1024，WebP 换成能读的，KTX2 和坏图退回材质的颜色，内嵌的只数数。
#[test]
fn textures_become_png_or_jpeg() {
    let folder = Folder::new("textures");
    let read = |bytes: &[u8], kind: &str, extension: Option<&str>| {
        let file = single(|file| {
            let texture = file.picture(bytes, kind);
            if let Some(name) = extension {
                file.json["textures"][texture] = json!({ "extensions": { name: { "source": 0 } } });
                file.json["extensionsRequired"] = json!([name]);
            }
            file.json["materials"] = json!([{ "pbrMetallicRoughness": {
                "baseColorFactor": [0.5, 0.5, 0.5, 1], "baseColorTexture": { "index": 0 },
            } }]);
            file.json["meshes"][0]["primitives"][0]["material"] = json!(0);
        });
        let (reply, parts) = opened(&folder.put("a.glb", file.glb())).expect("open");
        assert_eq!(
            (&reply["embeddedTextures"], &reply["textures"]),
            (&json!(1), &json!([]))
        );
        assert_eq!(parts[0].color, [0.5, 0.5, 0.5, 1.0]);
        parts.into_iter().next().and_then(|part| part.picture)
    };
    let green = [10, 200, 30, 255];
    let large = read(
        &picture(3000, 1500, green, ImageFormat::Jpeg),
        "image/jpeg",
        None,
    );
    let large = large.expect("picture");
    assert_eq!((large.width, large.height), (1024, 512));
    let webp = picture(40, 20, [10, 200, 30, 128], ImageFormat::WebP);
    let webp = read(&webp, "image/webp", Some("EXT_texture_webp")).expect("picture");
    // 不透明的材质用的图不留透明，宿主会照着透明画。
    assert_eq!(
        (webp.width, webp.height, &webp.pixels[..4]),
        (40, 20, &green[..])
    );
    assert!(read(
        b"\xABKTX 20\xBB\r\n\x1A\n....",
        "image/ktx2",
        Some("KHR_texture_basisu")
    )
    .is_none());
    assert!(read(b"not a picture", "image/png", None).is_none());
}

/// 骨骼：顶点照骨头的位置摆，自己所在的节点不算。
#[test]
fn skins_are_drawn_in_the_stored_pose() {
    let folder = Folder::new("skins");
    let file = single(|file| {
        let joints = file.view(&[0, 1, 0, 0, 0, 1, 0, 0, 1, 0, 0, 0]);
        let joints = file.push(
            "accessors",
            json!({
                "bufferView": joints, "componentType": 5121, "count": 3, "type": "VEC4",
            }),
        );
        let halves = [0.5, 0.5, 0.0, 0.0];
        let weights = file.floats(&[halves, halves, [1.0, 0.0, 0.0, 0.0]]);
        let attributes = &mut file.json["meshes"][0]["primitives"][0]["attributes"];
        attributes["JOINTS_0"] = json!(joints);
        attributes["WEIGHTS_0"] = json!(weights);
        file.json["nodes"] = json!([
            { "mesh": 0, "skin": 0, "translation": [100, 0, 0] },
            { "translation": [0, 0, 2] },
            { "translation": [0, 0, 4], "children": [] },
        ]);
        file.json["skins"] = json!([{ "joints": [1, 2] }]);
        file.json["animations"] = json!([
            { "name": "走", "channels": [], "samplers": [] }, { "channels": [], "samplers": [] },
        ]);
    });
    let path = folder.put("a.glb", file.glb());
    let (_, parts) = opened(&path).expect("open");
    let has = |spot| {
        parts[0]
            .positions
            .iter()
            .any(|position| close(*position, spot))
    };
    assert!(has([0.0, 0.0, 3.0]) && has([1.0, 0.0, 3.0]) && has([0.0, 1.0, 4.0]));
    let fields = fields(&path);
    assert_eq!(
        (&fields["rigged"], &fields["animations"]),
        (&json!(true), &json!(["走"]))
    );
    assert_eq!(fields["dimensions"], "100 × 100 × 100 厘米");
}

/// 形变的默认权重算进去。
#[test]
fn morphs_use_the_stored_weights() {
    let folder = Folder::new("morphs");
    let file = single(|file| {
        let moved = file.floats(&[[0.0, 0.0, 4.0]; 3]);
        file.json["meshes"][0]["primitives"][0]["targets"] = json!([{ "POSITION": moved }]);
        file.json["meshes"][0]["weights"] = json!([0.5]);
    });
    let (_, parts) = opened(&folder.put("a.glb", file.glb())).expect("open");
    assert!(parts[0]
        .positions
        .iter()
        .all(|position| (position[2] - 2.0).abs() < 1e-6));
}

/// Draco 和 meshopt 打不开，说清楚原因；资料照样从 JSON 填。
#[test]
fn compressed_geometry_is_named() {
    let folder = Folder::new("packed");
    let mut file = Builder::new();
    let position = file.push(
        "accessors",
        json!({
            "componentType": 5126, "count": 900, "type": "VEC3",
            "min": [0, 0, 0], "max": [0.77, 0.95, 0.85],
        }),
    );
    let indices = file.push(
        "accessors",
        json!({ "componentType": 5125, "count": 3000, "type": "SCALAR" }),
    );
    file.mesh(json!([{
        "attributes": { "POSITION": position }, "indices": indices,
        "extensions": { "KHR_draco_mesh_compression": { "bufferView": 0, "attributes": {} } },
    }]));
    file.json["extensionsRequired"] = json!(["KHR_draco_mesh_compression"]);
    file.json["asset"]["copyright"] = json!("某人");
    file.view(b"draco");
    let path = folder.put("a.glb", file.glb());
    let error = opened(&path).err().expect("refused");
    assert!(
        error.contains("Draco 压缩") && error.contains("打不开"),
        "{error}"
    );
    assert_eq!(
        fields(&path),
        json!({
            "format": "glTF 2.0", "polygonCount": 1000, "vertexCount": 900, "rigged": false,
            "unit": "米", "license": "某人", "dimensions": "77 × 85 × 95 厘米",
        })
    );
    let packed =
        single(|file| file.json["extensionsRequired"] = json!(["EXT_meshopt_compression"]));
    let error = opened(&folder.put("b.glb", packed.glb()))
        .err()
        .expect("refused");
    assert!(error.contains("meshopt"), "{error}");
}

/// VRM 的名字和许可，两代写在不同的地方。
#[test]
fn vrm_names_and_licenses() {
    let folder = Folder::new("vrm");
    let old = single(|file| {
        file.json["extensions"] =
            json!({ "VRM": { "meta": { "title": "小盒", "licenseName": "CC_BY_NC" } } });
    });
    let new = single(|file| {
        file.json["extensions"] = json!({ "VRMC_vrm": { "meta": {
            "name": "小盒", "licenseUrl": "https://vrm.dev/licenses/1.0/",
        } } });
    });
    for (file, license) in [(old, "CC BY-NC"), (new, "https://vrm.dev/licenses/1.0/")] {
        let fields = fields(&folder.put("a.vrm", file.glb()));
        assert_eq!(
            (&fields["title"], &fields["format"]),
            (&json!("小盒"), &json!("VRM"))
        );
        assert_eq!(fields["license"], license);
    }
}

/// 只有顶点色的换成调色板贴图。
#[test]
fn vertex_colors_become_a_palette() {
    let folder = Folder::new("colors");
    let file = single(|file| {
        let color = file.floats(&[[1.0, 0.0, 0.0]; 3]);
        file.json["meshes"][0]["primitives"][0]["attributes"]["COLOR_0"] = json!(color);
    });
    let (_, parts) = opened(&folder.put("a.glb", file.glb())).expect("open");
    let palette = parts[0].picture.as_ref().expect("palette");
    assert_eq!((palette.width, &palette.pixels[..3]), (1, &[255, 0, 0][..]));
    assert!(parts[0].uvs.iter().all(|uv| *uv == [0.5, 0.5]));
}
