//! 写坏的和有意造出来的文件：不越界、不绕圈、不撑爆，也读不到模型文件夹以外。

use serde_json::json;

use super::builder::{container, single, zipped, Builder, TRIANGLE};
use super::{call, fields, opened, Folder};

const FACE: &str = "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";

/// `..`、绝对路径和链接都出不去；只剩文件名时在模型旁边找。
#[test]
fn files_outside_the_folder_are_not_read() {
    let folder = Folder::new("outside");
    let (_, bytes) = single(|_| {}).beside("x");
    let secret = folder.put("secret.bin", &bytes);
    let secret = secret.to_str().expect("path").to_string();
    let uris = [
        "../secret.bin".to_string(),
        "%2E%2E/secret.bin".into(),
        "..\\secret.bin".into(),
        "sub/../../secret.bin".into(),
        format!("file://{secret}"),
        secret.clone(),
    ];
    for uri in &uris {
        let path = folder.put("model/a.gltf", single(|_| {}).beside(uri).0);
        assert!(
            opened(&path).is_err_and(|error| error.contains("找不到")),
            "{uri}"
        );
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&secret, folder.0.join("model/link.bin")).expect("link");
        let path = folder.put("model/a.gltf", single(|_| {}).beside("link.bin").0);
        assert!(opened(&path).is_err_and(|error| error.contains("找不到")));
    }
    folder.put("model/secret.bin", &bytes);
    let path = folder.put("model/a.gltf", single(|_| {}).beside("../secret.bin").0);
    assert!(opened(&path).is_ok());

    let mtl =
        format!("newmtl a\nmap_Kd {secret}.png\nmap_Ks ../up.png\nmap_Ke C:\\Users\\某人\\t.png\n");
    folder.put("up.png", b"x");
    folder.put("model/a.mtl", mtl);
    let path = folder.put("model/a.obj", format!("mtllib a.mtl\nusemtl a\n{FACE}"));
    let (reply, _) = opened(&path).expect("open");
    let missing = |name| json!({ "name": name, "missing": true });
    assert_eq!(
        reply["textures"],
        json!([
            missing("secret.bin.png"),
            missing("up.png"),
            missing("t.png")
        ])
    );
}

/// 越界的序号、不是数的坐标只丢掉那几个三角形。
#[test]
fn broken_triangles_are_dropped() {
    let folder = Folder::new("broken");
    let mut file = Builder::new();
    let mut points = TRIANGLE.to_vec();
    points.extend([
        [f32::NAN, 0.0, 0.0],
        [f32::INFINITY, 0.0, 0.0],
        [1e30, 0.0, 0.0],
    ]);
    let position = file.floats(&points);
    let indices = file.shorts(&[0, 1, 2, 0, 1, 3, 0, 1, 4, 0, 1, 5, 0, 1, 6000, 0, 0, 1]);
    file.mesh(json!([{ "attributes": { "POSITION": position }, "indices": indices }]));
    let (_, parts) = opened(&folder.put("a.glb", file.glb())).expect("open");
    assert_eq!(parts[0].faces().len(), 1);
    let text =
        format!("{FACE}v nan 0 0\nv x\nf 1 2 4\nf 1 2 5\nf 0 1 2\nf 9999999999999999999 1 2\n");
    let (_, parts) = opened(&folder.put("a.obj", text)).expect("open");
    assert_eq!(parts[0].faces().len(), 2);
}

