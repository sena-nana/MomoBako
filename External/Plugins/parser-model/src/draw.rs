//! 缩略图：不用显卡，自己把三角形画成像素。
//!
//! 从右前方略往下看，稍带一点透视。先算出模型在画面里占多大，画布的长宽跟着它走，模型占到八成。每个
//! 像素比远近留最近的一层；画面按几倍大画再平均缩小，边缘才平滑。半透明的最后从远到近叠上去。

use image::{Rgb, RgbImage};

use crate::math::{add, cross, dot, scaled, sub, to_linear, to_screen, unit, Bounds, V2, V3};
use crate::model::{Material, Model, Part, Up};
use crate::picture::Picture;

/// 背景从上到下的颜色。
const TOP: [u8; 3] = [0xF4, 0xF5, 0xF7];
const BOTTOM: [u8; 3] = [0xE3, 0xE6, 0xEB];
/// 相机往右绕、往上抬的角度。
const TURN: f32 = 33.0;
const LIFT: f32 = 20.0;
/// 相机离模型中心几倍半径。
const DISTANCE: f32 = 4.2;
/// 模型占画面的几成。
const FILL: f32 = 0.8;
/// 画布的宽高比，太瘦和太扁的模型不跟到底。
const NARROWEST: f32 = 0.8;
const WIDEST: f32 = 1.25;
const EDGES: std::ops::RangeInclusive<u32> = 16..=1024;

/// 天光、地面反光和主光的强度。
const SKY: V3 = [0.44, 0.46, 0.50];
const GROUND: V3 = [0.24, 0.23, 0.23];
const SUN: V3 = [0.70, 0.68, 0.64];

/// 画成一张图，长边是 `edge`。
pub fn draw(model: &Model, edge: u32) -> RgbImage {
    let edge = edge.clamp(*EDGES.start(), *EDGES.end());
    let fine = if edge > 640 { 2 } else { 3 };
    let view = View::of(model);
    let (width, height, frame) = view.frame(model, edge);
    let mut canvas = Canvas::new((width * fine) as usize, (height * fine) as usize);
    let frame = frame.map(|value| value * fine as f32);
    let pictures = model.pictures.iter().map(Texture::of).collect::<Vec<_>>();
    let mut veils = Vec::new();
    for (at, part) in model.parts.iter().enumerate() {
        let look = Look::of(&model.materials[part.material], &pictures);
        let corners = view.corners(part, frame);
        for triangle in 0..part.triangles() {
            let points = part.corners(triangle).map(|at| corners[at]);
            canvas.triangle(&points, &look, &view, false);
            if look.material.see_through {
                veils.push((
                    points.iter().map(|point| point.near).sum::<f32>(),
                    at,
                    triangle,
                ));
            }
        }
    }
    veils.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, at, triangle) in veils {
        let part = &model.parts[at];
        let look = Look::of(&model.materials[part.material], &pictures);
        let points = part
            .corners(triangle)
            .map(|at| view.corner(part, at, frame));
        canvas.triangle(&points, &look, &view, true);
    }
    canvas.shrink(width, height, fine)
}

/// 变换到画面里的一个顶点。
#[derive(Clone, Copy)]
struct Corner {
    x: f32,
    y: f32,
    /// 离相机的距离的倒数，在画面里是线性的，越大越近。
    near: f32,
    normal: V3,
    uv: V2,
}

/// 相机：模型怎么转正，三根轴朝哪里。
struct View {
    up: Up,
    back: bool,
    right: V3,
    above: V3,
    toward: V3,
    sun: V3,
    center: V3,
    radius: f32,
}

