//! 打开好的 3D 模型和看它的视角：插件交来的 GLB 读成网格、摆正、缩到一样大；视角换成相机；
//! 外框的角投到画面上，给尺寸线用。画到纹理上在 `model_host.rs`。
//!
//! 摆正以后朝上总是 +Y、正面朝 +Z，包围盒的中心在原点，盒子的半条对角线长 1，所以相机和灯不用管源文件的单位。

mod weigh;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use glam::{EulerRot, Mat4, Quat, Vec3};
use nana_ui_viewport3d::{MeshData, OrbitCamera, load_glb_bytes};

use crate::backend::services::mutsuki_host::{ModelFile, ModelInfo, UpAxis};

/// 刚打开时从右前方稍微往下看，和缩略图同一个方向。
const HOME: (f32, f32) = (0.576, 0.349);
/// 视野，和最多能抬到多高、压到多低。
const FIELD: f32 = 0.56;
const STEEPEST: f32 = 1.45;
/// 刚打开时占画面的多少。
const FILL: f32 = 0.86;
/// 能放到多大、缩到多小。
const ZOOM: (f32, f32) = (0.4, 40.0);
/// 拖一个像素转多少。
const TURN: f32 = 0.008;

/// 打开好的模型，几处共用一份网格。
#[derive(Clone)]
pub struct LoadedModel(Arc<Loaded>);

struct Loaded {
    id: u64,
    info: ModelInfo,
    meshes: Vec<MeshData>,
    centre: Vec3,
    half: Vec3,
}

impl std::fmt::Debug for LoadedModel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "LoadedModel({}, {:?})", self.0.id, self.0.info)
    }
}

impl LoadedModel {
    /// 读插件写好的 GLB。大模型要一会儿，在任务线程里调用。
    pub(crate) fn read(file: ModelFile) -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        weigh::weigh(&file.glb)?;
        let mut meshes = load_glb_bytes(&file.glb).map_err(|error| {
            eprintln!("Nana 读不了插件写的 GLB：{error}");
            "这个模型里没有能画的面".to_string()
        })?;
        meshes.retain(|mesh| !mesh.indices.is_empty());
        // 半透明的最后画，不然挡住后面的东西。
        meshes.sort_by_key(sees_through);
        let low = |mesh: &MeshData| Vec3::from_array(mesh.bounds.0);
        let high = |mesh: &MeshData| Vec3::from_array(mesh.bounds.1);
        let least = meshes.iter().map(low).reduce(Vec3::min);
        let most = meshes.iter().map(high).reduce(Vec3::max);
        let (Some(least), Some(most)) = (least, most) else {
            return Err("这个模型里没有能画的面".into());
        };
        let half = (most - least) / 2.0;
        if !half.is_finite() || half.length() <= 0.0 {
            return Err("这个模型的尺寸不对".into());
        }
        Ok(Self(Arc::new(Loaded {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            info: file.info,
            meshes,
            centre: (least + most) / 2.0,
            half,
        })))
    }

    pub(crate) fn id(&self) -> u64 {
        self.0.id
    }

    pub(crate) fn info(&self) -> &ModelInfo {
        &self.0.info
    }

    pub(crate) fn meshes(&self) -> &[MeshData] {
        &self.0.meshes
    }

    /// 源文件的坐标摆正、缩到一样大。
    pub(crate) fn placed(&self, up: UpAxis) -> Mat4 {
        let scale = 1.0 / self.0.half.length();
        Mat4::from_scale(Vec3::splat(scale))
            * Mat4::from_quat(self.upright(up))
            * Mat4::from_translation(-self.0.centre)
    }

    fn upright(&self, up: UpAxis) -> Quat {
        let turn = if self.0.info.front.as_deref() == Some("-z") {
            std::f32::consts::PI
        } else {
            0.0
        };
        let lie = match up {
            UpAxis::Y => 0.0,
            UpAxis::Z => -std::f32::consts::FRAC_PI_2,
        };
        Quat::from_euler(EulerRot::YXZ, turn, lie, 0.0)
    }

    /// 摆正以后外框的半长：宽、高、深。
    pub(crate) fn half(&self, up: UpAxis) -> Vec3 {
        let half = self.0.half / self.0.half.length();
        match up {
            UpAxis::Y => half,
            UpAxis::Z => Vec3::new(half.x, half.z, half.y),
        }
    }

    /// 宽、深、高写成字和单位。没写单位的只有数字。
    pub(crate) fn sides(&self, up: UpAxis) -> ([String; 3], &'static str) {
        let source = self.0.half * 2.0;
        let sides = match up {
            UpAxis::Y => [source.x, source.z, source.y],
            UpAxis::Z => [source.x, source.y, source.z],
        };
        measured(sides.map(f64::from), self.0.info.metres)
    }
}

/// 有没有透明的地方。
fn sees_through(mesh: &MeshData) -> bool {
    let holed = |rgba: &[u8]| rgba.chunks_exact(4).any(|pixel| pixel[3] < 250);
    mesh.base_color[3] < 1.0
        || mesh
            .albedo_rgba
            .as_ref()
            .is_some_and(|(_, _, rgba)| holed(rgba))
}

