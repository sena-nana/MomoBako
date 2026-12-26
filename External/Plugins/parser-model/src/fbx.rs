//! FBX。文件由 `ufbx` 解开（二进制、文本、新旧版本都认），这里换成按材质分好的三角形。
//!
//! 坐标统一换成 Y 朝上、右手，单位照文件写的。有骨骼和形变的按文件里存的那个姿势摆好，动画只数不放。

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use image::ImageFormat;
use ufbx::{
    CoordinateAxes, ErrorType, FileFormat, LoadOpts, MirrorAxis, ProgressCb, ProgressResult,
};

use crate::files::{self, Folder, MAX_BYTES, MAX_PICTURE_BYTES};
use crate::math::{to_linear, unit, Affine, V2, V3};
use crate::model::{is_position, Facts, Material, Model, Part, Texture, Up, Vertex, TOO_BIG};
use crate::picture::{self, Alpha, Job};

/// 解文件最多这么久，宿主单次调用限 30 秒，还要留时间换算和写出来。
const PARSE_TIME: Duration = Duration::from_secs(15);
/// 解开以后和解的过程中各最多占这么多内存：压缩过的数据能胀到几百倍。
const MAX_HELD: usize = 2 * 1024 * 1024 * 1024;
/// 贴图常放在模型旁边的这些文件夹里，文件里写的却是作者电脑上的路径。
const PICTURE_FOLDERS: [&str; 7] = [
    "textures",
    "texture",
    "tex",
    "maps",
    "materials",
    "images",
    "sourceimages",
];
/// 找一样的顶点时一个点上最多看这么多个：几十万个面挤在一个点上时不会慢成平方。
const MOST_LINKS: usize = 64;
/// 链表的末尾。
const NONE: u32 = u32::MAX;

/// 读 FBX。`edge` 是贴图的长边，没有时不解贴图、只为了量大小和数数，里面没有面也不算错。
pub fn read(path: &Path, edge: Option<u32>, deadline: Instant) -> Result<Model, String> {
    let bytes = files::read(path, MAX_BYTES)?;
    let scene = parse(&bytes)?;
    drop(bytes);
    let folder = Pictures::of(path);
    let shown = shown(&scene);
    let mut model = Model::new(facts(&scene, &shown, &folder));
    model.sides_unknown = true;
    let looks = materials(&scene, &mut model);
    for node in &shown {
        place(node, &looks, &mut model)?;
    }
    let empty = model.parts.iter().all(|part| part.indices.is_empty());
    let Some(edge) = edge else {
        return if empty { Ok(model) } else { model.finish() };
    };
    if empty && !scene.nurbs_surfaces.is_empty() {
        return Err("里面是 NURBS 曲面，画不了，导出时换成多边形就能看".into());
    }
    if empty && !scene.bones.is_empty() {
        return Err("里面只有骨骼和动画，没有能画的面".into());
    }
    load_pictures(&looks, &folder, &mut model, edge, deadline);
    model.finish()
}

fn parse(bytes: &[u8]) -> Result<ufbx::SceneRoot, String> {
    let until = Instant::now() + PARSE_TIME;
    let watch = move |_: &ufbx::Progress| {
        if Instant::now() > until {
            ProgressResult::Cancel
        } else {
            ProgressResult::Continue
        }
    };
    let mut options = LoadOpts {
        evaluate_skinning: true,
        target_axes: CoordinateAxes::right_handed_y_up(),
        handedness_conversion_axis: MirrorAxis::X,
        progress_cb: ProgressCb::Ref(&watch),
        ..LoadOpts::default()
    };
    options.temp_allocator.memory_limit = MAX_HELD;
    options.result_allocator.memory_limit = MAX_HELD;
    let scene = ufbx::load_memory(bytes, options).map_err(|error| match error.type_ {
        ErrorType::MemoryLimit | ErrorType::AllocationLimit | ErrorType::OutOfMemory => {
            TOO_BIG.into()
        }
        ErrorType::Cancelled => "模型太大，读得太久".into(),
        ErrorType::UnsupportedVersion => "这个版本的 FBX 太老，打不开".into(),
        ErrorType::UnrecognizedFileFormat | ErrorType::EmptyFile => "不是 FBX 文件".into(),
        ErrorType::TruncatedFile => "文件不完整".into(),
        _ => format!("文件内容不对（{}）", &*error.description),
    })?;
    // 它还读得了 OBJ，那种有自己的读法。
    if scene.metadata.file_format != FileFormat::Fbx {
        return Err("不是 FBX 文件".into());
    }
    Ok(scene)
}