impl View {
    fn of(model: &Model) -> Self {
        let (turn, lift) = (TURN.to_radians(), LIFT.to_radians());
        let toward = [turn.sin() * lift.cos(), lift.sin(), turn.cos() * lift.cos()];
        let right = [turn.cos(), 0.0, -turn.sin()];
        let above = cross(toward, right);
        // 主光在相机的右上方。
        let sun = add(
            add(scaled(right, 0.5), scaled(above, 0.7)),
            scaled(toward, 0.8),
        );
        let mut view = Self {
            up: model.facts.up,
            back: model.faces_back,
            right,
            above,
            toward,
            sun: unit(sun).unwrap_or(toward),
            center: [0.0; 3],
            radius: 1.0,
        };
        let mut bounds = Bounds::EMPTY;
        for position in model.parts.iter().flat_map(|part| &part.positions) {
            bounds.put(view.upright(*position));
        }
        let size = bounds.size().unwrap_or_default();
        view.center = add(bounds.low, scaled(size, 0.5));
        let most = size.into_iter().fold(0.0, f32::max).max(f32::MIN_POSITIVE);
        let part = scaled(size, 1.0 / most);
        view.radius = dot(part, part).sqrt().max(1.0) * 0.5 * most;
        view
    }

    /// 转成 Y 朝上、正面朝 +Z。
    fn upright(&self, [x, y, z]: V3) -> V3 {
        let [x, y, z] = match self.up {
            Up::Y => [x, y, z],
            Up::Z => [x, z, -y],
        };
        if self.back {
            [-x, y, -z]
        } else {
            [x, y, z]
        }
    }

    /// 画面里的位置（还没放大）和远近。
    fn project(&self, position: V3) -> (f32, f32, f32) {
        let offset = scaled(sub(self.upright(position), self.center), 1.0 / self.radius);
        let near = 1.0 / (DISTANCE - dot(offset, self.toward)).max(0.1);
        (
            dot(offset, self.right) * near,
            -dot(offset, self.above) * near,
            near,
        )
    }

    /// 画布多大，以及画面里的位置要怎么放大和平移：放大几倍、横移、竖移。
    fn frame(&self, model: &Model, edge: u32) -> (u32, u32, [f32; 3]) {
        let mut bounds = Bounds::EMPTY;
        for position in model.parts.iter().flat_map(|part| &part.positions) {
            let (x, y, _) = self.project(*position);
            bounds.put([x, y, 0.0]);
        }
        let [wide, high, _] = bounds
            .size()
            .unwrap_or([1.0; 3])
            .map(|value| value.max(1e-6));
        let shape = (wide / high).clamp(NARROWEST, WIDEST);
        let edge = edge as f32;
        let (width, height) = if shape >= 1.0 {
            (edge, (edge / shape).round())
        } else {
            ((edge * shape).round(), edge)
        };
        let scale = FILL * (width / wide).min(height / high);
        let middle = |axis: usize| (bounds.low[axis] + bounds.high[axis]) * 0.5 * scale;
        let shift = [width * 0.5 - middle(0), height * 0.5 - middle(1)];
        (width as u32, height as u32, [scale, shift[0], shift[1]])
    }

    fn corner(&self, part: &Part, at: usize, [scale, x_shift, y_shift]: [f32; 3]) -> Corner {
        let (x, y, near) = self.project(part.positions[at]);
        Corner {
            x: x * scale + x_shift,
            y: y * scale + y_shift,
            near,
            normal: self.upright(part.normals[at]),
            uv: part.uvs[at],
        }
    }

    fn corners(&self, part: &Part, frame: [f32; 3]) -> Vec<Corner> {
        (0..part.positions.len())
            .map(|at| self.corner(part, at, frame))
            .collect()
    }

    /// 一个朝向收到多少光：天光和地面反光按朝上朝下混，再加主光。
    fn light(&self, normal: V3) -> V3 {
        let sky = normal[1] * 0.5 + 0.5;
        // 背光面不是一刀切黑，明暗交界往后绕一点。
        let sun = ((dot(normal, self.sun) + 0.15) / 1.15).max(0.0);
        [0, 1, 2].map(|c| GROUND[c] + (SKY[c] - GROUND[c]) * sky + SUN[c] * sun)
    }
}

/// 一种材质画起来要用的。
struct Look<'a> {
    material: &'a Material,
    texture: Option<&'a Texture>,
}

