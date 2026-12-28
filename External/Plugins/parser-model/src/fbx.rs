//! FBX。文件由 `ufbx` 解开（二进制、文本、新旧版本都认），这里换成按材质分好的三角形。
//!
//! 坐标统一换成 Y 朝上、右手，单位照文件写的。有骨骼和形变的按文件里存的那个姿势摆好，动画只数不放。

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use image::ImageFormat;
use momobako_mutsuki_plugin_sdk::disk;
use ufbx::{
    CoordinateAxes, ErrorType, FileFormat, LoadOpts, MirrorAxis, ProgressCb, ProgressResult,
};

use crate::files::{self, Folder, MAX_BYTES, MAX_PICTURE_BYTES};
use crate::math::{to_linear, unit, Affine, V2, V3};
use crate::model::{is_position, Facts, Material, Model, Part, Texture, Up, Vertex, TOO_BIG};
use crate::picture::{self, Alpha, Job};

/// 读文件最多到这时候，摆网格最多到这时候。宿主单次调用限 30 秒，还要留时间写出来。
/// 解开以后算骨骼和形变那一步停不下来，不在里面。
const PARSE_TIME: Duration = Duration::from_secs(12);
const PLACE_TIME: Duration = Duration::from_secs(18);
/// 读得再慢，贴图也有这么久可解，免得大模型一张都没有。
const LEAST_PICTURE_TIME: Duration = Duration::from_secs(4);
const TOO_SLOW: &str = "模型太大，读得太久";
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
/// 角比它多的面不找凹角，直接按扇形切：形状刁钻的切起来是平方级的，中途停不下来。
const MAX_CLIPPED_CORNERS: u32 = 4096;
/// 最多找这么多张图，再多的只记名字。
const MAX_SOUGHT: usize = 4096;
/// 链表的末尾。
const NONE: u32 = u32::MAX;

