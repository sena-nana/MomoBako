//! glTF 的场景：从根节点往下算每个网格摆在哪里，再把图元按材质放进模型。
//!
//! 带骨骼的网格照规范不看自己所在的节点，由骨头当前的位置摆出来，也就是文件存下的姿势（绑定姿势）。

use serde_json::Value;

use super::accessor::{Accessor, Buffers};
use super::material::Look;
use super::{index, list, local};
use crate::math::{to_screen, Affine};
use crate::model::{Collector, Model, Vertex};

/// 场景里的一个网格。
pub struct Instance {
    pub mesh: usize,
    /// 没有节点、直接画网格时为空。
    node: Option<usize>,
    pub skin: Option<usize>,
    pub world: Affine,
}

/// 展开的场景：要画的网格，和每个节点的位置（骨头用）。
pub struct Scene {
    pub instances: Vec<Instance>,
    worlds: Vec<Affine>,
}

impl Scene {
    /// 从默认场景的根往下走，每个节点只到一次：绕成圈的走不下去，也不会没完没了。
    pub fn of(json: &Value) -> Self {
        let nodes = list(json, "nodes");
        let mut scene = Self {
            instances: Vec::new(),
            worlds: vec![Affine::IDENTITY; nodes.len()],
        };
        if nodes.is_empty() {
            // 只有网格没有节点的文件，把网格都画出来。
            let meshes = 0..list(json, "meshes").len();
            scene.instances = meshes
                .map(|mesh| Instance {
                    mesh,
                    node: None,
                    skin: None,
                    world: Affine::IDENTITY,
                })
                .collect();
            return scene;
        }
        let children = |node: &Value| {
            let children = list(node, "children").iter().filter_map(Value::as_u64);
            children
                .map(|at| at as usize)
                .filter(|at| *at < nodes.len())
                .collect::<Vec<_>>()
        };
        let mut is_child = vec![false; nodes.len()];
        for node in nodes {
            for child in children(node) {
                is_child[child] = true;
            }
        }
        let tops = (0..nodes.len())
            .filter(|at| !is_child[*at])
            .collect::<Vec<_>>();
        let shown = list(json, "scenes")
            .get(index(json, "scene").unwrap_or(0))
            .map(|scene| {
                let roots = list(scene, "nodes").iter().filter_map(Value::as_u64);
                roots
                    .map(|at| at as usize)
                    .filter(|at| *at < nodes.len())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| tops.clone());
        let mut seen = vec![false; nodes.len()];
        // 第二遍走不在场景里的节点：骨头可以在外面，只要位置，不画。
        for (roots, drawn) in [(shown, true), (tops, false)] {
            let mut stack = roots
                .into_iter()
                .rev()
                .map(|at| (at, Affine::IDENTITY))
                .collect::<Vec<_>>();
            while let Some((at, parent)) = stack.pop() {
                if std::mem::replace(&mut seen[at], true) {
                    if drawn {
                        eprintln!("gltf node {at} is reached twice, only drawn once");
                    }
                    continue;
                }
                let node = &nodes[at];
                let world = parent.after(&local(node));
                scene.worlds[at] = world;
                stack.extend(children(node).into_iter().rev().map(|child| (child, world)));
                if let Some(mesh) = index(node, "mesh").filter(|_| drawn) {
                    scene.instances.push(Instance {
                        mesh,
                        node: Some(at),
                        skin: index(node, "skin"),
                        world,
                    });
                }
            }
        }
        scene
    }

    /// 走一遍要看多少个图元、形变权重和骨头。很多节点可以指着同一个很大的网格，读几何以前先算。
    pub fn work(&self, json: &Value) -> usize {
        let meshes = list(json, "meshes").iter();
        let meshes = meshes
            .map(|mesh| 1 + list(mesh, "primitives").len() + list(mesh, "weights").len())
            .collect::<Vec<_>>();
        let skins = list(json, "skins").iter();
        let skins = skins
            .map(|skin| list(skin, "joints").len())
            .collect::<Vec<_>>();
        let each = self.instances.iter().map(|instance| {
            let bones = instance.skin.and_then(|at| skins.get(at));
            meshes.get(instance.mesh).unwrap_or(&1) + bones.unwrap_or(&0)
        });
        each.fold(0, usize::saturating_add)
    }
}

/// 形变的默认权重，全是零时为空。
pub fn weights(json: &Value, instance: &Instance) -> Vec<f32> {
    let node = instance.node.and_then(|at| list(json, "nodes").get(at));
    let own = node.map_or(&[][..], |node| list(node, "weights"));
    let mesh = list(json, "meshes").get(instance.mesh);
    let source = if own.is_empty() {
        mesh.map_or(&[][..], |mesh| list(mesh, "weights"))
    } else {
        own
    };
    let weights = source
        .iter()
        .map(|value| value.as_f64().unwrap_or(0.0) as f32);
    let weights = weights.collect::<Vec<_>>();
    if weights.iter().all(|weight| *weight == 0.0) {
        return Vec::new();
    }
    weights
}

/// 把场景里的三角形都放进模型。
pub fn fill(
    json: &Value,
    buffers: &Buffers,
    model: &mut Model,
    looks: &[Look],
) -> Result<(), String> {
    let scene = Scene::of(json);
    for instance in &scene.instances {
        let mesh = list(json, "meshes")
            .get(instance.mesh)
            .ok_or("网格的编号不对")?;
        let bones = instance
            .skin
            .map(|skin| bones(json, buffers, &scene.worlds, skin));
        let bones = bones.transpose()?;
        let weights = weights(json, instance);
        for primitive in list(mesh, "primitives") {
            let look = index(primitive, "material")
                .and_then(|at| looks.get(at))
                .or(looks.last())
                .ok_or("没有材质")?;
            Primitive::read(buffers, primitive, look, &weights)?.put(
                model,
                look,
                &instance.world,
                bones.as_deref(),
            )?;
        }
    }
    Ok(())
}

/// 每根骨头把绑定时的顶点带到哪里。
fn bones(
    json: &Value,
    buffers: &Buffers,
    worlds: &[Affine],
    skin: usize,
) -> Result<Vec<Affine>, String> {
    let skin = list(json, "skins").get(skin).ok_or("骨骼的编号不对")?;
    let inverse = index(skin, "inverseBindMatrices");
    let inverse = inverse.map(|at| buffers.accessor(at)).transpose()?;
    let bone = |(at, joint): (usize, &Value)| {
        let joint = joint.as_u64().and_then(|node| worlds.get(node as usize));
        let bound = inverse
            .as_ref()
            .and_then(|inverse| inverse.numbers::<16>(at))
            .map_or(Affine::IDENTITY, |matrix| {
                Affine::from_columns(&matrix.map(f64::from))
            });
        joint.copied().unwrap_or(Affine::IDENTITY).after(&bound)
    };
    Ok(list(skin, "joints").iter().enumerate().map(bone).collect())
}

/// 一个图元要用到的各组数。
struct Primitive<'a> {
    mode: u64,
    indices: Option<Accessor<'a>>,
    positions: Accessor<'a>,
    normals: Option<Accessor<'a>>,
    uvs: Option<Accessor<'a>>,
    colors: Option<Accessor<'a>>,
    joints: Vec<(Accessor<'a>, Accessor<'a>)>,
    /// 形变：权重、位移、法线的变化。
    morphs: Vec<(f32, Option<Accessor<'a>>, Option<Accessor<'a>>)>,
}

