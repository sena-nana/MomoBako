//! 读出来的模型：按材质分好的三角形，加上文件里数得出来的情况。各格式的读取都往这里放。

use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::path::PathBuf;

use crate::math::{bits, face, unit, Bounds, QuickMap, V2, V3};
use crate::picture::Picture;

/// 源文件最多这么多三角形，再多一次调用里读不完。
pub const MAX_TRIANGLES: usize = 12_000_000;
pub const MAX_VERTICES: usize = MAX_TRIANGLES * 3;
/// 坐标超过它就当是坏数据：平方以后会溢出。
const MAX_POSITION: f32 = 1e15;
/// 角比它多的多边形不找凹角，直接按扇形切。
const MAX_CLIPPED_CORNERS: usize = 128;

pub const TOO_BIG: &str = "模型太大，超过 1200 万个三角形";

pub const TOO_MANY: &str = "摆放的零件太多";

/// 朝上的轴。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Up {
    #[default]
    Y,
    Z,
}

/// 模型引用的一张外部图片。
#[derive(Clone, Debug, PartialEq)]
pub struct Texture {
    pub name: String,
    /// 找到了才有。
    pub path: Option<PathBuf>,
}

/// 文件自己说得出来的情况，不算后来抽稀和补的。
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub title: String,
    pub license: String,
    pub triangles: u64,
    pub vertices: u64,
    pub materials: usize,
    pub textures: Vec<Texture>,
    pub embedded_textures: usize,
    /// 有没有骨骼；格式本身放不下骨骼的没有。
    pub rigged: Option<bool>,
    pub animations: Vec<String>,
    pub animation_count: usize,
    pub up: Up,
    /// 一个单位是多少米。
    pub metres: Option<f64>,
    pub unit: &'static str,
    /// 三个轴向的大小，用文件自己的单位。
    pub size: Option<V3>,
    /// 写着要用的材质库有没找到、没读成的，贴图数还说不准。
    pub waiting: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material {
    /// 线性颜色和不透明度。
    pub color: [f32; 4],
    pub picture: Option<usize>,
    pub double_sided: bool,
    pub see_through: bool,
}

impl Material {
    /// 文件没说颜色的画成浅灰，白的在浅色背景上看不清边。
    pub const PLAIN: [f32; 4] = [0.58, 0.60, 0.63, 1.0];
}

impl Default for Material {
    fn default() -> Self {
        Self {
            color: [1.0; 4],
            picture: None,
            double_sided: false,
            see_through: false,
        }
    }
}

/// 同一材质的一批三角形。`normals` 为空表示文件没给，`colors` 为空表示没有顶点色。
#[derive(Clone, Debug, Default)]
pub struct Part {
    pub material: usize,
    pub positions: Vec<V3>,
    pub normals: Vec<V3>,
    pub uvs: Vec<V2>,
    /// 屏幕颜色。
    pub colors: Vec<[u8; 3]>,
    pub indices: Vec<u32>,
}

/// 往 [`Part`] 里放的一个顶点。
#[derive(Clone, Copy, Debug, Default)]
pub struct Vertex {
    pub position: V3,
    pub normal: Option<V3>,
    pub uv: V2,
    pub color: Option<[u8; 3]>,
}

impl Part {
    /// 放一个顶点，交回它的序号。坐标不是数的放成原点，由 `bad` 告诉调用方扔掉用到它的三角形。
    pub fn put(&mut self, vertex: Vertex) -> u32 {
        let at = self.positions.len() as u32;
        self.positions.push(vertex.position);
        let number = |value: f32| if value.is_finite() { value } else { 0.0 };
        self.uvs.push(vertex.uv.map(number));
        if let Some(normal) = vertex.normal {
            // 写坏的法线先记成零，收尾时用面法线补。
            self.normals.push(unit(normal).unwrap_or_default());
        }
        if let Some(color) = vertex.color {
            self.colors.push(color);
        }
        at
    }

