//! 模型先放进来、旁边的文件后到：只补当时说不出的那一项，补不了什么的不再读。

use super::builder::single;
use super::*;

/// 拿 `known` 当素材现有的元数据再问一遍，旁边的文件没断开就不该要求下次再问。
fn asked_again(path: &Path, known: &Value) -> Value {
    let mut request = batch_request([("模型/a", path)]);
    request.method = "metadata.defaults.batch".into();
    let entry = &mut request.payload["entries"][0];
    entry["extension"] = json!(path.extension().and_then(|text| text.to_str()));
    entry["metadata"] = known.clone();
    let answer = handle_call(request).expect("batch");
    assert_eq!(answer["unreadPaths"], json!([]));
    answer["defaultsByPath"]["模型/a"].clone()
}

fn with(known: &Value, more: &Value) -> Value {
    let mut known = known.clone();
    let fields = known.as_object_mut().expect("fields");
    fields.extend(more.as_object().expect("more").clone());
    known
}

const OBJ: &str = "mtllib a.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nusemtl 木头\nf 1 2 3\n";

/// OBJ 的贴图写在 MTL 里，MTL 后到时补上贴图数；用户清掉的别的字段不填回去。
#[test]
fn a_material_library_that_came_later_fills_the_textures() {
    let folder = Folder::new("later-mtl");
    let path = folder.put("a.obj", OBJ);
    let mut known = fields(&path);
    assert_eq!(
        (&known["materials"], &known["textures"]),
        (&json!(1), &json!(null))
    );
    assert_eq!(asked_again(&path, &known), json!(null), "还没有 MTL");
    folder.put("a.mtl", "newmtl 木头\nmap_Kd a.png\n");
    known.as_object_mut().expect("fields").remove("format");
    let more = asked_again(&path, &known);
    assert_eq!(more, json!({ "textures": 1 }));
    assert_eq!(asked_again(&path, &with(&known, &more)), json!(null));
}

/// 材质库都读到了、里面没有贴图的，和没有用到材质的，文件没变就不再读。
#[test]
fn an_obj_with_nothing_to_wait_for_is_not_read_again() {
    let folder = Folder::new("no-textures");
    folder.put("a.mtl", "newmtl 木头\nKd 1 0 0\n");
    let path = folder.put("a.obj", OBJ);
    let known = fields(&path);
    // 真要是重读了，会数出这张图。
    folder.put("a.mtl", "newmtl 木头\nmap_Kd a.png\n");
    assert_eq!(asked_again(&path, &known), json!(null));

    let plain = folder.put(
        "b.obj",
        "mtllib b.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n",
    );
    let known = fields(&plain);
    folder.put("b.mtl", "newmtl 木头\nmap_Kd a.png\n");
    assert_eq!(asked_again(&plain, &known), json!(null));
}

/// 斜着放的网格要读几何才量得出大小，`.bin` 后到时补上；数据都在自己里面的补不了什么。
#[test]
fn geometry_that_came_later_fills_the_dimensions() {
    let folder = Folder::new("later-bin");
    let tilted = || {
        single(|file| {
            file.json["nodes"] =
                json!([{ "mesh": 0, "rotation": [0.0, 0.0, 0.382_683, 0.923_88] }]);
        })
    };
    let (text, bytes) = tilted().beside("a.bin");
    let path = folder.put("a.gltf", text);
    let known = fields(&path);
    assert_eq!(
        (&known["polygonCount"], &known["dimensions"]),
        (&json!(1), &json!(null))
    );
    assert_eq!(asked_again(&path, &known), json!(null), "还没有 .bin");
    folder.put("a.bin", bytes);
    let more = asked_again(&path, &known);
    let filled = more.as_object().expect("补上");
    assert_eq!(filled.keys().collect::<Vec<_>>(), ["dimensions"]);
    assert_eq!(asked_again(&path, &with(&known, &more)), json!(null));

    // 大小量得出来却没有这一项的，是用户清掉的。
    let whole = folder.put("b.gltf", tilted().inline());
    let mut known = fields(&whole);
    assert!(known["dimensions"].is_string());
    known.as_object_mut().expect("fields").remove("dimensions");
    assert_eq!(asked_again(&whole, &known), json!(null));
}
