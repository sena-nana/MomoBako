//! 现造的文本 FBX：单位和朝向、材质和贴图、藏起来的和几档精细度、骨骼、写坏的。

use super::*;

/// 文本 FBX 的开头、场景设置、对象和连接。
fn fbx(settings: &str, objects: &str, links: &str) -> String {
    format!(
        "; FBX 7.5.0 project file\nFBXHeaderExtension: {{\n FBXVersion: 7500\n}}\n\
         GlobalSettings: {{\n Version: 1000\n Properties70: {{\n{settings}\n }}\n}}\n\
         Objects: {{\n{objects}\n}}\nConnections: {{\n{links}\n}}\n"
    )
}

/// 朝上的轴和一个单位多少厘米。
fn settings(z_up: bool, centimetres: f64) -> String {
    let (up, front, sign) = if z_up { (2, 1, -1) } else { (1, 2, 1) };
    [
        ("UpAxis", up),
        ("UpAxisSign", 1),
        ("FrontAxis", front),
        ("FrontAxisSign", sign),
        ("CoordAxis", 0),
        ("CoordAxisSign", 1),
    ]
    .iter()
    .map(|(name, value)| format!("P: \"{name}\", \"int\", \"Integer\", \"\",{value}\n"))
    .chain([format!(
        "P: \"UnitScaleFactor\", \"double\", \"Number\", \"\",{centimetres}"
    )])
    .collect()
}

/// 一块长方形，角按 `corners` 的次序逆时针；贴图坐标从左下角起绕一圈。
fn sheet(id: u32, corners: [[i32; 3]; 4]) -> String {
    let points = corners.concat();
    let points = points.iter().map(i32::to_string).collect::<Vec<_>>();
    format!(
        "Geometry: {id}, \"Geometry::\", \"Mesh\" {{\n\
         Vertices: *12 {{\n a: {}\n }}\n\
         PolygonVertexIndex: *4 {{\n a: 0,1,2,-4\n }}\n GeometryVersion: 124\n\
         LayerElementUV: 0 {{\n Version: 101\n Name: \"map1\"\n\
         MappingInformationType: \"ByPolygonVertex\"\n ReferenceInformationType: \"Direct\"\n\
         UV: *8 {{\n a: 0,0,1,0,1,1,0,1\n }}\n }}\n\
         LayerElementMaterial: 0 {{\n Version: 101\n Name: \"\"\n\
         MappingInformationType: \"AllSame\"\n ReferenceInformationType: \"IndexToDirect\"\n\
         Materials: *1 {{\n a: 0\n }}\n }}\n\
         Layer: 0 {{\n Version: 100\n\
         LayerElement: {{\n Type: \"LayerElementUV\"\n TypedIndex: 0\n }}\n\
         LayerElement: {{\n Type: \"LayerElementMaterial\"\n TypedIndex: 0\n }}\n }}\n}}\n",
        points.join(",")
    )
}

/// 朝着 +Z 的一块，宽 2 高 1。
fn front(id: u32) -> String {
    sheet(id, [[0, 0, 0], [2, 0, 0], [2, 1, 0], [0, 1, 0]])
}

fn node(id: u32, name: &str, kind: &str, properties: &str) -> String {
    format!(
        "Model: {id}, \"Model::{name}\", \"{kind}\" {{\n Version: 232\n\
         Properties70: {{\n{properties}\n }}\n}}\n"
    )
}

fn moved(x: i32, y: i32, z: i32) -> String {
    format!("P: \"Lcl Translation\", \"Lcl Translation\", \"\", \"A\",{x},{y},{z}\n")
}

fn material(id: u32, properties: &str) -> String {
    format!(
        "Material: {id}, \"Material::m\", \"\" {{\n Version: 102\n ShadingModel: \"lambert\"\n\
         Properties70: {{\n{properties}\n }}\n}}\n"
    )
}

fn texture(id: u32, name: &str) -> String {
    format!(
        "Texture: {id}, \"Texture::t\", \"\" {{\n Type: \"TextureVideoClip\"\n Version: 202\n\
         FileName: \"C:\\work\\{name}\"\n RelativeFilename: \"..\\..\\work\\{name}\"\n}}\n"
    )
}

