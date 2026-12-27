//! OBJ、STL、PLY 和 3MF 的写法。

use image::ImageFormat;
use serde_json::json;

use super::builder::{picture, zipped};
use super::{close, fields, opened, synced, Folder};
use crate::meta::dimensions;
use crate::model::{triangulate, Up};

/// 负序号、续行、凹多边形、带空格的贴图名、子文件夹里的 MTL 和国标码的材质名。
#[test]
fn obj_with_materials() {
    let folder = Folder::new("obj");
    let blue = picture(8, 8, [0, 0, 255, 255], ImageFormat::Png);
    folder.put("材质/tex/wood grain.png", &blue);
    folder.put(
        "材质/m.mtl",
        "newmtl wood\nKd 0 0 0\nmap_Kd -s 1 1 1 -bm 0.5 tex\\wood grain.png\nmap_Bump ..\\..\\x\\n.png\n\
         newmtl glass\nKd 1 1 1\nd 0.25\n",
    );
    let path = folder.put(
        "a.obj",
        "mtllib 材质/m.mtl\nv 0 0 0\nv 4 0 0\nv 4 4 0\nv 2 1 0\nv 0 4 0\nvt 0 0\nvt 1 0\nvt 0 0.25\n\
         usemtl wood\nf -5 -4 -3 \\\n -2 -1\nf 1/1 2/2 5/3\nusemtl glass\nf 1 2 3\nf 1 2 99\nf 1 2\n",
    );
    let (reply, parts) = opened(&path).expect("open");
    assert_eq!(
        (&reply["triangles"], &reply["vertices"]),
        (&json!(6), &json!(5))
    );
    assert_eq!(
        (&reply["materials"], &reply["metres"]),
        (&json!(2), &json!(null))
    );
    let found = folder.0.join("材质/tex/wood grain.png");
    assert_eq!(
        reply["textures"],
        json!([{ "name": "材质/tex/wood grain.png", "path": found }, { "name": "n.png", "missing": true }])
    );
    // 凹五边形三片加一个三角形，正反两份；画对了面积不会超出去。
    assert_eq!(parts[0].faces().len(), 8);
    assert!(parts.iter().all(|part| part.faces_agree()));
    let area = parts[0]
        .faces()
        .into_iter()
        .map(|[a, b, c]| crate::math::face(a, b, c)[2].abs() / 2.0);
    assert!((area.sum::<f32>() - 2.0 * (10.0 + 8.0)).abs() < 1e-3);
    assert_eq!(parts[0].color, [1.0; 4]);
    assert_eq!(
        parts[0].picture.as_ref().map(|picture| picture.width),
        Some(8)
    );
    assert!(parts[0].uvs.iter().any(|uv| close(*uv, [0.0, 0.75])));
    assert_eq!((parts[1].color[3], parts[1].see_through), (0.25, true));
    let fields = fields(&path);
    assert_eq!(
        (&fields["polygonCount"], &fields["textures"]),
        (&json!(6), &json!(2))
    );
    assert!(
        fields["unit"].is_null() && fields["dimensions"].is_null() && fields["title"].is_null()
    );

    let (name, _, _) = encoding_rs::GB18030.encode("newmtl 木头\nKd 1 0 0\n");
    folder.put("b.mtl", name);
    let (text, _, _) = encoding_rs::GB18030
        .encode("mtllib b.mtl\nusemtl 木头\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n");
    let (_, parts) = opened(&folder.put("b.obj", text)).expect("open");
    assert_eq!(parts[0].color, [1.0, 0.0, 0.0, 1.0]);
}

fn binary_stl(head: &[u8], triangles: &[[[f32; 3]; 3]]) -> Vec<u8> {
    let mut out = head.to_vec();
    out.resize(80, b' ');
    out.extend((triangles.len() as u32).to_le_bytes());
    for triangle in triangles {
        out.extend([0; 12]);
        out.extend(
            triangle
                .iter()
                .flatten()
                .flat_map(|value| value.to_le_bytes()),
        );
        out.extend([0; 2]);
    }
    out
}

