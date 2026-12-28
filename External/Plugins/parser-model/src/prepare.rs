//! 读完以后到写出或画之前要做的：定单双面、抽稀、补法线、把顶点色换成调色板贴图。

use crate::math::{QuickMap, V3};
use crate::model::{mend, smooth, Model, Part, Vertex};
use crate::picture::{palette_spot, Picture};
use crate::simplify::simplify;

/// 预览最多这么多三角形，双面的正反算两个。
pub const MOST_DRAWN: usize = 1_500_000;

impl Model {
    /// 一批三角形要写几份。
    pub fn copies(&self, part: &Part) -> usize {
        1 + usize::from(self.materials[part.material].double_sided)
    }

    /// 一共要写多少个三角形。
    pub fn written(&self) -> usize {
        self.parts
            .iter()
            .map(|part| part.triangles() * self.copies(part))
            .sum()
    }

    /// 收拾成可以写出或画的样子，交回有没有抽稀。
    pub fn prepare(&mut self, most: usize) -> bool {
        self.merge_materials();
        if self.sides_unknown && self.written() > most {
            for material in &mut self.materials {
                material.double_sided = false;
            }
        }
        let simplified = simplify(self, most);
        self.bake_colors();
        for part in &mut self.parts {
            if part.normals.is_empty() {
                smooth(part);
            } else {
                mend(part);
            }
        }
        simplified
    }

    /// 顶点色换成贴图：每个三角形取三个角的平均色，指到调色板上的一格。
    ///
    /// 宿主只认基础色和贴图。每个通道留六位，合起来最多二十六万种，调色板最大 512 见方。
    fn bake_colors(&mut self) {
        let mut spots = QuickMap::<[u8; 3], u32>::default();
        let mut colors = Vec::new();
        let mut baked = Vec::new();
        for (at, part) in self.parts.iter_mut().enumerate() {
            if self.materials[part.material].picture.is_some() {
                part.colors.clear();
            }
            if part.colors.is_empty() {
                continue;
            }
            let old = std::mem::take(part);
            part.material = old.material;
            let mut known = QuickMap::<(u32, u32), u32>::default();
            let mut picks = Vec::new();
            for triangle in 0..old.triangles() {
                let corners = old.corners(triangle);
                let color = average(corners.map(|at| old.colors[at]));
                let pick = *spots.entry(color).or_insert_with(|| {
                    colors.push(color);
                    colors.len() as u32 - 1
                });
                for corner in corners {
                    let index = *known.entry((corner as u32, pick)).or_insert_with(|| {
                        picks.push(pick);
                        part.put(Vertex {
                            position: old.positions[corner],
                            normal: old.normals.get(corner).copied(),
                            ..Vertex::default()
                        })
                    });
                    part.indices.push(index);
                }
            }
            baked.push((at, picks));
        }
        if baked.is_empty() {
            return;
        }
        self.pictures.push(Picture::palette(&colors));
        for (at, picks) in baked {
            let part = &mut self.parts[at];
            let picks = picks
                .iter()
                .map(|pick| palette_spot(*pick as usize, colors.len()));
            part.uvs = picks.collect();
            let mut material = self.materials[part.material];
            material.picture = Some(self.pictures.len() - 1);
            self.materials.push(material);
            part.material = self.materials.len() - 1;
        }
    }
}

/// 三个颜色的平均，每个通道只留六位。
fn average(colors: [[u8; 3]; 3]) -> [u8; 3] {
    let sum: V3 =
        [0, 1, 2].map(|channel| colors.iter().map(|color| f32::from(color[channel])).sum());
    sum.map(|value| {
        let step = (value / 3.0 / 255.0 * 63.0).round();
        (step / 63.0 * 255.0).round() as u8
    })
}
