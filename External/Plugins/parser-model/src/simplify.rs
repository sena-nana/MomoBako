//! 抽稀：面太多时按格子把顶点并起来（顶点聚类）。
//!
//! 把包围盒切成小方格，落在同一格的顶点都挪到它们的平均位置，三个角落进同一格或只剩两格的三角形消失。
//! 位置只看格子，不同材质的交界、贴图的接缝两边挪到同一点，不会裂开；朝向或贴图坐标差得远的顶点仍然
//! 分开，折角和接缝留得住。格子多大先数再定：数一遍只要给每个顶点算格号，很快。

use crate::math::{add, scaled, unit, Bounds, QuickMap, V2, V3};
use crate::model::{Model, Part, Vertex};

/// 一条边最多切这么多格，格号的三个分量各占 21 位。
const MOST_CELLS: f64 = 2_000_000.0;
const TRIES: usize = 12;

struct Grid {
    low: V3,
    cell: f64,
}

impl Grid {
    fn cell(&self, position: V3) -> u64 {
        [0, 1, 2].iter().fold(0, |id, axis| {
            let offset = f64::from(position[*axis]) - f64::from(self.low[*axis]);
            id << 21 | (offset / self.cell) as u64
        })
    }

    /// 剩下多少个三角形；双面的要写两份，算两个。
    fn left(&self, model: &Model) -> usize {
        let mut left = 0;
        let mut cells = Vec::new();
        for part in &model.parts {
            cells.clear();
            cells.extend(part.positions.iter().map(|position| self.cell(*position)));
            let kept = (0..part.triangles()).filter(|triangle| {
                let [a, b, c] = part.corners(*triangle).map(|at| cells[at]);
                a != b && b != c && a != c
            });
            left += kept.count() * model.copies(part);
        }
        left
    }
}

/// 抽到最多 `most` 个三角形。没有超过的不动，交回有没有抽过。
pub fn simplify(model: &mut Model, most: usize) -> bool {
    let total = model.written();
    if total <= most {
        return false;
    }
    let mut bounds = Bounds::EMPTY;
    for position in model.parts.iter().flat_map(|part| &part.positions) {
        bounds.put(*position);
    }
    let longest = bounds
        .size()
        .unwrap_or_default()
        .into_iter()
        .fold(0.0, f32::max);
    if longest <= 0.0 {
        return false;
    }
    let longest = f64::from(longest) * 1.000_001;
    // 剩下的数目大约跟着格子边长的平方走，照这个往目标靠，留在目标的九成到十成之间就停。
    let (mut fine, mut coarse) = (longest / MOST_CELLS, longest / 2.0);
    let mut cell = longest / (most as f64 / 4.0).sqrt();
    let mut best = coarse;
    for _ in 0..TRIES {
        let grid = Grid {
            low: bounds.low,
            cell,
        };
        let left = grid.left(model);
        if left > most {
            fine = cell;
        } else {
            (coarse, best) = (cell, cell);
            if left as f64 > most as f64 * 0.9 {
                break;
            }
        }
        let guess = cell * (left as f64 / (most as f64 * 0.95)).sqrt();
        cell = if guess > fine && guess < coarse {
            guess
        } else {
            (fine * coarse).sqrt()
        };
    }
    cluster(
        model,
        &Grid {
            low: bounds.low,
            cell: best,
        },
    );
    true
}

/// 按格子并起来。
fn cluster(model: &mut Model, grid: &Grid) {
    // 先算每一格的位置，全部材质一起平均。
    let mut centers = QuickMap::<u64, ([f64; 3], u32)>::default();
    for position in model.parts.iter().flat_map(|part| &part.positions) {
        let (sum, count) = centers.entry(grid.cell(*position)).or_default();
        for (sum, value) in sum.iter_mut().zip(position) {
            *sum += f64::from(*value);
        }
        *count += 1;
    }
    for part in &mut model.parts {
        let old = std::mem::take(part);
        let mut sums = Vec::<Sum>::new();
        let mut known = QuickMap::<(u64, u8, [i32; 2]), u32>::default();
        let mut cells = Vec::with_capacity(old.positions.len());
        let mut places = Vec::with_capacity(old.positions.len());
        for (at, position) in old.positions.iter().enumerate() {
            let cell = grid.cell(*position);
            let normal = old.normals.get(at).copied();
            let key = (cell, normal.map_or(0, side), patch(old.uvs[at]));
            let place = *known.entry(key).or_insert_with(|| {
                sums.push(Sum::default());
                sums.len() as u32 - 1
            });
            sums[place as usize].put(&old, at);
            cells.push(cell);
            places.push(place);
        }
        *part = Part {
            material: old.material,
            ..Part::default()
        };
        let mut moved = vec![u32::MAX; sums.len()];
        for triangle in 0..old.triangles() {
            let corners = old.corners(triangle);
            let [a, b, c] = corners.map(|at| cells[at]);
            if a == b || b == c || a == c {
                continue;
            }
            for at in corners {
                let place = places[at] as usize;
                if moved[place] == u32::MAX {
                    let (sum, count) = centers[&cells[at]];
                    let center = sum.map(|value| (value / f64::from(count)) as f32);
                    moved[place] = part.put(sums[place].vertex(center, &old));
                }
                part.indices.push(moved[place]);
            }
        }
    }
    model.parts.retain(|part| !part.indices.is_empty());
}

/// 法线朝着六个方向里的哪一个。
fn side(normal: V3) -> u8 {
    let axis = (1..3).fold(0, |most, axis| {
        if normal[axis].abs() > normal[most].abs() {
            axis
        } else {
            most
        }
    });
    axis as u8 * 2 + u8::from(normal[axis] < 0.0)
}

/// 贴图坐标落在哪一小块。同一格里差过一小块的多半是接缝两边，平均了会糊。
fn patch(uv: V2) -> [i32; 2] {
    uv.map(|value| (value * 24.0).floor() as i32)
}

/// 并到一起的几个顶点。
#[derive(Clone, Copy, Default)]
struct Sum {
    normal: V3,
    uv: V2,
    color: V3,
    count: f32,
}

impl Sum {
    fn put(&mut self, part: &Part, at: usize) {
        if let Some(normal) = part.normals.get(at) {
            self.normal = add(self.normal, *normal);
        }
        if let Some(color) = part.colors.get(at) {
            self.color = add(self.color, color.map(f32::from));
        }
        let uv = part.uvs[at];
        self.uv = [self.uv[0] + uv[0], self.uv[1] + uv[1]];
        self.count += 1.0;
    }

    fn vertex(&self, position: V3, part: &Part) -> Vertex {
        let share = 1.0 / self.count.max(1.0);
        Vertex {
            position,
            normal: (!part.normals.is_empty()).then(|| unit(self.normal).unwrap_or_default()),
            uv: self.uv.map(|value| value * share),
            color: (!part.colors.is_empty())
                .then(|| scaled(self.color, share).map(|value| value.round() as u8)),
        }
    }
}