    /// 接上另一批，两批要一样有没有法线、顶点色。
    fn append(&mut self, mut other: Part) {
        let shift = self.positions.len() as u32;
        self.positions.append(&mut other.positions);
        self.normals.append(&mut other.normals);
        self.uvs.append(&mut other.uvs);
        self.colors.append(&mut other.colors);
        let indices = other.indices.iter().map(|index| index + shift);
        self.indices.extend(indices);
    }

    pub fn corners(&self, triangle: usize) -> [usize; 3] {
        [0, 1, 2].map(|corner| self.indices[triangle * 3 + corner] as usize)
    }

    pub fn triangles(&self) -> usize {
        self.indices.len() / 3
    }
}

pub fn is_position(position: V3) -> bool {
    position.iter().all(|value| value.abs() < MAX_POSITION)
}

#[derive(Debug, Default)]
pub struct Model {
    pub facts: Facts,
    pub parts: Vec<Part>,
    pub materials: Vec<Material>,
    pub pictures: Vec<Picture>,
    /// 格式没说单面双面，按双面处理；面数放不下时可以退回单面。
    pub sides_unknown: bool,
    /// 正面朝 -Z 的老 VRM，画的时候要转过来。
    pub faces_back: bool,
    found: QuickMap<(usize, bool, bool), usize>,
    vertices: usize,
    triangles: usize,
}

impl Model {
    pub fn new(facts: Facts) -> Self {
        Self {
            facts,
            ..Self::default()
        }
    }

    /// 放这种材质的那一批：有没有法线、有没有顶点色不同的分开放。
    pub fn part(&mut self, material: usize, normals: bool, colors: bool) -> &mut Part {
        let at = *self
            .found
            .entry((material, normals, colors))
            .or_insert_with(|| {
                self.parts.push(Part {
                    material,
                    ..Part::default()
                });
                self.parts.len() - 1
            });
        &mut self.parts[at]
    }

    /// 收下解好的贴图。没解开的，用它的材质退回自己的颜色。
    pub fn keep_pictures(&mut self, pictures: Vec<Option<Picture>>) {
        let mut places = Vec::new();
        for picture in pictures {
            places.push(picture.map(|picture| {
                self.pictures.push(picture);
                self.pictures.len() - 1
            }));
        }
        for material in &mut self.materials {
            material.picture = material
                .picture
                .and_then(|at| places.get(at).copied().flatten());
        }
    }

    /// 要再放这么多以前先算账，超过上限就不读了。
    pub fn reserve(&mut self, vertices: usize, triangles: usize) -> Result<(), String> {
        self.vertices = self.vertices.saturating_add(vertices);
        self.triangles = self.triangles.saturating_add(triangles);
        if self.vertices > MAX_VERTICES || self.triangles > MAX_TRIANGLES {
            return Err(TOO_BIG.into());
        }
        Ok(())
    }

    /// 看着一样的材质并成一种，三角形放到一起。
    ///
    /// 宿主给每批三角形各放一份贴图，几百种材质共用一张图集的模型不并就要占几个 GB。
    pub fn merge_materials(&mut self) {
        let mut same = HashMap::<_, usize>::new();
        let mut parts: Vec<Part> = Vec::with_capacity(self.parts.len());
        for part in self.parts.drain(..) {
            let look = &self.materials[part.material];
            let key = (
                look.color.map(f32::to_bits),
                (look.picture, look.double_sided, look.see_through),
                (part.normals.is_empty(), part.colors.is_empty()),
            );
            match same.entry(key) {
                Entry::Occupied(at) => parts[*at.get()].append(part),
                Entry::Vacant(place) => {
                    place.insert(parts.len());
                    parts.push(part);
                }
            }
        }
        self.parts = parts;
    }

