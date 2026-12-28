//! 照格式写出小的 PSD，各种色彩模式、位数和压缩方式都能凑。

use std::io::Write;

/// 一个图层：位置（上左下右）、几个通道、附加数据。
#[derive(Default)]
pub struct LayerSpec {
    pub edges: [i32; 4],
    pub channels: Vec<(i16, Vec<u8>)>,
    pub blend: Option<[u8; 4]>,
    pub opacity: Option<u8>,
    pub clipped: bool,
    pub hidden: bool,
    pub mask: Vec<u8>,
    pub extra: Vec<([u8; 4], Vec<u8>)>,
}

pub struct Psd {
    pub width: u32,
    pub height: u32,
    pub mode: u16,
    pub depth: u16,
    pub compression: u16,
    /// 合并图的通道，已经是文件里的字节，一行接一行。
    pub planes: Vec<Vec<u8>>,
    pub palette: Vec<u8>,
    pub resources: Vec<(u16, Vec<u8>)>,
    pub layers: Vec<LayerSpec>,
    /// 合并图多出来的第一个通道是透明度。
    pub transparent: bool,
}

impl Default for Psd {
    fn default() -> Self {
        Self {
            width: 8,
            height: 8,
            mode: 3,
            depth: 8,
            compression: 0,
            planes: vec![vec![0; 64]; 3],
            palette: Vec::new(),
            resources: Vec::new(),
            layers: Vec::new(),
            transparent: false,
        }
    }
}

fn sized(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend((bytes.len() as u32).to_be_bytes());
    out.extend(bytes);
}

/// 一行一行压，交回每行的长度和内容。
fn pack_rows(plane: &[u8], row: usize) -> (Vec<u16>, Vec<u8>) {
    let (mut sizes, mut packed) = (Vec::new(), Vec::new());
    for line in plane.chunks(row) {
        let before = packed.len();
        let mut at = 0;
        while at < line.len() {
            let same = line[at..].iter().take(128);
            let same = same.take_while(|value| **value == line[at]).count();
            if same > 1 {
                packed.extend([(257 - same) as u8, line[at]]);
                at += same;
            } else {
                let count = (line.len() - at).min(3);
                packed.push(count as u8 - 1);
                packed.extend(&line[at..at + count]);
                at += count;
            }
        }
        sizes.push((packed.len() - before) as u16);
    }
    (sizes, packed)
}

/// 每行换成和左边的差。
fn predicted(plane: &[u8], row: usize, depth: u16) -> Vec<u8> {
    let mut out = Vec::new();
    for line in plane.chunks(row) {
        let line = match depth {
            16 => {
                let mut last = 0_u16;
                let pairs = line.chunks(2).flat_map(|pair| {
                    let value = u16::from_be_bytes([pair[0], pair[1]]);
                    let step = value.wrapping_sub(last);
                    last = value;
                    step.to_be_bytes()
                });
                out.extend(pairs);
                continue;
            }
            // 32 位的先把四个字节位分开放。
            32 => (0..4)
                .flat_map(|part| line.iter().skip(part).step_by(4).copied())
                .collect(),
            _ => line.to_vec(),
        };
        let mut last = 0_u8;
        out.extend(line.iter().map(|value| {
            let step = value.wrapping_sub(last);
            last = *value;
            step
        }));
    }
    out
}

pub fn deflate(bytes: &[u8]) -> Vec<u8> {
    let mut writer = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    writer.write_all(bytes).expect("deflate");
    writer.finish().expect("deflate")
}

/// 压缩方式两个字节，后面是内容；几个通道连在一起压。
pub fn packed(planes: &[Vec<u8>], row: usize, compression: u16, depth: u16) -> Vec<u8> {
    let mut out = compression.to_be_bytes().to_vec();
    match compression {
        0 => out.extend(planes.concat()),
        1 => {
            let rows = planes.iter().map(|plane| pack_rows(plane, row));
            let (sizes, content): (Vec<_>, Vec<_>) = rows.unzip();
            out.extend(sizes.concat().iter().flat_map(|size| size.to_be_bytes()));
            out.extend(content.concat());
        }
        2 => out.extend(deflate(&planes.concat())),
        _ => out.extend(deflate(&predicted(&planes.concat(), row, depth))),
    }
    out
}