/// `C: "OO"` 连接：前一个挂到后一个下面。
fn links(pairs: &[(u32, u32)]) -> String {
    let line = |(child, parent): &(u32, u32)| format!("C: \"OO\",{child},{parent}\n");
    pairs.iter().map(line).collect()
}

fn png(color: [u8; 4]) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(4, 4, image::Rgba(color))
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("png");
    out.into_inner()
}

/// 摆放、单位、材质颜色和贴图坐标；同一块网格放两处，镜像的那处绕向翻回来。
#[test]
fn meshes_land_where_the_file_puts_them() {
    let folder = Folder::new("fbx-place");
    let mirrored = moved(0, 5, 0) + "P: \"Lcl Scaling\", \"Lcl Scaling\", \"\", \"A\",-1,1,1\n";
    let objects = [
        front(10),
        node(20, "a", "Mesh", &moved(10, 0, 0)),
        node(21, "b", "Mesh", &mirrored),
        material(30, "P: \"DiffuseColor\", \"Color\", \"\", \"A\",1,0.5,0"),
    ]
    .concat();
    let links = links(&[(20, 0), (21, 0), (10, 20), (10, 21), (30, 20), (30, 21)]);
    let path = folder.put("a.fbx", fbx(&settings(false, 2.54), &objects, &links));
    let (reply, parts) = opened(&path).expect("open");
    assert_eq!(
        (&reply["triangles"], &reply["up"]),
        (&json!(4), &json!("y"))
    );
    assert!((reply["metres"].as_f64().expect("metres") - 0.0254).abs() < 1e-9);
    assert_eq!(parts.len(), 1);
    assert!(parts[0].faces_agree());
    let color = parts[0].color;
    assert!(close(color, [1.0, 0.214, 0.0, 1.0]), "{color:?}");
    for corner in [
        [10.0, 0.0, 0.0],
        [12.0, 1.0, 0.0],
        [0.0, 5.0, 0.0],
        [-2.0, 6.0, 0.0],
    ] {
        assert!(
            parts[0].positions.iter().any(|at| close(*at, corner)),
            "{corner:?}"
        );
    }
    // 左下角的贴图坐标在 glTF 里是 (0, 1)。
    let mut corners = parts[0].positions.iter().zip(&parts[0].uvs);
    let (_, uv) = corners
        .find(|(at, _)| close(**at, [10.0, 0.0, 0.0]))
        .expect("corner");
    assert!(close(*uv, [0.0, 1.0]), "{uv:?}");
    // 没有东西在动，也没有骨骼。
    let read = fields(&path);
    assert_eq!(
        (&read["format"], &read["unit"]),
        (&json!("FBX"), &json!("英寸"))
    );
    assert_eq!(
        (&read["polygonCount"], &read["vertexCount"]),
        (&json!(4), &json!(8))
    );
    assert_eq!(
        (&read["rigged"], &read["animations"]),
        (&json!(false), &json!(null))
    );
}

/// Z 朝上的换成 Y 朝上，大小跟着换。
#[test]
fn z_up_files_stand_up() {
    let folder = Folder::new("fbx-up");
    let upright = sheet(10, [[0, 0, 0], [20, 0, 0], [20, 0, 50], [0, 0, 50]]);
    let objects = upright + &node(20, "a", "Mesh", "");
    let file = fbx(&settings(true, 1.0), &objects, &links(&[(20, 0), (10, 20)]));
    let path = folder.put("a.fbx", file);
    let (reply, parts) = opened(&path).expect("open");
    let size: [f32; 3] = serde_json::from_value(reply["size"].clone()).expect("size");
    assert!(close(size, [20.0, 50.0, 0.0]), "{size:?}");
    let top = parts[0]
        .positions
        .iter()
        .map(|at| at[1])
        .fold(f32::MIN, f32::max);
    assert!((top - 50.0).abs() < 1e-3);
    // 正面朝着看的人。
    assert!(parts[0].normals.iter().any(|normal| normal[2] > 0.99));
    assert_eq!(fields(&path)["dimensions"], "20 × 0 × 50 厘米");
}