/// 写着的范围、数量和长度比文件大。
#[test]
fn lengths_are_not_trusted() {
    let folder = Folder::new("lengths");
    type Edit = fn(&mut Builder);
    let edits: [Edit; 7] = [
        |file| file.json["accessors"][0]["count"] = json!(4),
        |file| file.json["accessors"][0]["count"] = json!(u64::MAX),
        |file| file.json["accessors"][0]["byteOffset"] = json!(u64::MAX - 3),
        |file| file.json["bufferViews"][0]["byteLength"] = json!(1_u64 << 60),
        |file| file.json["bufferViews"][0]["byteStride"] = json!(u64::MAX / 2),
        |file| file.json["accessors"][0]["bufferView"] = json!(9),
        |file| {
            // 没有数据、只写着数量的几何。
            let accessor = json!({ "componentType": 5126, "count": 200_000_000, "type": "VEC3" });
            file.json["accessors"][0] = accessor;
        },
    ];
    for (at, edit) in edits.into_iter().enumerate() {
        assert!(
            opened(&folder.put("a.glb", single(edit).glb())).is_err(),
            "{at}"
        );
    }
    let mut long = container(&json!({ "asset": { "version": "2.0" } }), b"");
    long[12..16].copy_from_slice(&500_000_000_u32.to_le_bytes());
    assert!(opened(&folder.put("b.glb", long)).is_err());
    for (name, bytes) in [
        ("a.stl", &b"solid"[..]),
        ("b.stl", b"\0\0\0"),
        ("a.ply", b"ply\nformat ascii 1.0\nelement vertex 99999999999\nproperty float x\nend_header\n1"),
        ("b.ply", b"ply\nformat binary_little_endian 1.0\nelement face 1\nproperty list int int vertex_index\nend_header\n\xff\xff\xff\x7f"),
        ("c.ply", b"ply\nformat ascii 1.0\nelement nothing 99999999999999\nend_header\n"),
        ("a.3mf", b"PK"),
        ("a.gltf", b"[]"),
        ("empty.obj", b""),
        ("empty.glb", b""),
    ] {
        assert!(opened(&folder.put(name, bytes)).is_err(), "{name}");
    }
    assert_eq!(
        fields(&folder.put("c.gltf", b"{"))["polygonCount"],
        json!(null)
    );
}

/// 节点绕成圈的走一遍就停；从不在场景里的圈里也出得来。
#[test]
fn node_cycles_end() {
    let folder = Folder::new("cycles");
    let file = single(|file| {
        file.json["nodes"] = json!([
            { "mesh": 0, "children": [1] }, { "children": [0, 1, 77] }, { "children": [2] },
        ]);
    });
    let path = folder.put("a.glb", file.glb());
    assert_eq!(opened(&path).expect("open").0["triangles"], 1);
    assert_eq!(fields(&path)["polygonCount"], 1);
}

/// 小文件靠重复摆放撑出几十亿个三角形。
#[test]
fn copies_are_counted_before_they_are_made() {
    let folder = Folder::new("copies");
    let mut file = Builder::new();
    let position = file.floats(&vec![[0.5, 0.25, 1.0]; 60_000]);
    file.mesh(json!([{ "attributes": { "POSITION": position } }]));
    file.json["nodes"] = (0..5000).map(|_| json!({ "mesh": 0 })).collect();
    file.json["scenes"] = json!([{ "nodes": (0..5000).collect::<Vec<_>>() }]);
    assert!(opened(&folder.put("a.glb", file.glb())).is_err_and(|error| error.contains("太大")));

    // 每一层把下一层摆十次，套二十层。
    let mut objects =
        String::from("<object id=\"0\"><mesh><vertices/><triangles/></mesh></object>");
    for at in 1..20 {
        let below = format!("<component objectid=\"{}\"/>", at - 1).repeat(10);
        objects.push_str(&format!(
            "<object id=\"{at}\"><components>{below}</components></object>"
        ));
    }
    let model = |objects: &str, top: usize| {
        let text = format!(
            "<model><resources>{objects}</resources><build><item objectid=\"{top}\"/></build></model>"
        );
        zipped(&[("3D/3dmodel.model", &text)])
    };
    let path = folder.put("a.3mf", model(&objects, 19));
    assert!(opened(&path).is_err_and(|error| error.contains("太多")));
    let ring = "<object id=\"1\"><components><component objectid=\"1\"/></components></object>";
    let path = folder.put("b.3mf", model(ring, 1));
    assert!(opened(&path).is_err_and(|error| error.contains("绕成了圈")));
}

/// 解出来超过额度的停在额度上；写着很小、解出来很大的，停在它自己写的大小上。
#[test]
fn zip_bombs_are_cut_off() {
    let folder = Folder::new("bomb");
    let mut bytes = zipped(&[("3D/3dmodel.model", &" ".repeat(8 * 1024 * 1024))]);
    let refused = |path: &std::path::Path| {
        let mut package = crate::threemf::Package::open(path).expect("zip");
        package.left = 1024 * 1024;
        let sheet = package.sheet("3D/3dmodel.model", &mut Default::default());
        (sheet.err().expect("refused"), package.left)
    };
    let (error, left) = refused(&folder.put("a.3mf", bytes.clone()));
    assert!(error.contains("太大"), "{error}");
    assert_eq!(left, 0);

    // 把目录里写着的解压大小改成 100。
    let entry = bytes
        .windows(4)
        .rposition(|four| four == b"PK\x01\x02")
        .expect("directory");
    bytes[entry + 24..entry + 28].copy_from_slice(&100_u32.to_le_bytes());
    let path = folder.put("b.3mf", bytes);
    let (error, _) = refused(&path);
    assert!(error.contains("解不开"), "{error}");
    assert!(opened(&path).is_err());
}

