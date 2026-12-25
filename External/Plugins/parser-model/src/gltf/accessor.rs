//! 按 glTF 的 accessor 取数：交错存放、稀疏修改、整数归一化都在这里换成浮点数。

use std::borrow::Cow;

use serde_json::Value;

use super::{index, list, Document};
use crate::math::QuickMap;
use crate::model::TOO_BIG;

/// 一个 accessor 最多这么多项。
const MAX_COUNT: usize = 1 << 28;

/// 全部缓冲区。读几何时先把用到的都读进来，之后只切片。
pub struct Buffers<'a> {
    json: &'a Value,
    buffers: Vec<Cow<'a, [u8]>>,
}

impl<'a> Buffers<'a> {
    pub fn read(document: &'a Document) -> Result<Self, String> {
        let count = list(&document.json, "buffers").len();
        let mut total = 0;
        let mut buffers = Vec::new();
        for at in 0..count {
            let bytes = document.buffer(at)?;
            total += bytes.len() as u64;
            if total > crate::files::MAX_BYTES {
                return Err("文件太大".into());
            }
            buffers.push(bytes);
        }
        Ok(Self {
            json: &document.json,
            buffers,
        })
    }

    /// 一段 bufferView 的字节和它写着的步长。
    pub fn view(&self, at: usize) -> Result<(&[u8], Option<usize>), String> {
        let wrong = "数据段超出了文件";
        let view = list(self.json, "bufferViews").get(at).ok_or(wrong)?;
        let start = index(view, "byteOffset").unwrap_or(0);
        let length = index(view, "byteLength").ok_or(wrong)?;
        let buffer = index(view, "buffer").and_then(|at| self.buffers.get(at));
        let bytes = buffer
            .and_then(|buffer| buffer.get(start..start.checked_add(length)?))
            .ok_or(wrong)?;
        Ok((
            bytes,
            index(view, "byteStride").filter(|stride| *stride > 0),
        ))
    }

    /// 取一个 accessor。范围在这里查完，之后按序号取不会越界。
    pub fn accessor(&self, at: usize) -> Result<Accessor<'_>, String> {
        let accessor = list(self.json, "accessors")
            .get(at)
            .ok_or("数据的编号不对")?;
        let count = index(accessor, "count").ok_or("数据没写有几项")?;
        if count > MAX_COUNT {
            return Err(TOO_BIG.into());
        }
        let kind = Kind::of(accessor["componentType"].as_u64())?;
        let width = match accessor["type"].as_str() {
            Some("SCALAR") => 1,
            Some("VEC2") => 2,
            Some("VEC3") => 3,
            Some("VEC4" | "MAT2") => 4,
            Some("MAT3") => 9,
            Some("MAT4") => 16,
            _ => return Err("数据的类型不认得".into()),
        };
        let size = kind.size() * width;
        let start = index(accessor, "byteOffset").unwrap_or(0);
        let mut data = None;
        if let Some(view) = index(accessor, "bufferView") {
            let (bytes, stride) = self.view(view)?;
            let stride = stride.unwrap_or(size);
            data = Some((within(bytes, start, stride, size, count)?, stride));
        }
        Ok(Accessor {
            data,
            changed: self.sparse(&accessor["sparse"], count, size)?,
            count,
            width,
            kind,
            normalized: accessor["normalized"].as_bool() == Some(true),
        })
    }

    /// 稀疏的那部分：哪几项换成了什么。
    fn sparse(
        &self,
        sparse: &Value,
        count: usize,
        size: usize,
    ) -> Result<QuickMap<u32, &[u8]>, String> {
        let mut changed = QuickMap::default();
        let Some(items) = index(sparse, "count").filter(|items| *items > 0) else {
            return Ok(changed);
        };
        if items > count {
            return Err("稀疏数据的项数不对".into());
        }
        let (indices, values) = (&sparse["indices"], &sparse["values"]);
        let kind = Kind::of(indices["componentType"].as_u64())?;
        let part = |value: &Value, size: usize| {
            let view = index(value, "bufferView").ok_or("稀疏数据不完整")?;
            let start = index(value, "byteOffset").unwrap_or(0);
            within(self.view(view)?.0, start, size, size, items)
        };
        let (places, values) = (part(indices, kind.size())?, part(values, size)?);
        for (place, value) in places
            .chunks_exact(kind.size())
            .zip(values.chunks_exact(size))
        {
            changed.insert(kind.whole(place), value);
        }
        Ok(changed)
    }
}

