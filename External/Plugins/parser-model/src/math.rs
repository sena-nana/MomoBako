//! 向量、仿射变换和快速哈希。变换用 f64 算，层级套得深时误差不会积累到看得出来。

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

pub type V2 = [f32; 2];
pub type V3 = [f32; 3];

pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub fn scaled(a: V3, by: f32) -> V3 {
    a.map(|value| value * by)
}

pub fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// 化成单位长；长度是零或不是数的没有。先除以最大的分量，极小和极大的都不会溢出。
pub fn unit(a: V3) -> Option<V3> {
    let most = a.iter().fold(0.0_f32, |most, value| most.max(value.abs()));
    if !(most > 0.0 && most.is_finite()) {
        return None;
    }
    let a = scaled(a, 1.0 / most);
    let length = dot(a, a).sqrt();
    (length.is_finite() && length > 0.0).then(|| scaled(a, 1.0 / length))
}

/// 三角形的面法线，没有化成单位长：长度是面积的两倍。用 f64 减，离原点远的小三角形不会变成零。
pub fn face(a: V3, b: V3, c: V3) -> V3 {
    let edge = |to: V3| [0, 1, 2].map(|axis| f64::from(to[axis]) - f64::from(a[axis]));
    let (u, v) = (edge(b), edge(c));
    [
        (u[1] * v[2] - u[2] * v[1]) as f32,
        (u[2] * v[0] - u[0] * v[2]) as f32,
        (u[0] * v[1] - u[1] * v[0]) as f32,
    ]
}

/// 仿射变换：三根轴（列）和平移。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    pub axes: [[f64; 3]; 3],
    pub shift: [f64; 3],
}

impl Affine {
    pub const IDENTITY: Self = Self {
        axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        shift: [0.0; 3],
    };
    pub const ZERO: Self = Self {
        axes: [[0.0; 3]; 3],
        shift: [0.0; 3],
    };

    /// glTF 的 4×4 矩阵，按列存。
    pub fn from_columns(m: &[f64; 16]) -> Self {
        Self {
            axes: [[m[0], m[1], m[2]], [m[4], m[5], m[6]], [m[8], m[9], m[10]]],
            shift: [m[12], m[13], m[14]],
        }
    }