impl<'a> Look<'a> {
    fn of(material: &'a Material, pictures: &'a [Texture]) -> Self {
        Self {
            material,
            texture: material.picture.and_then(|at| pictures.get(at)),
        }
    }
}

/// 贴图和它一层层缩小一半的版本：远处的贴图从小的取，不会闪出杂点。
struct Texture {
    levels: Vec<Level>,
}

struct Level {
    width: usize,
    height: usize,
    /// 线性颜色和不透明度。
    pixels: Vec<[f32; 4]>,
}

impl Texture {
    fn of(picture: &Picture) -> Self {
        let table = (0..=255_u8).map(|value| to_linear(f32::from(value) / 255.0));
        let table = table.collect::<Vec<_>>();
        let pixels = picture.image.pixels().map(|pixel| {
            let [r, g, b, a] = pixel.0;
            let [r, g, b] = [r, g, b].map(|value| table[value as usize]);
            [r, g, b, f32::from(a) / 255.0]
        });
        let mut levels = vec![Level {
            width: picture.image.width() as usize,
            height: picture.image.height() as usize,
            pixels: pixels.collect(),
        }];
        while let Some(small) = levels.last().and_then(Level::half) {
            levels.push(small);
        }
        Self { levels }
    }

    /// 取一点的颜色，坐标超出就重复，四个像素之间插值。
    fn sample(&self, uv: V2, level: usize) -> [f32; 4] {
        let level = &self.levels[level.min(self.levels.len() - 1)];
        let place = |value: f32, size: usize| {
            let at = (value - value.floor()) * size as f32 - 0.5;
            let low = at.floor();
            let first = (low as isize).rem_euclid(size as isize) as usize;
            (first, (first + 1) % size, at - low)
        };
        let (left, right, x) = place(uv[0], level.width);
        let (top, bottom, y) = place(uv[1], level.height);
        let pixel = |x: usize, y: usize| level.pixels[y * level.width + x];
        let corners = [
            pixel(left, top),
            pixel(right, top),
            pixel(left, bottom),
            pixel(right, bottom),
        ];
        [0, 1, 2, 3].map(|channel| {
            let [a, b, c, d] = corners.map(|corner| corner[channel]);
            let (upper, lower) = (a + (b - a) * x, c + (d - c) * x);
            upper + (lower - upper) * y
        })
    }

    /// 三角形里贴图像素比画面像素密多少，决定从哪一层取。
    fn level(&self, points: &[Corner; 3], area: f32) -> usize {
        let [a, b, c] = points.map(|point| point.uv);
        let uv = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        let size = (self.levels[0].width * self.levels[0].height) as f32;
        let ratio = (uv * size / area).abs();
        if ratio > 1.0 && ratio.is_finite() {
            (0.5 * ratio.log2()).round() as usize
        } else {
            0
        }
    }
}

impl Level {
    fn half(&self) -> Option<Self> {
        if self.width == 1 && self.height == 1 {
            return None;
        }
        let (width, height) = ((self.width / 2).max(1), (self.height / 2).max(1));
        let mut pixels = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let mut sum = [0.0; 4];
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let x = (x * 2 + dx).min(self.width - 1);
                    let y = (y * 2 + dy).min(self.height - 1);
                    for (sum, value) in sum.iter_mut().zip(self.pixels[y * self.width + x]) {
                        *sum += value * 0.25;
                    }
                }
                pixels.push(sum);
            }
        }
        Some(Self {
            width,
            height,
            pixels,
        })
    }
}

/// 画布：每个像素的线性颜色和现在最近的那层有多近。
struct Canvas {
    width: usize,
    height: usize,
    colors: Vec<V3>,
    nears: Vec<f32>,
}