/// 从一段字节里切出 `count` 项，最后一项不用带满步长。
fn within(
    bytes: &[u8],
    start: usize,
    stride: usize,
    size: usize,
    count: usize,
) -> Result<&[u8], String> {
    let length = match count {
        0 => Some(0),
        _ => (count - 1)
            .checked_mul(stride)
            .and_then(|length| length.checked_add(size)),
    };
    let end = length.and_then(|length| start.checked_add(length));
    let found = end.and_then(|end| bytes.get(start..end));
    found.ok_or_else(|| "数据超出了文件".to_string())
}

/// 存的是哪种数。
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    I8,
    U8,
    I16,
    U16,
    U32,
    F32,
}

impl Kind {
    fn of(code: Option<u64>) -> Result<Self, String> {
        Ok(match code {
            Some(5120) => Self::I8,
            Some(5121) => Self::U8,
            Some(5122) => Self::I16,
            Some(5123) => Self::U16,
            Some(5125) => Self::U32,
            Some(5126) => Self::F32,
            _ => return Err("数据的格式不认得".into()),
        })
    }

    fn size(self) -> usize {
        match self {
            Self::I8 | Self::U8 => 1,
            Self::I16 | Self::U16 => 2,
            Self::U32 | Self::F32 => 4,
        }
    }

    fn whole(self, bytes: &[u8]) -> u32 {
        match (self, bytes) {
            (Self::U8 | Self::I8, [a, ..]) => u32::from(*a),
            (Self::U16 | Self::I16, [a, b, ..]) => u32::from(u16::from_le_bytes([*a, *b])),
            (_, [a, b, c, d, ..]) => u32::from_le_bytes([*a, *b, *c, *d]),
            _ => 0,
        }
    }

    /// 换成浮点数。归一化的整数换到 0 到 1 或 -1 到 1。
    fn number(self, bytes: &[u8], normalized: bool) -> f32 {
        let (value, most) = match (self, bytes) {
            (Self::F32, [a, b, c, d, ..]) => return f32::from_le_bytes([*a, *b, *c, *d]),
            (Self::I8, [a, ..]) => (f32::from(*a as i8), 127.0),
            (Self::U8, [a, ..]) => (f32::from(*a), 255.0),
            (Self::I16, [a, b, ..]) => (f32::from(i16::from_le_bytes([*a, *b])), 32_767.0),
            (Self::U16, [a, b, ..]) => (f32::from(u16::from_le_bytes([*a, *b])), 65_535.0),
            _ => (self.whole(bytes) as f32, u32::MAX as f32),
        };
        if normalized {
            (value / most).max(-1.0)
        } else {
            value
        }
    }
}

/// 查过范围的一组数。没写 bufferView 的全是零，只有稀疏的那几项有值。
pub struct Accessor<'a> {
    data: Option<(&'a [u8], usize)>,
    changed: QuickMap<u32, &'a [u8]>,
    pub count: usize,
    width: usize,
    kind: Kind,
    normalized: bool,
}

impl Accessor<'_> {
    pub fn empty() -> Self {
        Self {
            data: None,
            changed: QuickMap::default(),
            count: 0,
            width: 3,
            kind: Kind::F32,
            normalized: false,
        }
    }

    /// 第几项的字节，全是零的那种没有。序号越界的调用方先挡住。
    fn item(&self, at: usize) -> Option<&[u8]> {
        if let Some(changed) = self.changed.get(&(at as u32)) {
            return Some(changed);
        }
        let (bytes, stride) = self.data?;
        bytes.get(at * stride..)
    }

    /// 第几项的前 N 个数，不够的补零。越界的没有。
    pub fn numbers<const N: usize>(&self, at: usize) -> Option<[f32; N]> {
        if at >= self.count {
            return None;
        }
        let mut out = [0.0; N];
        if let Some(bytes) = self.item(at) {
            let size = self.kind.size();
            for (slot, bytes) in out
                .iter_mut()
                .zip(bytes.chunks_exact(size))
                .take(self.width)
            {
                *slot = self.kind.number(bytes, self.normalized);
            }
        }
        Some(out)
    }

    /// 第几项的前 N 个整数，骨骼的编号和顶点序号用。
    pub fn wholes<const N: usize>(&self, at: usize) -> Option<[u32; N]> {
        if at >= self.count {
            return None;
        }
        let mut out = [0; N];
        if let Some(bytes) = self.item(at) {
            let size = self.kind.size();
            for (slot, bytes) in out
                .iter_mut()
                .zip(bytes.chunks_exact(size))
                .take(self.width)
            {
                *slot = self.kind.whole(bytes);
            }
        }
        Some(out)
    }
}