impl<'a> Primitive<'a> {
    fn read(
        buffers: &'a Buffers,
        primitive: &Value,
        look: &Look,
        weights: &[f32],
    ) -> Result<Self, String> {
        let attributes = &primitive["attributes"];
        let find = |source: &Value, name: &str| {
            index(source, name)
                .map(|at| buffers.accessor(at))
                .transpose()
        };
        let mut joints = Vec::new();
        for set in 0..2 {
            let bones = find(attributes, &format!("JOINTS_{set}"))?;
            let shares = find(attributes, &format!("WEIGHTS_{set}"))?;
            joints.extend(bones.zip(shares));
        }
        let mut morphs = Vec::new();
        for (target, weight) in list(primitive, "targets").iter().zip(weights) {
            if *weight != 0.0 {
                morphs.push((*weight, find(target, "POSITION")?, find(target, "NORMAL")?));
            }
        }
        // 没有几何的图元（例如只有别的扩展认得的）当成零个顶点，不影响其余的。
        let positions = match find(attributes, "POSITION")? {
            Some(positions) => positions,
            None => Accessor::empty(),
        };
        Ok(Self {
            mode: primitive["mode"].as_u64().unwrap_or(4),
            indices: find(primitive, "indices")?,
            positions,
            normals: find(attributes, "NORMAL")?,
            uvs: find(attributes, &format!("TEXCOORD_{}", look.set))?,
            colors: find(attributes, "COLOR_0")?,
            joints,
            morphs,
        })
    }

