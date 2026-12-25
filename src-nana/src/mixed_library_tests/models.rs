//! 混放验收里 3D 模型的那一半：一个 GLB、一个带贴图的 OBJ、一个 STL，旁边是用了 Draco 压缩的 glTF 和打不开的 FBX。

use std::fs;
use std::path::Path;

use super::{FIXTURES, Library, library_kind, names};
use crate::backend::services::mutsuki_host::UpAxis;
use crate::backend::services::repository::{
    EntryScope, FacetRequest, FileReadRequest, GroupRequest, SmartFolderFilter,
};
use crate::model_view::LoadedModel;

const FOLDER: &str = "模型";
const CHAIR: &str = "模型/椅子.glb";
const CARD: &str = "模型/卡片.obj";
const PLATE: &str = "模型/垫片.stl";
const DRACO: &str = "模型/压缩.gltf";
const FBX: &str = "模型/城堡.fbx";
const PICTURE: &str = "模型/木纹.png";

pub(super) fn write_samples(root: &Path) {
    fs::create_dir_all(root.join(FOLDER)).expect("建文件夹");
    let write = |path: &str, bytes: &[u8]| fs::write(root.join(path), bytes).expect("写模型");
    fs::copy(format!("{FIXTURES}/chair.glb"), root.join(CHAIR)).expect("放椅子");
    write(
        CARD,
        "mtllib 卡片.mtl\nusemtl wood\nv 0 0 0\nv 4 0 0\nv 4 3 0\nv 0 3 0\n\
        vt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nf 1/1 2/2 3/3 4/4\n"
            .as_bytes(),
    );
    write(
        "模型/卡片.mtl",
        "newmtl wood\nKd 1 1 1\nmap_Kd 木纹.png\nmap_Bump 凹凸.png\n".as_bytes(),
    );
    image::RgbImage::from_pixel(16, 16, image::Rgb([200, 60, 40]))
        .save(root.join(PICTURE))
        .expect("写贴图");
    let corner = |x: f32, y: f32| format!("vertex {x} {y} 0\n");
    let facet = [(0.0, 0.0), (20.0, 0.0), (0.0, 10.0)].map(|(x, y)| corner(x, y));
    write(
        PLATE,
        format!(
            "solid plate\nfacet normal 0 0 1\nouter loop\n{}endloop\nendfacet\nendsolid plate\n",
            facet.concat()
        )
        .as_bytes(),
    );
    write(
        DRACO,
        br#"{"asset":{"version":"2.0"},"extensionsUsed":["KHR_draco_mesh_compression"],
        "extensionsRequired":["KHR_draco_mesh_compression"],"meshes":[{"primitives":[{"attributes":{},
        "extensions":{"KHR_draco_mesh_compression":{"bufferView":0,"attributes":{}}}}]}]}"#,
    );
    write(FBX, b"Kaydara FBX Binary  \0");
}

pub(super) fn check(library: &Library) {
    let query = &library.services.repository_query;
    let repo_id = library.repo_id.clone();
    let listed = library.entries(FOLDER);

    // 1 识别：打不开的也认得，贴图还是图片。
    for path in [CHAIR, CARD, PLATE, DRACO, FBX] {
        let kind = listed[path].asset_kind.as_deref();
        assert_eq!(kind, Some("model3d"), "{path}");
    }
    assert_eq!(listed[PICTURE].asset_kind.as_deref(), Some("image"));

    // 2 缩略图：浅底上看得见东西；打不开的没有。
    for path in [CHAIR, CARD, PLATE] {
        let made = library.thumbnail(path);
        let made = made.unwrap_or_else(|| panic!("{path} 没有缩略图"));
        let drawn = image::open(made).expect("读得出").to_rgb8();
        let ground = *drawn.get_pixel(0, 0);
        let away = |dot: &&image::Rgb<u8>| dot.0[0].abs_diff(ground.0[0]) > 24;
        let solid = drawn.pixels().filter(away).count();
        let all = (drawn.width() * drawn.height()) as usize;
        assert!(solid > all / 50, "{path} {solid}/{all}");
    }
    for path in [DRACO, FBX] {
        assert!(library.thumbnail(path).is_none(), "{path}");
    }

    // 3 信息：放进来就有。
    let chair = &listed[CHAIR].metadata;
    assert_eq!(chair["polygonCount"].as_u64(), Some(132));
    assert_eq!(chair["materials"].as_u64(), Some(2));
    assert_eq!(chair["format"], "glTF 2.0");
    assert_eq!(chair["rigged"], false);
    assert!(
        chair["dimensions"]
            .as_str()
            .is_some_and(|text| text.contains("厘米"))
    );
    assert_eq!(listed[CARD].metadata["polygonCount"].as_u64(), Some(2));

    // 4 视图和筛选：用 `library-model3d` 清单里声明的那些。
    let declared = library_kind("library-model3d");
    let scope = || EntryScope {
        repo_id: repo_id.clone(),
        filter: SmartFolderFilter {
            asset_kinds: Some(vec!["model3d".into()]),
            ..Default::default()
        },
        extensions: None,
    };
    let views = declared["views"].as_array().expect("声明的视图");
    let found = query.load_groups(GroupRequest {
        scope: scope(),
        group_by: names(&views[0]["groupBy"]),
        ..Default::default()
    });
    let groups = found.expect("格式视图").groups;
    assert!(groups.iter().any(|group| group.label == "glTF 2.0"));
    let facets = query
        .load_facets(FacetRequest {
            scope: scope(),
            fields: names(&declared["facets"]),
            limit: None,
        })
        .expect("筛选项");
    let formats = facets.facets.iter().find(|facet| facet.key == "format");
    assert!(formats.is_some_and(|facet| facet.values.len() >= 3));

    // 5 预览：宿主读得出网格；贴图指到资源库里的素材，少的说出来；打不开的说明原因。
    let open = |path: &str| {
        let request = FileReadRequest {
            repo_id: repo_id.clone(),
            path: path.into(),
        };
        query.open_model(request, false)
    };
    for (path, triangles, up) in [
        (CHAIR, 132, UpAxis::Y),
        (CARD, 2, UpAxis::Y),
        (PLATE, 1, UpAxis::Z),
    ] {
        let opened = open(path).unwrap_or_else(|error| panic!("{path} {error}"));
        assert_eq!(
            (opened.info.triangles as u64, opened.info.up),
            (triangles, up),
            "{path}"
        );
        LoadedModel::read(opened).expect("宿主画得出");
    }
    let card = open(CARD).expect("打开").info.textures;
    let wood = card.iter().find(|one| !one.missing).expect("有贴图");
    assert_eq!(wood.path.as_deref(), Some(PICTURE));
    assert_eq!(wood.asset_id, listed[PICTURE].asset_id);
    assert!(
        card.iter()
            .any(|one| one.missing && one.name.contains("凹凸"))
    );
    let reason = open(DRACO).expect_err("压缩过的打不开");
    assert!(reason.contains("Draco"), "{reason}");
    // 6 进度不适用。
}