/// 要画的节点：带网格的，去掉藏起来的，几档精细度只留最细的一档。全都藏着时照样都画。
fn shown(scene: &ufbx::Scene) -> Vec<&ufbx::Node> {
    let mut hidden = vec![false; scene.nodes.len()];
    let mut coarse = vec![false; scene.nodes.len()];
    // 上一级总排在前面。
    for node in scene.nodes.iter() {
        let at = node.element.typed_id as usize;
        let above = |marks: &[bool]| {
            let parent = node.parent.as_ref();
            parent.is_some_and(|parent| marks[parent.element.typed_id as usize])
        };
        hidden[at] = !node.visible || above(&hidden);
        coarse[at] = coarse[at] || above(&coarse);
        if node.attrib_type == ufbx::ElementType::LodGroup {
            for child in node.children.iter().skip(1) {
                coarse[child.element.typed_id as usize] = true;
            }
        }
    }
    let drawn = |hides: bool| {
        let nodes = scene.nodes.iter().map(|node| &**node).filter(|node| {
            let at = node.element.typed_id as usize;
            let mesh = node.mesh.as_ref();
            mesh.is_some_and(|mesh| mesh.num_triangles > 0) && !coarse[at] && !(hides && hidden[at])
        });
        nodes.collect::<Vec<_>>()
    };
    let seen = drawn(true);
    if seen.is_empty() {
        drawn(false)
    } else {
        seen
    }
}

fn facts(scene: &ufbx::Scene, shown: &[&ufbx::Node], folder: &Pictures) -> Facts {
    let mut facts = Facts {
        materials: scene.materials.len(),
        rigged: Some(!scene.bones.is_empty() || !scene.skin_deformers.is_empty()),
        up: Up::Y,
        ..Facts::default()
    };
    for mesh in shown.iter().filter_map(|node| node.mesh.as_ref()) {
        facts.triangles += mesh.num_triangles as u64;
        facts.vertices += mesh.num_vertices as u64;
    }
    for file in scene.texture_files.iter() {
        if file.content.is_empty() {
            facts.textures.push(folder.find(&[
                &file.raw_relative_filename,
                &file.raw_filename,
                &file.raw_absolute_filename,
            ]));
        } else {
            facts.embedded_textures += 1;
        }
    }
    // 很多软件总会写一段空的「Take 001」，有东西在动的才算。
    let moves = |stack: &&ufbx::Ref<ufbx::AnimStack>| {
        let mut values = stack
            .layers
            .iter()
            .flat_map(|layer| layer.anim_values.iter());
        values.any(|value| {
            let mut curves = value.curves.iter().flatten();
            curves.any(|curve| curve.keyframes.len() > 1)
        })
    };
    for stack in scene.anim_stacks.iter().filter(moves) {
        facts.animation_count += 1;
        if !stack.element.name.is_empty() {
            facts.animations.push(stack.element.name.to_string());
        }
    }
    let metres = scene.settings.unit_meters;
    if metres.is_finite() && metres > 0.0 {
        facts.metres = Some(metres);
        let known = [
            (1.0, "米"),
            (0.01, "厘米"),
            (0.001, "毫米"),
            (0.0254, "英寸"),
            (0.3048, "英尺"),
        ];
        let named = known
            .iter()
            .find(|(size, _)| (metres / size - 1.0).abs() < 1e-4);
        facts.unit = named.map_or("", |(_, unit)| unit);
    }
    facts
}

/// 一种材质用哪张贴图、怎么用它的透明。
struct Look<'a> {
    texture: Option<&'a ufbx::Texture>,
    alpha: Alpha,
}

/// 文件里的材质依次排好，最后多一种给没有材质的面。
fn materials<'a>(scene: &'a ufbx::Scene, model: &mut Model) -> Vec<Look<'a>> {
    let mut looks = Vec::new();
    for material in scene.materials.iter() {
        let texture = image_of(&material.pbr.base_color).or(image_of(&material.fbx.diffuse_color));
        let cut = [
            &material.pbr.opacity,
            &material.fbx.transparency_color,
            &material.fbx.transparency_factor,
        ];
        let own_cut = texture.is_some_and(|texture| {
            let mut others = cut.iter().filter_map(|map| image_of(map));
            others.any(|other| other.file_index == texture.file_index)
        });
        let opacity = opacity(material);
        let alpha = if own_cut || opacity < 1.0 {
            Alpha::Blended
        } else {
            Alpha::Ignored
        };
        looks.push(Look { texture, alpha });
        let color = color(material, texture.is_some());
        model.materials.push(Material {
            color: [color[0], color[1], color[2], opacity],
            picture: None,
            double_sided: true,
            see_through: alpha != Alpha::Ignored,
        });
    }
    looks.push(Look {
        texture: None,
        alpha: Alpha::Ignored,
    });
    model.materials.push(Material {
        color: Material::PLAIN,
        double_sided: true,
        ..Material::default()
    });
    looks
}

