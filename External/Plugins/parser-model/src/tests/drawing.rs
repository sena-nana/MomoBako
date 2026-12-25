//! 缩略图和抽稀。

use image::RgbImage;
use serde_json::json;

use super::builder::{picture, single, Builder};
use super::{call, Folder};
use crate::math::Bounds;
use crate::model::{Facts, Material, Model, Vertex};

fn drawn(folder: &Folder, name: &str, bytes: &[u8], edge: u32) -> RgbImage {
    let path = folder.put(name, bytes);
    let output = folder.0.join("picture");
    let more = json!({ "maxEdge": edge, "outputPath": output });
    let reply = call("model.thumbnail", &path, more).expect("thumbnail");
    let bytes = std::fs::read(output).expect("picture");
    assert!(bytes.starts_with(b"\x89PNG"));
    let image = image::load_from_memory(&bytes).expect("png").into_rgb8();
    assert_eq!(
        reply,
        json!({ "width": image.width(), "height": image.height() })
    );
    assert_eq!(image.width().max(image.height()), edge);
    image
}

/// 和背景不一样的像素占的范围，左上和右下。
fn covered(image: &RgbImage) -> [u32; 4] {
    let back = |y: u32| image.get_pixel(0, y).0;
    let hit = image
        .enumerate_pixels()
        .filter(|(_, y, pixel)| pixel.0 != back(*y));
    hit.fold([u32::MAX, u32::MAX, 0, 0], |[l, t, r, b], (x, y, _)| {
        [l.min(x), t.min(y), r.max(x), b.max(y)]
    })
}

/// 背景从上到下渐变，模型居中、占八成；宽高比跟着模型，不会太瘦。
#[test]
fn the_model_fills_the_picture() {
    let folder = Folder::new("fills");
    let tall = b"v 0 0 0\nv 1 0 0\nv 0 9 0\nv 1 9 0\nv 0 9 1\nf 1 2 3\nf 2 4 3\nf 1 5 3\n";
    let image = drawn(&folder, "a.obj", tall, 200);
    assert_eq!((image.width(), image.height()), (160, 200));
    assert_eq!(image.get_pixel(0, 0).0, [0xF4, 0xF5, 0xF7]);
    assert_eq!(image.get_pixel(0, 199).0, [0xE3, 0xE6, 0xEB]);
    let [left, top, right, bottom] = covered(&image);
    assert!((158..=162).contains(&(bottom - top + 1)), "{top} {bottom}");
    assert!(
        (left as i32 - (159 - right) as i32).abs() <= 1,
        "{left} {right}"
    );
}

/// Z 朝上的转正；老 VRM 转过来看正面。
#[test]
fn models_stand_upright() {
    let folder = Folder::new("upright");
    // 沿 Z 立着的细长板。
    let mut stl = vec![b' '; 80];
    stl.extend(1_u32.to_le_bytes());
    stl.extend([0; 12]);
    for value in [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 9.0] {
        stl.extend(value.to_le_bytes());
    }
    stl.extend([0; 2]);
    let image = drawn(&folder, "a.stl", &stl, 100);
    assert!(image.height() > image.width());

    // 单面的板朝 +Z：普通的看得见，老 VRM 从背后看，看不见。
    let count = |old: bool| {
        let file = single(|file| {
            if old {
                file.json["extensions"] = json!({ "VRM": {} });
            }
        });
        covered(&drawn(&folder, "a.vrm", &file.glb(), 64))[2]
    };
    assert!(count(false) > 0);
    assert_eq!(count(true), 0);
}