impl Psd {
    fn row(&self, width: usize) -> usize {
        match self.depth {
            1 => width.div_ceil(8),
            depth => width * usize::from(depth) / 8,
        }
    }

    pub fn build(&self) -> Vec<u8> {
        let mut out = b"8BPS\0\x01\0\0\0\0\0\0".to_vec();
        out.extend((self.planes.len() as u16).to_be_bytes());
        out.extend(self.height.to_be_bytes());
        out.extend(self.width.to_be_bytes());
        out.extend(self.depth.to_be_bytes());
        out.extend(self.mode.to_be_bytes());
        sized(&mut out, &self.palette);
        let mut resources = Vec::new();
        for (id, bytes) in &self.resources {
            resources.extend(b"8BIM");
            resources.extend(id.to_be_bytes());
            resources.extend([0, 0]);
            sized(&mut resources, bytes);
            if bytes.len() % 2 == 1 {
                resources.push(0);
            }
        }
        sized(&mut out, &resources);
        let mut section = Vec::new();
        if !self.layers.is_empty() || self.transparent {
            sized(&mut section, &self.layer_info());
            sized(&mut section, &[]);
        }
        sized(&mut out, &section);
        let row = self.row(self.width as usize);
        out.extend(packed(&self.planes, row, self.compression, self.depth));
        out
    }

    fn layer_info(&self) -> Vec<u8> {
        let count = self.layers.len() as i16;
        let count = if self.transparent { -count } else { count };
        let mut out = count.to_be_bytes().to_vec();
        let mut content = Vec::<u8>::new();
        for layer in &self.layers {
            for edge in layer.edges {
                out.extend(edge.to_be_bytes());
            }
            out.extend((layer.channels.len() as u16).to_be_bytes());
            for (id, bytes) in &layer.channels {
                out.extend(id.to_be_bytes());
                out.extend((bytes.len() as u32).to_be_bytes());
                content.extend(bytes);
            }
            out.extend(b"8BIM");
            out.extend(layer.blend.unwrap_or(*b"norm"));
            out.push(layer.opacity.unwrap_or(255));
            out.extend([layer.clipped.into(), u8::from(layer.hidden) * 2, 0]);
            let mut extra = Vec::new();
            sized(&mut extra, &layer.mask);
            sized(&mut extra, &[]);
            extra.extend([0; 4]);
            for (key, bytes) in &layer.extra {
                extra.extend(b"8BIM");
                extra.extend(key);
                sized(&mut extra, bytes);
            }
            sized(&mut out, &extra);
        }
        out.extend(content);
        out
    }
}

impl LayerSpec {
    /// 一块纯色的图层。
    pub fn filled(name: &str, edges: [i32; 4], color: [u8; 4]) -> Self {
        let width = (edges[3] - edges[1]) as usize;
        let pixels = width * (edges[2] - edges[0]) as usize;
        let channel = |id: i16, value: u8| (id, packed(&[vec![value; pixels]], width, 1, 8));
        Self {
            edges,
            channels: vec![
                channel(-1, color[3]),
                channel(0, color[0]),
                channel(1, color[1]),
                channel(2, color[2]),
            ],
            extra: vec![(*b"luni", unicode(name))],
            ..Self::default()
        }
    }

    /// 文件夹的头或底。
    pub fn section(name: &str, kind: u32, blend: [u8; 4]) -> Self {
        let mut divider = kind.to_be_bytes().to_vec();
        divider.extend(b"8BIM");
        divider.extend(blend);
        Self {
            extra: vec![(*b"luni", unicode(name)), (*b"lsct", divider)],
            ..Self::default()
        }
    }
}

pub fn unicode(text: &str) -> Vec<u8> {
    let units = text.encode_utf16().collect::<Vec<_>>();
    let mut out = (units.len() as u32).to_be_bytes().to_vec();
    out.extend(units.iter().flat_map(|unit| unit.to_be_bytes()));
    out
}