/// 藏起来的和它下面的不画，几档精细度只画最细的；全藏着时照样画。
#[test]
fn hidden_and_coarser_ones_are_left_out() {
    let folder = Folder::new("fbx-shown");
    let hide = "P: \"Visibility\", \"Visibility\", \"\", \"A\",0\n";
    let group =
        "NodeAttribute: 50, \"NodeAttribute::l\", \"LodGroup\" {\n TypeFlags: \"LodGroup\"\n}\n";
    let objects = [
        front(10),
        node(20, "seen", "Mesh", ""),
        node(21, "hidden", "Mesh", &(moved(100, 0, 0) + hide)),
        node(22, "below", "Mesh", ""),
        node(23, "levels", "LodGroup", ""),
        group.to_string(),
        node(25, "coarse", "Mesh", &moved(0, 200, 0)),
        sheet(11, [[0, 0, 0], [1, 0, 0], [1, 1, 0], [0, 1, 0]]),
        node(24, "fine", "Null", ""),
        node(28, "source", "Mesh", &(moved(0, 300, 0) + hide)),
        node(29, "source", "Mesh", ""),
        node(30, "source", "Mesh", ""),
        node(26, "left", "Mesh", &moved(0, 10, 0)),
        node(27, "right", "Mesh", &moved(1, 10, 0)),
    ]
    .concat();
    let pairs = [
        (20, 0),
        (21, 0),
        (22, 21),
        (23, 0),
        (50, 23),
        (24, 23),
        (25, 23),
        (10, 20),
        (10, 21),
        (10, 22),
        (10, 25),
        (26, 24),
        (27, 24),
        (11, 26),
        (11, 27),
        (28, 23),
        (29, 28),
        (30, 29),
        (10, 28),
        (10, 29),
        (10, 30),
    ];
    let path = folder.put(
        "a.fbx",
        fbx(&settings(false, 1.0), &objects, &links(&pairs)),
    );
    let (reply, parts) = opened(&path).expect("open");
    assert_eq!(reply["triangles"], 6);
    let far = parts[0]
        .positions
        .iter()
        .flatten()
        .fold(f32::MIN, |a, b| a.max(*b));
    assert!((far - 11.0).abs() < 1e-3, "{far}");
    let objects = front(10) + &node(20, "a", "Mesh", hide);
    let file = fbx(
        &settings(false, 1.0),
        &objects,
        &links(&[(20, 0), (10, 20)]),
    );
    let (reply, _) = opened(&folder.put("b.fbx", file)).expect("open");
    assert_eq!(reply["triangles"], 2);
}

/// Blender 的半透明材质：透明色里写的是基础色，不透明度看单独写的那个。
#[test]
fn see_through_materials_keep_their_opacity() {
    let folder = Folder::new("fbx-glass");
    let glass = "P: \"DiffuseColor\", \"Color\", \"\", \"A\",0,0,0\n\
        P: \"TransparentColor\", \"Color\", \"\", \"A\",0,0,0\n\
        P: \"TransparencyFactor\", \"Number\", \"\", \"A\",0.75\n\
        P: \"Opacity\", \"Number\", \"\", \"A\",0.25";
    let objects = [front(10), node(20, "a", "Mesh", ""), material(30, glass)].concat();
    let joined = links(&[(20, 0), (10, 20), (30, 20)]);
    let file = fbx(&settings(false, 1.0), &objects, &joined);
    let (_, parts) = opened(&folder.put("a.fbx", file)).expect("open");
    assert!(
        close(parts[0].color, [0.0, 0.0, 0.0, 0.25]),
        "{:?}",
        parts[0].color
    );
    assert!(parts[0].see_through);
}