    /// 平移、四元数旋转（x y z w）和缩放。
    pub fn from_parts(shift: [f64; 3], turn: [f64; 4], scale: [f64; 3]) -> Self {
        let length = turn.iter().map(|value| value * value).sum::<f64>().sqrt();
        let [x, y, z, w] = if length > 0.0 {
            turn.map(|value| value / length)
        } else {
            [0.0, 0.0, 0.0, 1.0]
        };
        let mut axes = [
            [
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x * y + z * w),
                2.0 * (x * z - y * w),
            ],
            [
                2.0 * (x * y - z * w),
                1.0 - 2.0 * (x * x + z * z),
                2.0 * (y * z + x * w),
            ],
            [
                2.0 * (x * z + y * w),
                2.0 * (y * z - x * w),
                1.0 - 2.0 * (x * x + y * y),
            ],
        ];
        for (axis, by) in axes.iter_mut().zip(scale) {
            *axis = axis.map(|value| value * by);
        }
        Self { axes, shift }
    }

    fn turn(&self, v: [f64; 3]) -> [f64; 3] {
        [0, 1, 2].map(|row| {
            (0..3)
                .map(|column| self.axes[column][row] * v[column])
                .sum()
        })
    }

    /// 先做 `inner` 再做自己。
    pub fn after(&self, inner: &Self) -> Self {
        let moved = self.turn(inner.shift);
        Self {
            axes: inner.axes.map(|axis| self.turn(axis)),
            shift: [0, 1, 2].map(|row| moved[row] + self.shift[row]),
        }
    }

    pub fn point(&self, v: V3) -> V3 {
        let moved = self.turn(v.map(f64::from));
        [0, 1, 2].map(|row| (moved[row] + self.shift[row]) as f32)
    }

    /// 向量（形变的位移、法线）只转不移。
    pub fn vector(&self, v: V3) -> V3 {
        self.turn(v.map(f64::from)).map(|value| value as f32)
    }

    /// 逆转置，法线用它变换：不等比缩放时法线仍然垂直于面。压扁成平面的退回原来的轴。
    pub fn for_normals(&self) -> Self {
        let [a, b, c] = self.axes;
        let cross = |u: [f64; 3], v: [f64; 3]| {
            [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ]
        };
        let sign = if self.mirrored() { -1.0 } else { 1.0 };
        Self {
            axes: [cross(b, c), cross(c, a), cross(a, b)].map(|axis| axis.map(|x| x * sign)),
            shift: [0.0; 3],
        }
    }

    pub fn determinant(&self) -> f64 {
        let [a, b, c] = self.axes;
        a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
            + a[2] * (b[0] * c[1] - b[1] * c[0])
    }

    /// 负缩放：三角形的绕向反了，要翻回来。
    pub fn mirrored(&self) -> bool {
        self.determinant() < 0.0
    }

    pub fn is_finite(&self) -> bool {
        self.axes
            .iter()
            .flatten()
            .chain(&self.shift)
            .all(|value| value.is_finite())
    }

    /// 轴还对着轴，包围盒变换以后仍然是准的。
    pub fn keeps_boxes(&self) -> bool {
        (0..3).all(|row| {
            let used = self.axes.iter().filter(|axis| axis[row].abs() > 1e-9);
            used.count() <= 1
        })
    }

    pub fn add_scaled(&mut self, other: &Self, by: f64) {
        for (axis, more) in self.axes.iter_mut().zip(&other.axes) {
            for (value, more) in axis.iter_mut().zip(more) {
                *value += more * by;
            }
        }
        for (value, more) in self.shift.iter_mut().zip(&other.shift) {
            *value += more * by;
        }
    }
}

/// 包围盒。没放进点时是反的，`size` 为空。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub low: V3,
    pub high: V3,
}

impl Bounds {
    pub const EMPTY: Self = Self {
        low: [f32::INFINITY; 3],
        high: [f32::NEG_INFINITY; 3],
    };

    pub fn put(&mut self, point: V3) {
        for (axis, value) in point.into_iter().enumerate() {
            self.low[axis] = self.low[axis].min(value);
            self.high[axis] = self.high[axis].max(value);
        }
    }

    pub fn size(&self) -> Option<V3> {
        let size = sub(self.high, self.low);
        size.iter()
            .all(|value| *value >= 0.0 && value.is_finite())
            .then_some(size)
    }
}

/// 整数键用的快速哈希。标准库那个能防有意碰撞，但几千万个顶点要多花好几倍时间；
/// 真有人造出碰撞，最多是这一份文件超时。
#[derive(Default)]
pub struct Quick(u64);

impl Hasher for Quick {
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 32)
    }

    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.write_u64(u64::from_le_bytes(word));
        }
    }

    fn write_u32(&mut self, value: u32) {
        self.write_u64(u64::from(value));
    }

    fn write_usize(&mut self, value: usize) {
        self.write_u64(value as u64);
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0.rotate_left(23) ^ value).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

pub type QuickMap<K, V> = HashMap<K, V, BuildHasherDefault<Quick>>;

/// 浮点数当哈希键：按位比，正负零算同一个。
pub fn bits<const N: usize>(values: [f32; N]) -> [u32; N] {
    values.map(|value| (value + 0.0).to_bits())
}

/// 线性亮度换成屏幕颜色，都是 0 到 1。
pub fn to_screen(value: f32) -> f32 {
    if value <= 0.003_130_8 {
        value.max(0.0) * 12.92
    } else {
        1.055 * value.min(1.0).powf(1.0 / 2.4) - 0.055
    }
}

/// 屏幕颜色换成线性亮度。
pub fn to_linear(value: f32) -> f32 {
    if value <= 0.040_45 {
        value.max(0.0) / 12.92
    } else {
        ((value.min(1.0) + 0.055) / 1.055).powf(2.4)
    }
}
