//! 把 3D 模型画到宿主纹理上，页面和全屏共用一个槽，哪边露着就画给哪边。
//!
//! 模型、视角、显示方式和画面大小都没变时不重画；离开模型页就把网格和纹理都放掉。

use glam::Vec3;
use nana_ui::{ApplicationWindow, RuntimeProgramContext};
use nana_ui::{DeviceGeneration, GpuContext, HostTextureRegistry, TextureSlot};
use nana_ui_viewport3d::{
    Instance3d, LightRig, Material3d, MeshData, OrbitCamera, Scene3d, Vertex3d, Viewport3dRenderer,
};

use crate::MomoBakoApplication;
use crate::backend::services::mutsuki_host::UpAxis;
use crate::model_view::LoadedModel;
use crate::shell::ShellMessage;
use crate::shell::model_page::{ModelMessage, SLOT, Shot, Show, shot};

/// 白模和线框的颜色（线性）。
const PLAIN: [f32; 4] = [0.66, 0.65, 0.63, 1.0];
/// 线框一条线有多宽，画面高 1 时算；和每一笔最多占三角形内切圆的多少。
const WIRE: f32 = 0.0011;
const WIRE_MOST: f32 = 0.45;
/// 线框最多画这么多个三角形，再多就隔几个画一个，反正密得看不清。
const WIRE_TRIANGLES: usize = 300_000;

/// 显卡上现在是什么。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Built {
    model: u64,
    show: Show,
    /// 线框的线宽。
    width: f32,
}

/// 上一次画的是什么。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Drawn {
    built: Built,
    camera: OrbitCamera,
    lights: LightRig,
    ink: [f32; 3],
    up: UpAxis,
    size: [u32; 2],
    device: DeviceGeneration,
}

/// 画模型的渲染器和它手上的东西。
#[derive(Default)]
pub(crate) struct ModelHost {
    renderer: Viewport3dRenderer,
    scene: Option<Scene3d>,
    slot: Option<TextureSlot>,
    built: Option<Built>,
    drawn: Option<Drawn>,
}

impl ModelHost {
    /// 照 `shot` 画一帧；没有要画的就都放掉。`fallback` 是还没排过版时的大小。画不出来时交回是哪个模型。
    pub(crate) fn draw(
        &mut self,
        shot: Option<&Shot>,
        gpu: &GpuContext,
        textures: &HostTextureRegistry,
        fallback: [u32; 2],
    ) -> Option<u64> {
        let Some(shot) = shot else {
            if self.slot.take().is_some() {
                *self = Self::default();
                textures.remove(SLOT);
            }
            return None;
        };
        let camera = shot.camera;
        let width = match shot.show {
            // 放大一倍线才细一档，拖动时不用一直重建。
            Show::Wire => camera.distance.log2().round().exp2() * WIRE,
            Show::Full | Show::Plain => 0.0,
        };
        let built = Built {
            model: shot.model.id(),
            show: shot.show,
            width,
        };
        let drawn = Drawn {
            built,
            camera,
            lights: shot.lights,
            ink: shot.ink,
            up: shot.up,
            size: textures.painted_extent(SLOT).unwrap_or(fallback),
            device: gpu.generation(),
        };
        if self.drawn == Some(drawn) {
            return None;
        }
        if self.built != Some(built) {
            self.scene = Some(scene(&shot.model, built));
            self.built = Some(built);
        }
        let scene = self.scene.as_mut()?;
        scene.lights = shot.lights;
        let placed = shot.model.placed(shot.up);
        for one in scene.instances_mut() {
            one.transform = placed;
            if shot.show == Show::Wire {
                one.material.emissive = shot.ink;
            }
        }
        let slot = self.slot.get_or_insert_with(|| textures.slot(SLOT));
        // 画不出来时同样的一帧也不再试。
        self.drawn = Some(drawn);
        let painted = self
            .renderer
            .render_to_slot(gpu, textures, slot, drawn.size, &camera, scene);
        let error = painted.err()?;
        eprintln!("Nana 画不出 3D 模型：{error}");
        Some(built.model)
    }

    /// 画的时候和现在排出来的大小不一样，要再画一帧。
    pub(crate) fn resized(&self, textures: &HostTextureRegistry) -> bool {
        let painted = textures.painted_extent(SLOT);
        self.drawn
            .zip(painted)
            .is_some_and(|(drawn, painted)| drawn.size != painted)
    }
}