/// 读 FBX。`edge` 是贴图的长边，没有时不解贴图、只为了量大小和数数，里面没有面也不算错。
pub fn read(path: &Path, edge: Option<u32>, deadline: Instant) -> Result<Model, String> {
    let begun = Instant::now();
    let bytes = files::read(path, MAX_BYTES)?;
    let scene = parse(&bytes, begun + PARSE_TIME)?;
    drop(bytes);
    let folder = Pictures::of(path);
    let shown = shown(&scene);
    let pictures = folder.find_all(&scene);
    let mut model = Model::new(facts(&scene, &shown, &pictures));
    model.sides_unknown = true;
    let looks = materials(&scene, &mut model);
    for node in &shown {
        place(node, &looks, &mut model, begun + PLACE_TIME)?;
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
    let deadline = deadline.max(Instant::now() + LEAST_PICTURE_TIME);
    load_pictures(&scene, &looks, &pictures, &mut model, edge, deadline);
    model.finish()
}

fn parse(bytes: &[u8], until: Instant) -> Result<ufbx::SceneRoot, String> {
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
        ErrorType::Cancelled => TOO_SLOW.into(),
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
    // 每个节点连同下面的一共多少看得见的面。
    let mut under = vec![0_u64; scene.nodes.len()];
    for node in scene.nodes.iter().rev() {
        let at = node.element.typed_id as usize;
        under[at] += node
            .mesh
            .as_ref()
            .map_or(0, |mesh| mesh.num_triangles as u64);
        // 藏起来的连同下面的都不算，免得留下一档看不见的。
        if !node.visible {
            under[at] = 0;
        }
        if let Some(parent) = &node.parent {
            under[parent.element.typed_id as usize] += under[at];
        }
    }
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
            // 几档的先后不一定照精细度排，留面最多的。
            let levels = node
                .children
                .iter()
                .map(|child| child.element.typed_id as usize);
            let finest = levels.clone().rev().max_by_key(|level| under[*level]);
            levels
                .filter(|level| Some(*level) != finest)
                .for_each(|level| coarse[level] = true);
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

fn facts(scene: &ufbx::Scene, shown: &[&ufbx::Node], pictures: &[Texture]) -> Facts {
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
    for (file, found) in scene.texture_files.iter().zip(pictures) {
        if file.content.is_empty() {
            facts.textures.push(found.clone());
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
    // Blender 把基础色也写进透明色，照透明色算会偏；它和 FBX SDK 都另写一个算好的 `Opacity`。
    let mut written = material.element.props.props.iter();
    let written = written.find(|prop| &*prop.name == "Opacity");
    let written = written.map(|prop| prop.value_vec4.x);
    let value = if opacity.has_value {
        opacity.value_vec4.x
    } else if let Some(written) = written.filter(|value| *value > 0.0 && *value < 1.0) {
        written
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
fn place(
    node: &ufbx::Node,
    looks: &[Look],
    model: &mut Model,
    until: Instant,
) -> Result<(), String> {
    if Instant::now() > until {
        return Err(TOO_SLOW.into());
    }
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
    let mut slots = HashMap::new();
    for (at, face) in mesh.faces.iter().enumerate() {
        if face.num_indices < 3 {
            continue;
        }
        if (at % 1024 == 0 || face.num_indices > 256) && Instant::now() > until {
            return Err(TOO_SLOW.into());
        }
        let slot = mesh.face_material.get(at).copied().unwrap_or(NONE);
        let slot = slots
            .entry(slot)
            .or_insert_with(|| Slot::of(node, mesh, looks, slot));
        let part = model.part(slot.material, normals.exists, mesh.vertex_color.exists);
        let count = if face.num_indices > MAX_CLIPPED_CORNERS {
            let corners = (1..face.num_indices - 1).flat_map(|at| [0, at, at + 1]);
            for (place, corner) in cut.iter_mut().zip(corners) {
                *place = face.index_begin + corner;
            }
            face.num_indices as usize - 2
        } else {
            ufbx::triangulate_face(&mut cut, mesh, *face) as usize
        };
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

impl<'a> Slot<'a> {
    /// 这个节点上网格的第 `at` 种材质。同一个网格放在几个节点上时材质可以各不相同。
    fn of(node: &ufbx::Node, mesh: &'a ufbx::Mesh, looks: &[Look], at: u32) -> Self {
        let own = node.materials.get(at as usize);
        let own = own.or(mesh.materials.get(at as usize));
        let material = own.map_or(looks.len() - 1, |own| own.element.typed_id as usize);
        let texture = looks[material].texture;
        let set = texture.filter(|texture| !texture.uv_set.is_empty());
        let set = set.and_then(|texture| {
            let mut sets = mesh.uv_sets.iter();
            sets.find(|set| *set.name == *texture.uv_set)
        });
        let first = mesh.vertex_uv.exists.then_some(&mesh.vertex_uv);
        // 压扁成一条线的变换没有意义，会让整个面只剩一个颜色。
        let turn = texture
            .filter(|texture| texture.has_uv_transform)
            .map(|texture| texture.uv_to_texture)
            .filter(|turn| turn.m00 * turn.m11 != turn.m01 * turn.m10);
        Self {
            material,
            uvs: set.map(|set| &set.vertex_uv).or(first),
            turn,
        }
    }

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
    scene: &ufbx::Scene,
    looks: &[Look],
    pictures: &[Texture],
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
                let at = texture.file_index as usize;
                let file = scene.texture_files.get(at)?;
                jobs.push(job(file, look.alpha, pictures.get(at)?)?);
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

/// 好几个贴图写着同一个文件时，内容可能只接在其中一个上，所以按文件取。
fn job<'a>(file: &'a ufbx::TextureFile, alpha: Alpha, found: &Texture) -> Option<Job<'a>> {
    let content: &'a [u8] = &file.content;
    if !content.is_empty() {
        return Some(Job {
            hint: ImageFormat::from_path(&*file.filename).ok(),
            bytes: Box::new(move || Ok(Cow::Borrowed(content))),
            alpha,
        });
    }
    let path = found.path.clone()?;
    Some(Job {
        hint: ImageFormat::from_path(&path).ok(),
        bytes: Box::new(move || files::read(&path, MAX_PICTURE_BYTES).map(Cow::Owned)),
        alpha,
    })
}

/// 到哪里找贴图：模型旁边，和旁边几个常放贴图的文件夹。
struct Pictures {
    beside: Folder,
    /// 那几个文件夹里的图：文件名和从模型算起的路径。先照原样的名字找，再找只差大小写的。
    exact: HashMap<String, String>,
    inside: HashMap<String, String>,
}

impl Pictures {
    fn of(model: &Path) -> Self {
        // 解包工具把包在里面的贴图放进「模型名.fbm」。
        let own = model.file_stem().unwrap_or_default().to_string_lossy();
        let own = format!("{own}.fbm").to_lowercase();
        let beside = match model.parent() {
            Some(folder) if !folder.as_os_str().is_empty() => folder,
            _ => Path::new("."),
        };
        let mut folders = names(beside);
        folders.retain(|name| {
            let name = name.to_lowercase();
            name == own || PICTURE_FOLDERS.contains(&name.as_str())
        });
        let (mut exact, mut inside) = (HashMap::new(), HashMap::new());
        for folder in folders {
            for name in names(&beside.join(&folder)) {
                let path = format!("{folder}/{name}");
                let lower = name.to_lowercase();
                inside.entry(lower).or_insert(path.clone());
                exact.entry(name).or_insert(path);
            }
        }
        Self {
            beside: Folder::of(model),
            exact,
            inside,
        }
    }

    /// 文件里提到的每张图，和 `texture_files` 一一对应。
    fn find_all(&self, scene: &ufbx::Scene) -> Vec<Texture> {
        let files = scene.texture_files.iter().enumerate();
        files
            .map(|(at, file)| {
                let written = [
                    &file.raw_relative_filename,
                    &file.raw_filename,
                    &file.raw_absolute_filename,
                ];
                let written = written.iter().map(|name| files::decode(name));
                let written = written.filter(|name| !name.trim().is_empty());
                self.find(
                    written.collect(),
                    at < MAX_SOUGHT && file.content.is_empty(),
                )
            })
            .collect()
    }

    /// 找一张图。文件里写了相对路径和作者电脑上的路径，依次试；都没有时拿文件名到贴图文件夹里找。
    /// 找不到的只留文件名。
    fn find(&self, written: Vec<String>, sought: bool) -> Texture {
        let last = |name: &str| {
            let name = name.trim().replace('\\', "/");
            name.rsplit('/').next().unwrap_or_default().to_string()
        };
        let mut found = None;
        if sought {
            let mut beside = written.iter().map(|name| self.beside.texture(name));
            found = beside.find(|texture| texture.path.is_some());
        }
        if let (None, true) = (&found, sought) {
            let mut inside = written.iter().filter_map(|name| {
                let name = last(name);
                let lower = || self.inside.get(&name.to_lowercase());
                let path = self.exact.get(&name).or_else(lower)?;
                Some(self.beside.texture(path))
            });
            found = inside.find(|texture| texture.path.is_some());
        }
        found.unwrap_or_else(|| Texture {
            name: written.first().map(|name| last(name)).unwrap_or_default(),
            path: None,
        })
    }
}

/// 文件夹里的名字，排好序；读不了的当没有，断开了由 SDK 记下。
fn names(folder: &Path) -> Vec<String> {
    let entries = disk::read_dir(folder).into_iter().flatten();
    let names = entries.filter_map(|entry| entry.file_name().into_string().ok());
    let mut names = names.collect::<Vec<_>>();
    names.sort();
    names
}