    /// 读完以后：去掉空的部分，量大小。一个三角形都没有的画不出来。
    pub fn finish(mut self) -> Result<Self, String> {
        self.found.clear();
        self.parts.retain(|part| !part.indices.is_empty());
        if self.parts.is_empty() {
            return Err("里面没有能画的面".into());
        }
        let mut bounds = Bounds::EMPTY;
        for part in &self.parts {
            for index in &part.indices {
                bounds.put(part.positions[*index as usize]);
            }
        }
        self.facts.size = bounds.size();
        Ok(self)
    }
}

/// 一份顶点带着变换往里放时的收集器：只放真正用到的顶点，多个图元共用一大块顶点时不会各抄一整份。
pub struct Collector {
    known: QuickMap<u32, (u32, bool)>,
    corners: Vec<(u32, bool)>,
}

impl Collector {
    pub fn new() -> Self {
        Self {
            known: QuickMap::default(),
            corners: Vec::new(),
        }
    }

    /// 放一个三角形。`read` 按源序号给出顶点，给不出来（越界、坐标不是数）的三角形不要。
    pub fn triangle(
        &mut self,
        part: &mut Part,
        source: [u32; 3],
        flipped: bool,
        mut read: impl FnMut(u32) -> Option<Vertex>,
    ) {
        if source[0] == source[1] || source[1] == source[2] || source[0] == source[2] {
            return;
        }
        self.corners.clear();
        for index in source {
            let corner = *self.known.entry(index).or_insert_with(|| {
                match read(index).filter(|vertex| is_position(vertex.position)) {
                    Some(vertex) => (part.put(vertex), true),
                    None => (0, false),
                }
            });
            self.corners.push(corner);
        }
        if self.corners.iter().all(|(_, good)| *good) {
            let [a, b, c] = [0, 1, 2].map(|at| self.corners[at].0);
            let ordered = if flipped { [a, c, b] } else { [a, b, c] };
            part.indices.extend_from_slice(&ordered);
        }
    }
}

/// 把一个多边形切成三角形，交回每个三角形三个角在多边形里的序号。
///
/// 凸的按扇形切；有凹角的用「切耳朵」：找一个凸角，里面没有别的角，就切下来。找不到（自己和自己相交）时
/// 剩下的按扇形切。
pub fn triangulate(points: &[V3], mut put: impl FnMut([usize; 3])) {
    let count = points.len();
    let mut fan = |left: &[usize]| {
        for at in 2..left.len() {
            put([left[0], left[at - 1], left[at]]);
        }
    };
    let all = (0..count).collect::<Vec<_>>();
    if !(4..=MAX_CLIPPED_CORNERS).contains(&count) {
        return fan(&all);
    }
    // 整个多边形的法线，每条边都算进去，凹的也对。
    let mut normal = [0.0; 3];
    for at in 1..count - 1 {
        normal = crate::math::add(normal, face(points[0], points[at], points[at + 1]));
    }
    let Some(normal) = unit(normal) else {
        return fan(&all);
    };
    let turns = |a: usize, b: usize, c: usize| {
        crate::math::dot(face(points[a], points[b], points[c]), normal)
    };
    let convex = (0..count).all(|at| turns(at, (at + 1) % count, (at + 2) % count) >= 0.0);
    if convex {
        return fan(&all);
    }
    let mut left = all;
    let mut ears = Vec::with_capacity(count);
    while left.len() > 3 {
        let size = left.len();
        let ear = (0..size).find(|&at| {
            let [a, b, c] = [
                left[(at + size - 1) % size],
                left[at],
                left[(at + 1) % size],
            ];
            turns(a, b, c) > 0.0
                && !left.iter().any(|&other| {
                    ![a, b, c].contains(&other)
                        && turns(a, b, other) >= 0.0
                        && turns(b, c, other) >= 0.0
                        && turns(c, a, other) >= 0.0
                })
        });
        let Some(at) = ear else {
            break;
        };
        ears.push([
            left[(at + size - 1) % size],
            left[at],
            left[(at + 1) % size],
        ]);
        left.remove(at);
    }
    fan(&left);
    ears.into_iter().for_each(put);
}