/// 立方体的十二个三角形，正面朝外。
fn cube() -> Vec<[[f32; 3]; 3]> {
    let sides = [
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]],
        [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
    ];
    let mut out = Vec::new();
    for [normal, u, v] in sides {
        for sign in [1.0, -1.0] {
            let corner =
                |a: f32, b: f32| [0, 1, 2].map(|i| normal[i] * sign + u[i] * a * sign + v[i] * b);
            let four = [
                corner(-1.0, -1.0),
                corner(1.0, -1.0),
                corner(1.0, 1.0),
                corner(-1.0, 1.0),
            ];
            out.push([four[0], four[1], four[2]]);
            out.push([four[0], four[2], four[3]]);
        }
    }
    out
}

/// 二进制的以 `solid` 开头也认得出来；折角的法线不混在一起；两种写法数目一样。
#[test]
fn stl_text_and_binary() {
    let folder = Folder::new("stl");
    let mut text = String::from("solid vertex cube\n");
    for triangle in cube() {
        text.push_str("facet normal 0 0 0\nouter loop\n");
        for [x, y, z] in triangle {
            text.push_str(&format!("vertex {x} {y:e} {z}\n"));
        }
        text.push_str("endloop\nendfacet\n");
    }
    for bytes in [binary_stl(b"solid made by cad", &cube()), text.into_bytes()] {
        let path = folder.put("a.stl", bytes);
        let (reply, parts) = opened(&path).expect("open");
        assert_eq!(
            (&reply["triangles"], &reply["up"]),
            (&json!(12), &json!("z"))
        );
        assert_eq!(parts[0].faces().len(), 24);
        assert_eq!(parts[0].positions.len(), 48);
        assert!(parts[0].faces_agree());
        for normal in &parts[0].normals {
            assert!(normal.iter().any(|value| value.abs() > 0.999), "{normal:?}");
        }
        assert_eq!(
            fields(&path),
            json!({ "format": "STL", "polygonCount": 12, "vertexCount": 36 })
        );
    }
    // 尾巴被截掉的，画还在的那些。
    let whole = binary_stl(b"", &cube());
    let cut = folder.put("b.stl", &whole[..84 + 50 * 5 + 20]);
    assert_eq!(opened(&cut).expect("open").0["triangles"], 5);
}