/// 角特别多的面不会切到超时。
#[test]
fn huge_polygons_do_not_stall() {
    let folder = Folder::new("fbx-comb");
    let count = 200_000;
    // 一排又长又斜的平行锯齿，齿根排在一条线上。
    let mut points = String::from("0,-1000,0,");
    for at in 0..count {
        points += &format!(
            "{},{},0,",
            at + if at % 2 == 0 { 0 } else { 90_000 },
            (at % 2) * 90_000
        );
    }
    points += &format!("{count},-1000,0");
    let order = (0..=count)
        .map(|at| at.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let geometry = format!(
        "Geometry: 10, \"Geometry::\", \"Mesh\" {{\n Vertices: *{} {{\n a: {points}\n }}\n\
         PolygonVertexIndex: *{} {{\n a: {order},{}\n }}\n}}\n",
        (count + 2) * 3,
        count + 2,
        -(count + 2),
    );
    let objects = geometry + &node(20, "a", "Mesh", "");
    let file = fbx(
        &settings(false, 1.0),
        &objects,
        &links(&[(20, 0), (10, 20)]),
    );
    let path = folder.put("a.fbx", file);
    let begun = std::time::Instant::now();
    assert_eq!(fields(&path)["polygonCount"], count);
    assert!(begun.elapsed().as_secs() < 10, "{:?}", begun.elapsed());
}

/// 贴图：写着作者电脑上的路径，图在旁边的 `Textures` 里；包在文件里的直接用，接在同名的另一个上也算；找不到的写出名字。
#[test]
fn pictures_are_found_beside_the_model() {
    let folder = Folder::new("fbx-pictures");
    folder.put("Textures/木纹.png", png([200, 100, 50, 255]));
    let packed = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        png([0, 0, 255, 255]),
    );
    let video = format!(
        "Video: 60, \"Video::v\", \"Clip\" {{\n Type: \"Clip\"\n FileName: \"C:\\work\\in.png\"\n\
         RelativeFilename: \"in.png\"\n Content: ,\n  \"{packed}\"\n}}\n"
    );
    let black = "P: \"DiffuseColor\", \"Color\", \"\", \"A\",0,0,0";
    let objects = [
        front(10),
        node(20, "a", "Mesh", ""),
        node(21, "b", "Mesh", &moved(10, 0, 0)),
        node(22, "c", "Mesh", &moved(20, 0, 0)),
        material(30, black),
        material(31, black),
        material(32, black),
        texture(40, "木纹.png"),
        texture(41, "in.png"),
        texture(43, "in.png"),
        texture(42, "gone.png"),
        video,
    ]
    .concat();
    let mut joined = links(&[
        (20, 0),
        (21, 0),
        (22, 0),
        (10, 20),
        (10, 21),
        (10, 22),
        (30, 20),
        (31, 21),
        (32, 22),
        (60, 43),
    ]);
    for at in 0..3 {
        joined += &format!("C: \"OP\",{},{}, \"DiffuseColor\"\n", 40 + at, 30 + at);
    }
    let path = folder.put("a.fbx", fbx(&settings(false, 1.0), &objects, &joined));
    let (reply, parts) = opened(&path).expect("open");
    assert_eq!(reply["embeddedTextures"], 1);
    let listed = reply["textures"].as_array().expect("textures");
    assert_eq!(listed.len(), 2, "{listed:?}");
    let found = listed
        .iter()
        .find(|one| one["path"].is_string())
        .expect("found");
    assert_eq!(found["name"], "Textures/木纹.png");
    let lost = listed
        .iter()
        .find(|one| one["missing"] == true)
        .expect("lost");
    assert_eq!(lost["name"], "gone.png");
    let pictures = parts.iter().filter_map(|part| part.picture.as_ref());
    let mut blues = pictures
        .map(|picture| picture.pixels[2])
        .collect::<Vec<_>>();
    blues.sort();
    assert_eq!(blues, [50, 255]);
    // 贴图找不到、颜色又写成黑的，画成没上色的灰。
    let plain = parts
        .iter()
        .find(|part| part.picture.is_none())
        .expect("plain");
    assert!(plain.color[0] > 0.5);
    assert_eq!(fields(&path)["textures"], 3);
}