/// 近的挡住远的，和放进去的次序无关；半透明的叠在上面；镂空的不挡。
#[test]
fn nearer_surfaces_win() {
    let folder = Folder::new("nearer");
    let shades = |near: serde_json::Value, near_first: bool| {
        let mut file = Builder::new();
        let square = |z: f32| {
            [
                [-1.0, -1.0, z],
                [1.0, -1.0, z],
                [1.0, 1.0, z],
                [-1.0, 1.0, z],
            ]
        };
        let (far, close) = (file.floats(&square(-0.1)), file.floats(&square(0.1)));
        let indices = file.shorts(&[0, 1, 2, 0, 2, 3]);
        let uv = file.floats(&[[0.0, 0.0]; 4]);
        let part = |position: usize, material: usize| {
            json!({ "attributes": { "POSITION": position, "TEXCOORD_0": uv },
                "indices": indices, "material": material })
        };
        let mut parts = vec![part(far, 0), part(close, 1)];
        if near_first {
            parts.reverse();
        }
        file.mesh(json!(parts));
        let empty = picture(4, 4, [0, 0, 255, 0], image::ImageFormat::Png);
        file.picture(&empty, "image/png");
        let red = json!({ "pbrMetallicRoughness": { "baseColorFactor": [1, 0, 0, 1] } });
        file.json["materials"] = json!([red, near]);
        let image = drawn(&folder, "a.glb", &file.glb(), 64);
        image.get_pixel(image.width() / 2, image.height() / 2).0
    };
    let blue = |alpha: f32| json!({ "alphaMode": "BLEND", "pbrMetallicRoughness": { "baseColorFactor": [0, 0, 1, alpha] } });
    for near_first in [false, true] {
        let [r, _, b] = shades(blue(1.0), near_first);
        assert!(b > 150 && r == 0, "{r} {b}");
        let [r, _, b] = shades(blue(0.5), near_first);
        assert!(b > 100 && r > 100, "{r} {b}");
        let holes = json!({ "alphaMode": "MASK",
            "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } } });
        let [r, _, b] = shades(holes, near_first);
        assert!(r > 150 && b == 0, "{r} {b}");
    }
}

/// 一个球：一圈圈的四边形。
fn ball(rings: u32, double_sided: bool, sides_unknown: bool) -> Model {
    let mut model = Model::new(Facts::default());
    model.sides_unknown = sides_unknown;
    model.materials.push(Material {
        double_sided,
        ..Material::default()
    });
    let part = model.part(0, false, false);
    let around = rings * 2;
    for ring in 0..=rings {
        for at in 0..=around {
            let down = std::f32::consts::PI * ring as f32 / rings as f32;
            let turn = std::f32::consts::TAU * at as f32 / around as f32;
            part.put(Vertex {
                position: [
                    down.sin() * turn.cos(),
                    down.cos(),
                    -down.sin() * turn.sin(),
                ],
                uv: [at as f32 / around as f32, ring as f32 / rings as f32],
                ..Vertex::default()
            });
        }
    }
    for ring in 0..rings {
        for at in 0..around {
            let a = ring * (around + 1) + at;
            let [b, c, d] = [a + 1, a + around + 1, a + around + 2];
            part.indices.extend([a, c, d, a, d, b]);
        }
    }
    model.finish().expect("ball")
}

/// 抽到上限以内又不浪费，形状和朝向还在；没超过的不动。
#[test]
fn dense_models_are_thinned() {
    let mut model = ball(150, false, false);
    let before = model.written();
    assert!(!model.prepare(before));
    let mut model = ball(150, false, false);
    assert!(model.prepare(20_000));
    let left = model.written();
    assert!((12_000..=20_000).contains(&left), "{left}");
    let part = &model.parts[0];
    let mut bounds = Bounds::EMPTY;
    for (position, normal) in part.positions.iter().zip(&part.normals) {
        bounds.put(*position);
        assert!(
            crate::math::dot(*position, *normal) > 0.8,
            "{position:?} {normal:?}"
        );
    }
    assert!(bounds
        .size()
        .expect("size")
        .iter()
        .all(|side| (1.96..=2.0).contains(side)));
}

/// 没说单双面的，写两份放不下时退回单面；明说双面的算两份再抽。
#[test]
fn unknown_sides_give_way_to_detail() {
    let mut unknown = ball(60, true, true);
    let single = unknown.written() / 2;
    assert!(!unknown.prepare(single));
    assert_eq!(unknown.written(), single);
    let mut stated = ball(60, true, false);
    assert!(stated.prepare(single));
    assert!(stated.written() <= single && stated.materials[0].double_sided);
}