/// 三种编码、四边形、顶点色和面里带的贴图坐标。
#[test]
fn ply_in_every_encoding() {
    let folder = Folder::new("ply");
    let head = |format: &str| {
        format!(
            "ply\nformat {format} 1.0\ncomment 随便写\nelement vertex 4\nproperty float x\n\
             property double y\nproperty float z\nproperty uchar red\nproperty uchar green\n\
             property uchar blue\nelement face 1\nproperty uchar flag\n\
             property list uchar int vertex_indices\nelement extra 1\nproperty list int short w\n\
             end_header\n"
        )
    };
    let square = [[0.0_f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let mut text = head("ascii").into_bytes();
    for [x, y] in square {
        text.extend(format!("{x} {y} 0 255 0 0\n").into_bytes());
    }
    text.extend(b"7 4 0 1 2 3\n2 5 6\n");
    let mut files = vec![text];
    for (name, little) in [("binary_little_endian", true), ("binary_big_endian", false)] {
        let mut out = head(name).into_bytes();
        let mut put = |bytes: &[u8]| {
            // 传进来的都是小端，大端的倒过来。
            let mut bytes = bytes.to_vec();
            if !little {
                bytes.reverse();
            }
            out.extend(bytes);
        };
        for [x, y] in square {
            put(&x.to_le_bytes());
            put(&f64::from(y).to_le_bytes());
            put(&0.0_f32.to_le_bytes());
            [255, 0, 0].iter().for_each(|value| put(&[*value]));
        }
        put(&[7]);
        put(&[4]);
        (0..4_i32).for_each(|index| put(&index.to_le_bytes()));
        put(&2_i32.to_le_bytes());
        put(&5_i16.to_le_bytes());
        put(&6_i16.to_le_bytes());
        files.push(out);
    }
    for bytes in files {
        let path = folder.put("a.ply", bytes);
        let (reply, parts) = opened(&path).expect("open");
        assert_eq!(
            (&reply["triangles"], &reply["vertices"]),
            (&json!(2), &json!(4))
        );
        assert_eq!(parts[0].faces().len(), 4);
        assert!(parts[0].faces_agree());
        let palette = parts[0].picture.as_ref().expect("palette");
        assert_eq!(&palette.pixels[..3], &[255, 0, 0]);
        assert_eq!(
            fields(&path),
            json!({ "format": "PLY", "polygonCount": 2, "vertexCount": 4 })
        );
    }

    folder.put("皮.jpg", picture(8, 8, [0, 0, 255, 255], ImageFormat::Jpeg));
    let path = folder.put(
        "b.ply",
        "ply\nformat ascii 1.0\ncomment TextureFile 皮.jpg\nelement vertex 3\nproperty float x\n\
         property float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_index\n\
         property list uchar float texcoord\nend_header\n0 0 0\n1 0 0\n0 1 0\n3 0 1 2 6 0 0 1 0 0 1\n",
    );
    let (reply, parts) = opened(&path).expect("open");
    assert_eq!(reply["textures"][0]["name"], "皮.jpg");
    assert!(parts[0].picture.is_some());
    assert!(parts[0].uvs.iter().any(|uv| close(*uv, [1.0, 1.0])));

    // 只有点的照样填资料，打不开时说清楚。
    let points = folder.put(
        "c.ply",
        "ply\nformat ascii 1.0\nelement vertex 1\nproperty float x\nproperty float y\n\
         property float z\nend_header\n1 2 3\n",
    );
    assert_eq!(fields(&points)["polygonCount"], 0);
    assert!(opened(&points).is_err_and(|error| error.contains("没有能画的面")));
}

const RELATIONS: &str = r#"<Relationships><Relationship Target="/3D/main.model"
    Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>"#;

fn mesh(attributes: &str) -> String {
    format!(
        r#"<object {attributes}><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/>
        <vertex x="0" y="1" z="0"/></vertices><triangles><triangle v1="0" v2="1" v3="2"/>
        </triangles></mesh></object>"#
    )
}

/// 零件的变换套起来算，镜像翻回绕向，单位、颜色、标题，放在别的文件里的零件。
#[test]
fn threemf_builds_and_colors() {
    let folder = Folder::new("3mf");
    let main = format!(
        r##"<?xml version="1.0"?><model unit="inch" xmlns:p="production">
        <metadata name="Title">齿轮 &amp; 轴</metadata><metadata name="LicenseTerms">CC0</metadata>
        <resources><m:colorgroup id="3"><m:color color="#00FF00"/></m:colorgroup>
        <basematerials id="1"><base name="a" displaycolor="#FF0000"/><base name="b" displaycolor="#0000FF80"/>
        </basematerials>{}{}
        <object id="7"><components><component objectid="5" transform="-1 0 0 0 1 0 0 0 1 0 0 0"/>
        <component objectid="6"/><component p:path="/3D/other.model" objectid="5"
         transform="1 0 0 0 1 0 0 0 1 0 0 4"/></components></object></resources>
        <build><item objectid="7" transform="2 0 0 0 2 0 0 0 2 10 0 0"/></build></model>"##,
        mesh(r#"id="5" pid="1" pindex="0""#),
        mesh(r#"id="6" pid="1" pindex="1""#),
    );
    let other = format!(
        "<model><resources>{}</resources></model>",
        mesh(r#"id="5""#)
    );
    let bytes = zipped(&[
        ("_rels/.rels", RELATIONS),
        ("3D/main.model", &main),
        ("3D/other.model", &other),
    ]);
    let path = folder.put("a.3mf", bytes);
    let (reply, parts) = opened(&path).expect("open");
    assert_eq!(
        (&reply["triangles"], &reply["materials"]),
        (&json!(3), &json!(2))
    );
    assert_eq!(
        (&reply["metres"], &reply["up"]),
        (&json!(0.0254), &json!("z"))
    );
    assert_eq!(reply["size"], json!([4.0, 2.0, 8.0]));
    let red = parts
        .iter()
        .find(|part| part.color == [1.0, 0.0, 0.0, 1.0])
        .expect("red");
    assert!(red
        .positions
        .iter()
        .any(|position| close(*position, [8.0, 0.0, 0.0])));
    assert!(
        red.normals
            .iter()
            .all(|normal| close(*normal, [0.0, 0.0, 1.0]))
            && red.faces_agree()
    );
    assert!(parts
        .iter()
        .any(|part| part.see_through && part.color[2] == 1.0));
    assert_eq!(
        fields(&path),
        json!({
            "title": "齿轮 & 轴", "license": "CC0", "format": "3MF", "polygonCount": 3,
            "vertexCount": 9, "materials": 2, "unit": "英寸", "dimensions": "10 × 5.1 × 20 厘米",
        })
    );
}

#[test]
fn dimensions_read_naturally() {
    let write = |size, up, metres| dimensions(size, up, metres);
    assert_eq!(write([0.77, 0.95, 0.85], Up::Y, 1.0), "77 × 85 × 95 厘米");
    assert_eq!(write([120.0, 5.0, 60.0], Up::Z, 0.001), "12 × 0.5 × 6 厘米");
    assert_eq!(write([3.0, 2.5, 0.25], Up::Y, 1.0), "3 × 0.25 × 2.5 米");
    assert_eq!(write([4.0, 2.0, 1.0], Up::Z, 0.001), "4 × 2 × 1 毫米");
}

/// 凹多边形、自己和自己相交的都切得出 n-2 片。
#[test]
fn polygons_are_cut_into_triangles() {
    let count = |points: &[[f32; 3]]| {
        let mut triangles = 0;
        triangulate(points, |_| triangles += 1);
        triangles
    };
    let flat = |points: &[[f32; 2]]| {
        points
            .iter()
            .map(|[x, y]| [*x, *y, 0.0])
            .collect::<Vec<_>>()
    };
    let star = (0..10).map(|at| {
        let (turn, far) = (at as f32 * 0.628, if at % 2 == 0 { 2.0 } else { 0.7 });
        [turn.cos() * far, turn.sin() * far]
    });
    assert_eq!(count(&flat(&star.collect::<Vec<_>>())), 8);
    assert_eq!(
        count(&flat(&[[0.0, 0.0], [1.0, 1.0], [1.0, 0.0], [0.0, 1.0]])),
        2
    );
    assert_eq!(count(&[[0.0; 3]; 6]), 4);
}

/// 旁边的材质没有权限读：和没有这个文件一样，模型自己的照样填，不用每次同步都再问。
#[cfg(unix)]
#[test]
fn a_material_that_may_not_be_read_counts_as_missing() {
    use std::os::unix::fs::PermissionsExt;
    let folder = Folder::new("denied-mtl");
    let mtl = folder.put("a.mtl", "newmtl a\nKd 1 0 0\n");
    std::fs::set_permissions(&mtl, std::fs::Permissions::from_mode(0)).expect("权限");
    if std::fs::read(&mtl).is_ok() {
        eprintln!("skipped: this user can read everything");
        return;
    }
    let text = "mtllib a.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nusemtl a\nf 1 2 3\n";
    let answer = synced(&folder.put("a.obj", text));
    assert_eq!(answer["defaultsByPath"]["模型/a"]["polygonCount"], 1);
    assert_eq!(answer["unreadPaths"], json!([]));
}

/// 旁边的材质断开了：模型自己的先填上，下次同步再读。
#[cfg(unix)]
#[test]
fn a_material_that_broke_off_is_read_again_later() {
    let folder = Folder::new("lost-mtl");
    let mtl = folder.0.join("a.mtl");
    std::os::unix::fs::symlink(&mtl, &mtl).expect("链接");
    let text = "mtllib a.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
    let answer = synced(&folder.put("a.obj", text));
    assert_eq!(answer["defaultsByPath"]["模型/a"]["polygonCount"], 1);
    assert_eq!(answer["unreadPaths"], json!(["模型/a"]));
}