/// 接在这一项上的图片文件；好几层叠着的取第一张。
fn image_of(map: &ufbx::MaterialMap) -> Option<&ufbx::Texture> {
    let texture = map.texture.as_ref().filter(|_| map.texture_enabled)?;
    if texture.has_file {
        return Some(texture);
    }
    texture
        .file_textures
        .iter()
        .find(|file| file.has_file)
        .map(|file| &**file)
}

/// 线性的基础色。接着贴图的材质里颜色常常写成黑的，贴图找不到时当没写。
fn color(material: &ufbx::Material, textured: bool) -> V3 {
    let plain = [0, 1, 2].map(|channel| Material::PLAIN[channel]);
    let (color, factor) = if material.pbr.base_color.has_value {
        (&material.pbr.base_color, &material.pbr.base_factor)
    } else {
        (&material.fbx.diffuse_color, &material.fbx.diffuse_factor)
    };
    if !color.has_value {
        return plain;
    }
    let by = if factor.has_value {
        factor.value_vec4.x
    } else {
        1.0
    };
    let value = color.value_vec4;
    let color = [value.x, value.y, value.z].map(|value| (value * by).clamp(0.0, 1.0) as f32);
    if !color.iter().all(|value| value.is_finite()) || (textured && color == [0.0; 3]) {
        return plain;
    }
    color.map(to_linear)
}

/// 不透明度。算出来全透明的多半是导出软件把意思弄反了，照不透明画。
fn opacity(material: &ufbx::Material) -> f32 {
    let opacity = &material.pbr.opacity;
    let (color, factor) = (
        &material.fbx.transparency_color,
        &material.fbx.transparency_factor,
    );
    let value = if opacity.has_value {
        opacity.value_vec4.x
    } else if color.has_value {
        let by = if factor.has_value {
            factor.value_vec4.x
        } else {
            1.0
        };
        let value = color.value_vec4;
        1.0 - (value.x + value.y + value.z) / 3.0 * by
    } else {
        1.0
    };
    if value > 0.0 && value < 1.0 {
        value as f32
    } else {
        1.0
    }
}

/// 一个节点上的网格摆到场景里。
///
/// 位置、法线、贴图坐标和颜色在 FBX 里各有各的序号，同一个点在不同的面上可以不一样。
/// 每个点挂一条链，串着用它放过的顶点，几样都相同的就共用。
fn place(node: &ufbx::Node, looks: &[Look], model: &mut Model) -> Result<(), String> {
    let Some(mesh) = node.mesh.as_ref() else {
        return Ok(());
    };
    let vertices = mesh.num_indices.max(mesh.num_vertices);
    model.reserve(vertices, mesh.num_triangles.max(mesh.num_faces))?;
    let whole = affine(&node.geometry_to_world);
    if !whole.is_finite() {
        eprintln!("fbx mesh skipped, its transform is not finite");
        return Ok(());
    }
    // 跟着骨骼动过的已经在场景里的位置上了。
    let to_world = if mesh.skinned_is_local {
        whole
    } else {
        Affine::IDENTITY
    };
    let (points, normals) = (&mesh.skinned_position, &mesh.skinned_normal);
    let for_normals = to_world.for_normals();
    let flipped = to_world.mirrored();
    let mut heads = vec![NONE; mesh.num_vertices];
    // 放过的顶点：在哪种材质里、第几个、同一个点上的下一个。
    let mut links = Vec::<(u32, u32, u32)>::new();
    let mut cut = vec![0_u32; mesh.max_face_triangles * 3];
    let slots = slots(node, mesh, looks);
    let bare = slots.last().ok_or("材质不对")?;
    for (at, face) in mesh.faces.iter().enumerate() {
        if face.num_indices < 3 {
            continue;
        }
        let slot = mesh.face_material.get(at).copied();
        let slot = slot.and_then(|slot| slots[..slots.len() - 1].get(slot as usize));
        let slot = slot.unwrap_or(bare);
        let part = model.part(slot.material, normals.exists, mesh.vertex_color.exists);
        let count = ufbx::triangulate_face(&mut cut, mesh, *face) as usize;
        for corners in cut[..count * 3].chunks_exact(3) {
            let mut placed = [NONE; 3];
            for (placed, corner) in placed.iter_mut().zip(corners) {
                let corner = *corner as usize;
                let vertex = Vertex {
                    position: to_world.point(triple(points, corner).unwrap_or([f32::NAN; 3])),
                    normal: normals
                        .exists
                        .then(|| for_normals.vector(triple(normals, corner).unwrap_or_default())),
                    uv: slot.uv(corner),
                    color: mesh.vertex_color.exists.then(|| tint(mesh, corner)),
                };
                if !is_position(vertex.position) {
                    break;
                }
                let Some(head) = mesh
                    .vertex_indices
                    .get(corner)
                    .and_then(|point| heads.get_mut(*point as usize))
                else {
                    break;
                };
                *placed = put(part, slot.material as u32, vertex, head, &mut links);
            }
            let [a, b, c] = placed;
            if placed.contains(&NONE) {
                continue;
            }
            let ordered = if flipped { [a, c, b] } else { [a, b, c] };
            part.indices.extend_from_slice(&ordered);
        }
    }
    Ok(())
}