fn scene(model: &LoadedModel, built: Built) -> Scene3d {
    let mut scene = Scene3d::new();
    scene.show_grid = false;
    let total = model.meshes().iter().map(|mesh| mesh.indices.len() / 3);
    let step = total.sum::<usize>().div_ceil(WIRE_TRIANGLES).max(1);
    // 线宽按摆正以后的大小算，网格还是源文件的单位。
    let scale = model
        .placed(Default::default())
        .to_scale_rotation_translation();
    for (at, mesh) in model.meshes().iter().enumerate() {
        let mesh = match built.show {
            Show::Full => mesh.clone(),
            // 逐个字段抄，免得把用不上的贴图也抄一遍。
            Show::Plain => MeshData {
                vertices: mesh.vertices.clone(),
                indices: mesh.indices.clone(),
                base_color: PLAIN,
                albedo_rgba: None,
                bounds: mesh.bounds,
            },
            Show::Wire => wires(mesh, built.width / scale.0.x, step),
        };
        if mesh.indices.is_empty() {
            continue;
        }
        let material = match built.show {
            // 线的颜色每次画的时候写。
            Show::Wire => Material3d {
                color: [0.0, 0.0, 0.0, 1.0],
                roughness: 1.0,
                ..Material3d::default()
            },
            Show::Full | Show::Plain => Material3d {
                roughness: 0.8,
                ..Material3d::default()
            },
        };
        let mesh_index = scene.add_mesh(mesh);
        scene.add_instance(Instance3d {
            id: at as u64 + 1,
            mesh_index,
            transform: glam::Mat4::IDENTITY,
            material,
        });
    }
    scene
}

/// 三角形换成三条细边。
///
/// 算法：每个三角形往内心收一圈，外圈和内圈之间就是一样宽的三条边；`width` 比内切圆还大时少收一点，
/// 所以很小的三角形也不会糊成一片。每 `step` 个三角形画一个。
fn wires(mesh: &MeshData, width: f32, step: usize) -> MeshData {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for triangle in mesh.indices.chunks_exact(3).step_by(step) {
        let Some(ends) = corners(mesh, triangle) else {
            continue;
        };
        let [a, b, c] = ends;
        let (far_a, far_b, far_c) = (b.distance(c), c.distance(a), a.distance(b));
        let around = far_a + far_b + far_c;
        let twice_area = (b - a).cross(c - a);
        let radius = twice_area.length() / around;
        if !radius.is_finite() || radius <= 0.0 {
            continue;
        }
        let heart = (a * far_a + b * far_b + c * far_c) / around;
        let inward = (width / radius).min(WIRE_MOST);
        let normal = twice_area.normalize_or(Vec3::Y).to_array();
        let first = vertices.len() as u32;
        let inner = ends.map(|end| end.lerp(heart, inward));
        for position in ends.into_iter().chain(inner) {
            vertices.push(Vertex3d {
                position: position.to_array(),
                normal,
                uv: [0.0, 0.0],
            });
        }
        for side in 0..3 {
            let next = (side + 1) % 3;
            let quad = [side, next, next + 3, side, next + 3, side + 3];
            indices.extend(quad.map(|corner| first + corner));
        }
    }
    let mut wires = MeshData::from_triangles(vertices, indices);
    wires.base_color = [1.0; 4];
    wires
}

fn corners(mesh: &MeshData, triangle: &[u32]) -> Option<[Vec3; 3]> {
    let corner = |at: usize| {
        let vertex = mesh.vertices.get(*triangle.get(at)? as usize)?;
        Some(Vec3::from_array(vertex.position))
    };
    Some([corner(0)?, corner(1)?, corner(2)?])
}

impl MomoBakoApplication {
    /// 每帧准备时画正在看的模型。
    pub(crate) fn publish_model(
        &mut self,
        window: &mut ApplicationWindow,
        context: &RuntimeProgramContext<ShellMessage>,
    ) {
        let shot = shot(&self.shell);
        let fallback = shot.as_ref().map_or([1, 1], |shot| {
            let scale = context.geometry().scale_factor.max(1.0);
            [shot.stage.0, shot.stage.1].map(|side| (side * scale).round().max(1.0) as u32)
        });
        let undrawn = self
            .model
            .draw(shot.as_ref(), context.gpu(), &window.textures, fallback);
        if let Some(model) = undrawn {
            context.dispatch(ShellMessage::Model(ModelMessage::Undrawn { model }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一个三角形画成三条一样宽的边，太小的不糊住；没有面积的不画。
    #[test]
    fn a_triangle_becomes_three_thin_sides() {
        let vertex = |x: f32, y: f32| Vertex3d {
            position: [x, y, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [0.0, 0.0],
        };
        let corners = vec![
            vertex(0.0, 0.0),
            vertex(3.0, 0.0),
            vertex(0.0, 4.0),
            vertex(6.0, 0.0),
        ];
        // 后一个三角形三个点在一条线上，再后一个指到了没有的点。
        let mesh = MeshData::from_triangles(corners, vec![0, 1, 2, 0, 1, 3, 0, 1, 9]);
        let drawn = wires(&mesh, 0.1, 1);
        assert_eq!((drawn.vertices.len(), drawn.indices.len()), (6, 18));
        let inner = drawn.vertices[3].position;
        assert!((inner[0] - 0.1).abs() < 1e-5 && (inner[1] - 0.1).abs() < 1e-5);
        let wide = wires(&mesh, 50.0, 1);
        assert!(wide.vertices[3].position[0] < 0.5);
        assert!(wires(&mesh, 0.1, 2).indices.len() == 18);
    }
}