/// 补上没有的法线。
///
/// 位置相同的顶点先并到一起，每个角再把周围夹角不大的面的法线按面积加权平均：弧面看着是圆的，
/// 折角仍然是折角。折角两边的法线不同，顶点从那里分开。
pub fn smooth(part: &mut Part) {
    /// 两个面的夹角不到 35 度就当成同一片弧面。
    const CREASE: f32 = 0.819;
    /// 一个点周围的面最多看这么多，扇心上挤着几万个面时不会慢成平方。
    const MOST_AROUND: usize = 128;

    let faces = (0..part.triangles())
        .map(|triangle| {
            let [a, b, c] = part.corners(triangle).map(|at| part.positions[at]);
            face(a, b, c)
        })
        .collect::<Vec<_>>();
    let units = faces
        .iter()
        .map(|normal| unit(*normal).unwrap_or_default())
        .collect::<Vec<_>>();
    let mut points = QuickMap::<[u32; 3], u32>::default();
    let point_of = part
        .positions
        .iter()
        .map(|position| {
            let next = points.len() as u32;
            *points.entry(bits(*position)).or_insert(next)
        })
        .collect::<Vec<_>>();
    // 每个点周围有哪些面，按点排成一条。
    let mut starts = vec![0_u32; points.len() + 1];
    for index in &part.indices {
        starts[point_of[*index as usize] as usize + 1] += 1;
    }
    drop(points);
    for at in 1..starts.len() {
        starts[at] += starts[at - 1];
    }
    let mut filled = starts.clone();
    let mut around = vec![0_u32; part.indices.len()];
    for (corner, index) in part.indices.iter().enumerate() {
        let slot = &mut filled[point_of[*index as usize] as usize];
        around[*slot as usize] = (corner / 3) as u32;
        *slot += 1;
    }
    let mut out = Part {
        material: part.material,
        indices: Vec::with_capacity(part.indices.len()),
        ..Part::default()
    };
    type Key = ([u32; 3], [u32; 2], [u32; 3], [u8; 3]);
    let mut known = QuickMap::<Key, u32>::default();
    for (corner, index) in part.indices.iter().enumerate() {
        let index = *index as usize;
        let own = units[corner / 3];
        let point = point_of[index] as usize;
        let near = &around[starts[point] as usize..starts[point + 1] as usize];
        let mut sum = faces[corner / 3];
        if near.len() <= MOST_AROUND {
            sum = [0.0; 3];
            for other in near {
                if crate::math::dot(units[*other as usize], own) >= CREASE {
                    sum = crate::math::add(sum, faces[*other as usize]);
                }
            }
        }
        let normal = unit(sum).or_else(|| unit(own)).unwrap_or([0.0, 1.0, 0.0]);
        let color = part.colors.get(index).copied();
        let vertex = Vertex {
            position: part.positions[index],
            normal: Some(normal),
            uv: part.uvs[index],
            color,
        };
        let key = (
            bits(vertex.position),
            bits(vertex.uv),
            bits(normal),
            color.unwrap_or_default(),
        );
        let at = *known.entry(key).or_insert_with(|| out.put(vertex));
        out.indices.push(at);
    }
    *part = out;
}

/// 文件给了法线但有几个写坏了，用周围的面补上。
pub fn mend(part: &mut Part) {
    if !part.normals.contains(&[0.0; 3]) {
        return;
    }
    let mut sums = vec![[0.0_f32; 3]; part.positions.len()];
    for triangle in 0..part.triangles() {
        let corners = part.corners(triangle);
        let [a, b, c] = corners.map(|at| part.positions[at]);
        let normal = face(a, b, c);
        for at in corners {
            sums[at] = crate::math::add(sums[at], normal);
        }
    }
    for (normal, sum) in part.normals.iter_mut().zip(sums) {
        if *normal == [0.0; 3] {
            *normal = unit(sum).unwrap_or([0.0, 1.0, 0.0]);
        }
    }
}