/// 三边写成人读得顺的单位，和模型插件填的「尺寸」一样：两米以上用米，一厘米以下用毫米，其余用厘米。
fn measured(sides: [f64; 3], metres: Option<f64>) -> ([String; 3], &'static str) {
    let sides = sides.map(|side| side * metres.unwrap_or(1.0));
    let longest = sides.into_iter().fold(0.0, f64::max);
    let (unit, by) = match metres {
        None => ("", 1.0),
        Some(_) if longest >= 2.0 => ("米", 1.0),
        Some(_) if longest >= 0.01 => ("厘米", 100.0),
        Some(_) => ("毫米", 1000.0),
    };
    let written = sides.map(|side| {
        let side = side * by;
        let places = match side {
            _ if side >= 10.0 => 0,
            _ if side >= 1.0 => 1,
            _ => 2,
        };
        let text = format!("{side:.places$}");
        match text.contains('.') {
            true => text.trim_end_matches('0').trim_end_matches('.').to_string(),
            false => text,
        }
    });
    (written, unit)
}

/// 从哪看：转了多少、放大几倍、看着哪一点。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct View {
    yaw: f32,
    pitch: f32,
    zoom: f32,
    target: Vec3,
}

impl Default for View {
    fn default() -> Self {
        Self {
            yaw: HOME.0,
            pitch: HOME.1,
            zoom: 1.0,
            target: Vec3::ZERO,
        }
    }
}

impl View {
    /// 拖了这么多像素。
    pub(crate) fn turn(&mut self, dx: f32, dy: f32) {
        self.yaw = (self.yaw - dx * TURN).rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch + dy * TURN).clamp(-STEEPEST, STEEPEST);
    }

    /// 放大 `by` 倍。指针底下的地方不动；缩回去时慢慢回到正中。`at` 是指针在画面上的位置（-1 到 1，上正下负）。
    pub(crate) fn zoom(&mut self, by: f32, at: (f32, f32), half: Vec3, aspect: f32) {
        let before = self.zoom;
        let zoom = (before * by).clamp(ZOOM.0, ZOOM.1);
        if zoom > before {
            let reach = |zoom: f32| fitted(half, aspect) / zoom * (FIELD / 2.0).tan();
            let (right, up, _) = basis(self.yaw, self.pitch);
            let moved = reach(before) - reach(zoom);
            self.target += (right * at.0 * aspect + up * at.1) * moved;
            // 不追到模型外面去。
            self.target = self.target.clamp(-half, half);
        } else if before > 1.0 {
            self.target *= ((zoom - 1.0) / (before - 1.0)).clamp(0.0, 1.0);
        } else {
            self.target = Vec3::ZERO;
        }
        self.zoom = zoom;
    }

    pub(crate) fn camera(&self, half: Vec3, aspect: f32) -> OrbitCamera {
        let distance = fitted(half, aspect) / self.zoom;
        // 模型全在半径 1 的球里。
        let away = self.target.length();
        OrbitCamera {
            target: self.target,
            yaw: self.yaw,
            pitch: self.pitch,
            distance,
            fov_y_radians: FIELD,
            near: (distance - away - 1.05).max(distance * 0.02).max(0.002),
            far: distance + away + 1.05,
        }
    }

    /// 灯跟着看的方向转：`light` 从 -1（左）到 1（右），0 是正前方偏左上。
    pub(crate) fn sun(&self, light: f32) -> [f32; 3] {
        let around = self.yaw - 0.45 + light * 1.7;
        let height: f32 = 0.85;
        [
            around.sin() * height.cos(),
            height.sin(),
            around.cos() * height.cos(),
        ]
    }
}

/// 从模型往眼睛看时，画面的右、上和朝眼睛的方向。
fn basis(yaw: f32, pitch: f32) -> (Vec3, Vec3, Vec3) {
    let ((sin_yaw, cos_yaw), (sin_pitch, cos_pitch)) = (yaw.sin_cos(), pitch.sin_cos());
    let eye = Vec3::new(cos_pitch * sin_yaw, sin_pitch, cos_pitch * cos_yaw);
    let right = Vec3::new(cos_yaw, 0.0, -sin_yaw);
    (right, eye.cross(right), eye)
}

/// 刚打开时离多远：外框八个角都落在画面的 [`FILL`] 里。转的时候距离不变，免得忽大忽小。
fn fitted(half: Vec3, aspect: f32) -> f32 {
    let (right, up, eye) = basis(HOME.0, HOME.1);
    let reach = (FIELD / 2.0).tan() * FILL;
    corners(half)
        .into_iter()
        .map(|corner| {
            let across = corner.dot(right).abs() / aspect.max(0.01);
            corner.dot(eye) + across.max(corner.dot(up).abs()) / reach
        })
        .fold(0.0, f32::max)
}

fn corners(half: Vec3) -> [Vec3; 8] {
    std::array::from_fn(|index| {
        let side = |bit: usize| if index >> bit & 1 == 1 { 1.0 } else { -1.0 };
        half * Vec3::new(side(0), side(1), side(2))
    })
}