/// 跟着骨骼走的按骨头现在的位置画；有动画的写出名字，空的那段不算。
#[test]
fn skins_follow_their_bones() {
    let folder = Folder::new("fbx-skin");
    let still = "1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1";
    let bone =
        "NodeAttribute: 51, \"NodeAttribute::b\", \"LimbNode\" {\n TypeFlags: \"Skeleton\"\n}\n";
    let skin = format!(
        "Deformer: 70, \"Deformer::\", \"Skin\" {{\n Version: 101\n}}\n\
         Deformer: 71, \"SubDeformer::\", \"Cluster\" {{\n Version: 100\n\
         Indexes: *4 {{\n a: 0,1,2,3\n }}\n Weights: *4 {{\n a: 1,1,1,1\n }}\n\
         Transform: *16 {{\n a: {still}\n }}\n TransformLink: *16 {{\n a: {still}\n }}\n}}\n"
    );
    let key = "KeyVer: 4009\n KeyTime: *2 {\n a: 0,46186158000\n }\n KeyValueFloat: *2 {\n a: 0,5\n }\n\
        KeyAttrFlags: *1 {\n a: 24840\n }\n KeyAttrDataFloat: *4 {\n a: 0,0,0,0\n }\n KeyAttrRefCount: *1 {\n a: 2\n }\n";
    let moves = format!(
        "AnimationStack: 80, \"AnimStack::走路\", \"\" {{\n}}\n\
         AnimationStack: 81, \"AnimStack::Take 001\", \"\" {{\n}}\n\
         AnimationLayer: 82, \"AnimLayer::l\", \"\" {{\n}}\n\
         AnimationCurveNode: 83, \"AnimCurveNode::T\", \"\" {{\n}}\n\
         AnimationCurve: 84, \"AnimCurve::\", \"\" {{\n {key}}}\n"
    );
    let objects = [
        front(10),
        node(20, "a", "Mesh", ""),
        node(21, "bone", "LimbNode", &moved(0, 7, 0)),
        bone.to_string(),
        skin,
        moves.clone(),
    ]
    .concat();
    let animated = "C: \"OP\",83,21, \"Lcl Translation\"\nC: \"OP\",84,83, \"d|X\"\n";
    let pairs = [
        (20, 0),
        (21, 0),
        (51, 21),
        (10, 20),
        (70, 10),
        (71, 70),
        (21, 71),
        (82, 80),
        (83, 82),
    ];
    let joined = links(&pairs) + animated;
    let path = folder.put("a.fbx", fbx(&settings(false, 1.0), &objects, &joined));
    let (_, parts) = opened(&path).expect("open");
    let low = parts[0]
        .positions
        .iter()
        .map(|at| at[1])
        .fold(f32::MAX, f32::min);
    assert!((low - 7.0).abs() < 1e-3, "{low}");
    let read = fields(&path);
    assert_eq!(
        (&read["rigged"], &read["animations"]),
        (&json!(true), &json!(["走路"]))
    );

    // 只有动作、没有模型的文件：资料照样有，打开时说清楚。
    let objects = [node(21, "bone", "LimbNode", ""), bone.to_string(), moves].concat();
    let joined = links(&[(21, 0), (51, 21), (82, 80), (83, 82)]) + animated;
    let path = folder.put("b.fbx", fbx(&settings(false, 1.0), &objects, &joined));
    let error = opened(&path).err().expect("refused");
    assert!(error.contains("只有骨骼和动画"), "{error}");
    let read = fields(&path);
    assert_eq!(
        (&read["polygonCount"], &read["animations"]),
        (&json!(0), &json!(["走路"]))
    );
}

/// 不是 FBX、截断的和太老的说清楚，不中断。
#[test]
fn broken_files_say_why() {
    let folder = Folder::new("fbx-broken");
    let refused =
        |name: &str, bytes: &[u8]| opened(&folder.put(name, bytes)).err().expect("refused");
    assert!(refused("a.fbx", b"hello").contains("不是 FBX"));
    assert!(refused("b.fbx", b"").contains("不是 FBX"));
    let mut binary = b"Kaydara FBX Binary  \0\x1a\0".to_vec();
    binary.extend(7400_u32.to_le_bytes());
    assert!(!refused("c.fbx", &binary).is_empty());
    let whole = fbx(&settings(false, 1.0), &front(10), "");
    for cut in (0..whole.len()).step_by(97) {
        if whole.is_char_boundary(cut) {
            let _ = opened(&folder.put("d.fbx", &whole[..cut]));
        }
    }
}