/// 找一样的顶点，没有就放一个新的。
fn put(
    part: &mut Part,
    material: u32,
    vertex: Vertex,
    head: &mut u32,
    links: &mut Vec<(u32, u32, u32)>,
) -> u32 {
    let normal = vertex.normal.map(|normal| unit(normal).unwrap_or_default());
    let mut next = *head;
    for _ in 0..MOST_LINKS {
        let Some((owner, at, after)) = links.get(next as usize) else {
            break;
        };
        let same = *at as usize;
        if *owner == material
            && part.uvs[same] == vertex.uv
            && part.normals.get(same).copied() == normal
            && part.colors.get(same).copied() == vertex.color
        {
            return *at;
        }
        next = *after;
    }
    let at = part.put(vertex);
    links.push((material, at, *head));
    *head = links.len() as u32 - 1;
    at
}

/// 网格里第几种材质落到模型的哪一种，贴图坐标从哪一套来、怎么挪。
struct Slot<'a> {
    material: usize,
    uvs: Option<&'a ufbx::VertexVec2>,
    turn: Option<ufbx::Matrix>,
}

impl Slot<'_> {
    /// FBX 的贴图坐标从左下角算，glTF 从左上角算。
    fn uv(&self, corner: usize) -> V2 {
        let value = self.uvs.and_then(|uvs| {
            let at = *uvs.indices.get(corner)?;
            uvs.values.get(at as usize)
        });
        let Some(value) = value else {
            return [0.0; 2];
        };
        let (mut u, mut v) = (value.x, value.y);
        if let Some(turn) = &self.turn {
            (u, v) = (
                turn.m00 * u + turn.m01 * v + turn.m03,
                turn.m10 * u + turn.m11 * v + turn.m13,
            );
        }
        [u as f32, (1.0 - v) as f32]
    }
}

/// 这个节点上的网格用的材质，最后一种给没有材质的面。同一个网格放在几个节点上时材质可以各不相同。
fn slots<'a>(node: &'a ufbx::Node, mesh: &'a ufbx::Mesh, looks: &[Look]) -> Vec<Slot<'a>> {
    let first = mesh.vertex_uv.exists.then_some(&mesh.vertex_uv);
    let count = node.materials.len().max(mesh.materials.len());
    let named = (0..count).map(|at| {
        let own = node.materials.get(at).or(mesh.materials.get(at));
        let material = own.map_or(looks.len() - 1, |own| own.element.typed_id as usize);
        let texture = looks[material].texture;
        let set = texture.filter(|texture| !texture.uv_set.is_empty());
        let set = set.and_then(|texture| {
            let mut sets = mesh.uv_sets.iter();
            sets.find(|set| *set.name == *texture.uv_set)
        });
        Slot {
            material,
            uvs: set.map(|set| &set.vertex_uv).or(first),
            turn: texture
                .filter(|texture| texture.has_uv_transform)
                .map(|texture| texture.uv_to_texture),
        }
    });
    let bare = Slot {
        material: looks.len() - 1,
        uvs: None,
        turn: None,
    };
    named.chain([bare]).collect()
}

fn affine(matrix: &ufbx::Matrix) -> Affine {
    let m = matrix;
    Affine {
        axes: [
            [m.m00, m.m10, m.m20],
            [m.m01, m.m11, m.m21],
            [m.m02, m.m12, m.m22],
        ],
        shift: [m.m03, m.m13, m.m23],
    }
}