/// 尺寸大得离谱的贴图不解，模型照样画。
#[test]
fn huge_pictures_are_left_out() {
    let folder = Folder::new("huge");
    let mut png = super::builder::picture(1, 1, [255; 4], image::ImageFormat::Png);
    png[16..24].copy_from_slice(&[0, 1, 0, 0, 0, 1, 0, 0]);
    let mut crc = 0xFFFF_FFFF_u32;
    for byte in &png[12..29] {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                crc >> 1 ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    png[29..33].copy_from_slice(&(!crc).to_be_bytes());
    let file = single(|file| {
        file.picture(&png, "image/png");
        file.json["materials"] =
            json!([{ "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } } }]);
        file.json["meshes"][0]["primitives"][0]["material"] = json!(0);
    });
    let (_, parts) = opened(&folder.put("a.glb", file.glb())).expect("open");
    assert!(parts[0].picture.is_none());
}

/// 不认得的格式和方法说清楚。
#[test]
fn unknown_requests_are_named() {
    let folder = Folder::new("unknown");
    let path = folder.put("a.blend", b"BLENDER");
    assert!(opened(&path).is_err_and(|error| error.contains("不认得")));
    assert_eq!(fields(&path), json!(null));
    assert!(call("model.close", &path, json!({})).is_err_and(|error| error.contains("model.close")));
}

/// 写着很多、占得很少的文件：读的时候就查个数，不等撑满内存或跑满时限。
#[test]
fn small_files_cannot_ask_for_much() {
    let folder = Folder::new("counts");
    let refused = |path: &std::path::Path| {
        let error = opened(path).err().expect("refused");
        assert!(error.contains("太多") || error.contains("太大"), "{error}");
        assert_eq!(fields(path)["polygonCount"], json!(null));
    };
    let mut ply =
        b"ply\nformat binary_little_endian 1.0\nelement vertex 40000000\nproperty uchar q\nend_header\n"
            .to_vec();
    ply.resize(ply.len() + 40_000_000, 0);
    refused(&folder.put("a.ply", ply));

    let parts = "<component objectid=\"1\"/>".repeat(100_001);
    let model = format!(
        "<model><resources><object id=\"1\"><mesh/></object><object id=\"2\"><components>{parts}\
         </components></object></resources><build><item objectid=\"2\"/></build></model>"
    );
    refused(&folder.put("a.3mf", zipped(&[("3D/3dmodel.model", &model)])));

    // 三万个节点都指着一个有一千个图元的网格。
    let file = single(|file| {
        let one = file.json["meshes"][0]["primitives"][0].clone();
        file.json["meshes"][0]["primitives"] = json!(vec![one; 1000]);
        file.json["nodes"] = json!(vec![json!({ "mesh": 0 }); 30_000]);
        file.json["scenes"] = json!([{ "nodes": (0..30_000).collect::<Vec<_>>() }]);
    });
    refused(&folder.put("a.glb", file.glb()));
}

/// 几百种材质指着同一张图：一样的并成一批，不一样的把图缩小，解开以后都放得下。
#[test]
fn shared_textures_stay_within_the_budget() {
    let folder = Folder::new("shared");
    for (name, tinted, count) in [("same.obj", false, 1), ("tinted.obj", true, 600)] {
        let picture = image::RgbImage::from_fn(1024, 1024, |x, y| {
            image::Rgb([x as u8, y as u8, (x / 4) as u8])
        });
        picture.save(folder.0.join("wood.png")).expect("save");
        let mut mtl = String::new();
        let mut obj = String::from("mtllib a.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\n");
        for at in 0..600 {
            let clear = if tinted {
                0.3 + at as f32 / 1000.0
            } else {
                1.0
            };
            mtl.push_str(&format!("newmtl m{at}\nd {clear}\nmap_Kd wood.png\n"));
            obj.push_str(&format!("usemtl m{at}\nf 1 2 3\n"));
        }
        folder.put("a.mtl", mtl);
        let (_, parts) = opened(&folder.put(name, obj)).expect("open");
        assert_eq!(parts.len(), count, "{name}");
        let held = parts.iter().filter_map(|part| part.picture.as_ref());
        let held = held.map(|picture| u64::from(picture.width) * u64::from(picture.height) * 4);
        assert!(held.sum::<u64>() <= 256 * 1024 * 1024, "{name}");
    }
}