    /// 带着变换放进模型。
    fn put(
        &self,
        model: &mut Model,
        look: &Look,
        world: &Affine,
        bones: Option<&[Affine]>,
    ) -> Result<(), String> {
        let corners = self
            .indices
            .as_ref()
            .map_or(self.positions.count, |indices| indices.count);
        let triangles = match self.mode {
            4 => corners / 3,
            5 | 6 => corners.saturating_sub(2),
            _ => return Ok(()),
        };
        model.reserve((triangles * 3).min(self.positions.count), triangles)?;
        // 有贴图的不看顶点色：两样相乘宿主画不了。
        let textured = model.materials[look.material].picture.is_some();
        let colors = self.colors.as_ref().filter(|_| !textured);
        let part = model.part(look.material, self.normals.is_some(), colors.is_some());
        let corner = |at: usize| match &self.indices {
            Some(indices) => indices.wholes::<1>(at).map_or(u32::MAX, |[index]| index),
            None => at as u32,
        };
        let whole = (*world, world.for_normals(), world.mirrored());
        let mut collector = Collector::new();
        let read = |index: u32| self.vertex(index as usize, look, colors, &whole, bones);
        for triangle in 0..triangles {
            let source = match self.mode {
                4 => [0, 1, 2].map(|at| corner(triangle * 3 + at)),
                5 if triangle % 2 == 1 => [1, 0, 2].map(|at| corner(triangle + at)),
                5 => [0, 1, 2].map(|at| corner(triangle + at)),
                _ => [corner(0), corner(triangle + 1), corner(triangle + 2)],
            };
            let flipped = match self.pose(source[0] as usize, bones) {
                Some(pose) => pose.mirrored(),
                None => whole.2,
            };
            collector.triangle(part, source, flipped, read);
        }
        Ok(())
    }

    /// 骨头合起来把这个顶点带到哪里；没有骨骼或没有权重的顶点没有，跟着节点走。
    fn pose(&self, at: usize, bones: Option<&[Affine]>) -> Option<Affine> {
        let bones = bones?;
        let mut pose = Affine::ZERO;
        let mut total = 0.0;
        for (joints, shares) in &self.joints {
            let (joints, shares) = (joints.wholes::<4>(at)?, shares.numbers::<4>(at)?);
            for (joint, share) in joints.into_iter().zip(shares) {
                let share = f64::from(share);
                if let Some(bone) = bones.get(joint as usize).filter(|_| share > 0.0) {
                    pose.add_scaled(bone, share);
                    total += share;
                }
            }
        }
        if total <= 0.0 || total.is_nan() {
            return None;
        }
        let mut even = Affine::ZERO;
        even.add_scaled(&pose, 1.0 / total);
        even.is_finite().then_some(even)
    }

    fn vertex(
        &self,
        at: usize,
        look: &Look,
        colors: Option<&Accessor>,
        whole: &(Affine, Affine, bool),
        bones: Option<&[Affine]>,
    ) -> Option<Vertex> {
        let mut position = self.positions.numbers::<3>(at)?;
        let normals = self.normals.as_ref();
        let mut normal = normals.map(|normals| normals.numbers::<3>(at).unwrap_or_default());
        for (weight, moved, turned) in &self.morphs {
            if let Some(moved) = moved.as_ref().and_then(|moved| moved.numbers::<3>(at)) {
                position = [0, 1, 2].map(|axis| position[axis] + moved[axis] * weight);
            }
            let turned = turned.as_ref().and_then(|turned| turned.numbers::<3>(at));
            if let Some((normal, turned)) = normal.as_mut().zip(turned) {
                *normal = [0, 1, 2].map(|axis| normal[axis] + turned[axis] * weight);
            }
        }
        let (world, normal_world) = match self.pose(at, bones) {
            Some(pose) => (pose, pose.for_normals()),
            None => (whole.0, whole.1),
        };
        let uv = self
            .uvs
            .as_ref()
            .and_then(|uvs| uvs.numbers::<2>(at))
            .unwrap_or_default();
        Some(Vertex {
            position: world.point(position),
            normal: normal.map(|normal| normal_world.vector(normal)),
            uv: look.shift.map_or(uv, |shift| shift.apply(uv)),
            color: colors.map(|colors| {
                let color = colors.numbers::<3>(at).unwrap_or([1.0; 3]);
                color.map(|value| (to_screen(value) * 255.0).round() as u8)
            }),
        })
    }
}