fn triple(values: &ufbx::VertexVec3, corner: usize) -> Option<V3> {
    let at = *values.indices.get(corner)?;
    let value = values.values.get(at as usize)?;
    Some([value.x as f32, value.y as f32, value.z as f32])
}

fn tint(mesh: &ufbx::Mesh, corner: usize) -> [u8; 3] {
    let colors = &mesh.vertex_color;
    let at = colors.indices.get(corner);
    let color = at.and_then(|at| colors.values.get(*at as usize));
    color.map_or([255; 3], |color| {
        [color.x, color.y, color.z].map(|value| (value * 255.0).round() as u8)
    })
}

/// 解贴图：包在文件里的直接解，没包的到旁边找。解开了的不再乘基础色。
fn load_pictures(
    looks: &[Look],
    folder: &Pictures,
    model: &mut Model,
    edge: u32,
    deadline: Instant,
) {
    let mut jobs = Vec::new();
    let mut known = HashMap::new();
    for (look, material) in looks.iter().zip(&mut model.materials) {
        let Some(texture) = look.texture else {
            continue;
        };
        let place = known
            .entry((texture.file_index, look.alpha))
            .or_insert_with(|| {
                jobs.push(job(texture, look.alpha, folder)?);
                Some(jobs.len() - 1)
            });
        material.picture = *place;
    }
    model.keep_pictures(picture::load(&jobs, edge, deadline));
    for material in &mut model.materials {
        if material.picture.is_some() {
            material.color[..3].fill(1.0);
        }
    }
}

fn job<'a>(texture: &'a ufbx::Texture, alpha: Alpha, folder: &Pictures) -> Option<Job<'a>> {
    let mut content: &'a [u8] = &texture.content;
    if let (true, Some(video)) = (content.is_empty(), &texture.video) {
        content = &video.content;
    }
    if !content.is_empty() {
        return Some(Job {
            hint: ImageFormat::from_path(&*texture.filename).ok(),
            bytes: Box::new(move || Ok(Cow::Borrowed(content))),
            alpha,
        });
    }
    let path = folder
        .find(&[
            &texture.raw_relative_filename,
            &texture.raw_filename,
            &texture.raw_absolute_filename,
        ])
        .path?;
    Some(Job {
        hint: ImageFormat::from_path(&path).ok(),
        bytes: Box::new(move || files::read(&path, MAX_PICTURE_BYTES).map(Cow::Owned)),
        alpha,
    })
}

/// 到哪里找贴图：模型旁边，和旁边几个常放贴图的文件夹。
struct Pictures {
    beside: Folder,
    /// 真的有的那几个，照磁盘上的大小写。
    inside: Vec<String>,
}

impl Pictures {
    fn of(model: &Path) -> Self {
        // 解包工具把包在里面的贴图放进「模型名.fbm」。
        let own = model.file_stem().unwrap_or_default().to_string_lossy();
        let own = format!("{own}.fbm").to_lowercase();
        let entries = model.parent().and_then(|folder| {
            let folder = if folder.as_os_str().is_empty() {
                Path::new(".")
            } else {
                folder
            };
            std::fs::read_dir(folder).ok()
        });
        let names = entries
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok());
        let mut inside = names
            .filter(|name| {
                let name = name.to_lowercase();
                name == own || PICTURE_FOLDERS.contains(&name.as_str())
            })
            .collect::<Vec<_>>();
        inside.sort();
        Self {
            beside: Folder::of(model),
            inside,
        }
    }

    /// 找一张图。文件里写了相对路径和作者电脑上的路径，依次试；都没有时拿文件名到贴图文件夹里找。
    fn find(&self, written: &[&[u8]]) -> Texture {
        let written = written.iter().map(|name| files::decode(name));
        let written = written.filter(|name| !name.trim().is_empty());
        let written = written.collect::<Vec<_>>();
        let tried = written.iter().map(|name| self.beside.texture(name));
        if let Some(found) = tried.clone().find(|texture| texture.path.is_some()) {
            return found;
        }
        for name in &written {
            let name = name.trim().replace('\\', "/");
            let last = name.rsplit('/').next().unwrap_or_default();
            for folder in &self.inside {
                let found = self.beside.texture(&format!("{folder}/{last}"));
                if found.path.is_some() {
                    return found;
                }
            }
        }
        let missing = tried.into_iter().next();
        missing.unwrap_or_else(|| Texture {
            name: String::new(),
            path: None,
        })
    }
}