impl Canvas {
    fn new(width: usize, height: usize) -> Self {
        let mut colors = Vec::with_capacity(width * height);
        for y in 0..height {
            let down = (y as f32 + 0.5) / height as f32;
            let color = [0, 1, 2].map(|c| {
                let (top, bottom) = (f32::from(TOP[c]), f32::from(BOTTOM[c]));
                to_linear((top + (bottom - top) * down) / 255.0)
            });
            colors.resize(colors.len() + width, color);
        }
        Self {
            width,
            height,
            colors,
            nears: vec![0.0; width * height],
        }
    }

    /// 画一个三角形。`veil` 为假时只画不透明的像素并记下远近，为真时只把半透明的像素叠上去。
    fn triangle(&mut self, points: &[Corner; 3], look: &Look, view: &View, veil: bool) {
        let [a, b, c] = points;
        // 画面的 Y 朝下，正面的面积是负的。
        let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
        if area == 0.0 || !area.is_finite() || (area > 0.0 && !look.material.double_sided) {
            return;
        }
        let side = if area > 0.0 { -1.0 } else { 1.0 };
        let span = |values: [f32; 3], size: usize| {
            let low = values.into_iter().fold(f32::INFINITY, f32::min);
            let high = values.into_iter().fold(f32::NEG_INFINITY, f32::max);
            let first = (low - 0.5).ceil().max(0.0) as usize;
            let last = (high - 0.5).floor().min(size as f32 - 1.0);
            first..if last < 0.0 { 0 } else { last as usize + 1 }
        };
        let columns = span([a.x, b.x, c.x], self.width);
        let level = look
            .texture
            .map_or(0, |texture| texture.level(points, area));
        for y in span([a.y, b.y, c.y], self.height) {
            let py = y as f32 + 0.5;
            for x in columns.clone() {
                let px = x as f32 + 0.5;
                let share = |from: &Corner, to: &Corner| {
                    ((to.x - from.x) * (py - from.y) - (to.y - from.y) * (px - from.x)) / area
                };
                let shares = [share(b, c), share(c, a), share(a, b)];
                if shares.iter().any(|share| *share < 0.0) {
                    continue;
                }
                let near = shares[0] * a.near + shares[1] * b.near + shares[2] * c.near;
                let at = y * self.width + x;
                if near <= self.nears[at] {
                    continue;
                }
                // 透视下除以远近以后才是线性的。
                let mix = |values: [f32; 3]| {
                    (0..3)
                        .map(|i| values[i] * shares[i] * points[i].near)
                        .sum::<f32>()
                        / near
                };
                let mut color = look.material.color;
                if let Some(texture) = look.texture {
                    let uv = [0, 1].map(|axis| mix(points.map(|point| point.uv[axis])));
                    let texel = texture.sample(uv, level);
                    color = [0, 1, 2, 3].map(|channel| color[channel] * texel[channel]);
                }
                let solid = !look.material.see_through || color[3] > 0.98;
                if solid == veil || color[3] < 0.01 && !solid {
                    continue;
                }
                let normal = [0, 1, 2].map(|axis| mix(points.map(|point| point.normal[axis])));
                let normal = unit(normal).map_or(view.toward, |normal| scaled(normal, side));
                let light = view.light(normal);
                let lit = [0, 1, 2].map(|channel| (color[channel] * light[channel]).min(1.0));
                if veil {
                    let under = self.colors[at];
                    self.colors[at] = add(under, scaled(sub(lit, under), color[3]));
                } else {
                    self.colors[at] = lit;
                    self.nears[at] = near;
                }
            }
        }
    }

    /// 每 `fine`×`fine` 个像素平均成一个。
    fn shrink(&self, width: u32, height: u32, fine: u32) -> RgbImage {
        let fine = fine as usize;
        RgbImage::from_fn(width, height, |x, y| {
            let mut sum = [0.0; 3];
            for row in 0..fine {
                let start = (y as usize * fine + row) * self.width + x as usize * fine;
                for color in &self.colors[start..start + fine] {
                    sum = add(sum, *color);
                }
            }
            let share = 1.0 / (fine * fine) as f32;
            Rgb(sum.map(|value| (to_screen(value * share) * 255.0).round() as u8))
        })
    }
}