type Point = (f32, f32);

/// 画面上的外框：十二条边，和宽、深、高各写在哪。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Outline {
    pub lines: Vec<[Point; 2]>,
    pub labels: [Point; 3],
}

/// 外框离画面中心再往外多少写字。
const LABEL_GAP: f32 = 44.0;

/// 算法：八个角投到画面上，只差一位的两个角连成一条边；宽和深写在四条平行边里画面上最靠下的那条外面，
/// 高写在最靠右的那条外面。有角在眼睛后面时（放得很大）不画。
pub(crate) fn outline(camera: &OrbitCamera, half: Vec3, size: (f32, f32)) -> Option<Outline> {
    let project = camera.view_proj(size.0 / size.1.max(1.0));
    let mut points = [(0.0, 0.0); 8];
    for (point, corner) in points.iter_mut().zip(corners(half)) {
        let clip = project * corner.extend(1.0);
        if clip.w <= camera.near {
            return None;
        }
        *point = (
            (clip.x / clip.w + 1.0) / 2.0 * size.0,
            (1.0 - clip.y / clip.w) / 2.0 * size.1,
        );
    }
    let along = |bit: usize| {
        (0..8usize)
            .filter(move |index| index >> bit & 1 == 0)
            .map(move |index| [index, index | 1 << bit])
    };
    let line = |ends: [usize; 2]| ends.map(|end| points[end]);
    let middle = |[a, b]: [Point; 2]| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    let sum = points
        .iter()
        .fold((0.0, 0.0), |sum, one| (sum.0 + one.0, sum.1 + one.1));
    let centre = (sum.0 / 8.0, sum.1 / 8.0);
    let label = |bit: usize| {
        let middles = along(bit).map(line).map(middle);
        let at = middles
            .max_by(|a, b| match bit {
                1 => a.0.total_cmp(&b.0),
                _ => a.1.total_cmp(&b.1),
            })
            .unwrap_or(centre);
        let (dx, dy) = (at.0 - centre.0, at.1 - centre.1);
        let far = dx.hypot(dy).max(1.0);
        (at.0 + dx / far * LABEL_GAP, at.1 + dy / far * LABEL_GAP)
    };
    Some(Outline {
        lines: (0..3).flat_map(along).map(line).collect(),
        labels: [label(0), label(2), label(1)],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 八个角都在画面里，最远的角离边不多不少。
    #[test]
    fn the_first_view_fits_the_stage() {
        for half in [Vec3::new(0.5, 0.7, 0.5), Vec3::new(0.05, 0.99, 0.1)] {
            for size in [(832.0, 804.0), (1440.0, 900.0), (300.0, 900.0)] {
                let camera = View::default().camera(half, size.0 / size.1);
                let shape = outline(&camera, half, size).expect("在眼前");
                assert_eq!(shape.lines.len(), 12);
                let reach = shape.lines.iter().flatten().map(|(x, y)| {
                    let (x, y) = (x / size.0 * 2.0 - 1.0, y / size.1 * 2.0 - 1.0);
                    x.abs().max(y.abs())
                });
                let reach = reach.fold(0.0, f32::max);
                assert!(
                    (FILL - 0.02..FILL + 0.02).contains(&reach),
                    "{size:?} {reach}"
                );
            }
        }
    }

    /// 放大时指针底下的地方不动，缩回去回到正中。
    #[test]
    fn zooming_keeps_the_place_under_the_pointer() {
        let half = Vec3::new(0.6, 0.6, 0.5);
        let mut view = View::default();
        let (right, up, _) = basis(view.yaw, view.pitch);
        let at = (0.3, -0.2);
        let reach = fitted(half, 1.0) * (FIELD / 2.0).tan();
        let place = (right * at.0 + up * at.1) * reach;
        view.zoom(2.0, at, half, 1.0);
        let seen = view.camera(half, 1.0).view_proj(1.0) * place.extend(1.0);
        assert!((seen.x / seen.w - at.0).abs() < 1e-3, "{seen:?}");
        assert!((seen.y / seen.w - at.1).abs() < 1e-3, "{seen:?}");
        view.zoom(0.1, at, half, 1.0);
        assert_eq!(view.target, Vec3::ZERO);
        assert_eq!(view.zoom, ZOOM.0);
    }

    #[test]
    fn sides_are_written_in_a_readable_unit() {
        let written = |sides, metres| {
            let (sides, unit) = measured(sides, metres);
            format!("{} {unit}", sides.join(" "))
        };
        assert_eq!(written([0.77, 0.85, 0.95], Some(1.0)), "77 85 95 厘米");
        assert_eq!(written([2.5, 0.5, 12.0], Some(1.0)), "2.5 0.5 12 米");
        assert_eq!(written([0.004, 0.002, 0.001], Some(1.0)), "4 2 1 毫米");
        assert_eq!(written([20.0, 5.25, 0.126], None), "20 5.2 0.13 ");
    }
}
