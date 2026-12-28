//! OBJ 和它的 MTL。OBJ 不写单位、朝向和单双面，按习惯当 Y 朝上、双面。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use image::ImageFormat;

use crate::files::{self, Folder, MAX_BYTES, MAX_PICTURE_BYTES};
use crate::math::{to_linear, QuickMap, V2, V3};
use crate::model::{is_position, triangulate, Facts, Material, Model, Texture, Up, Vertex};
use crate::picture::{self, Alpha, Job};

/// 一个面最多这么多角。
const MAX_CORNERS: usize = 100_000;
const MAX_MTL_BYTES: u64 = 16 * 1024 * 1024;

/// MTL 里的一种材质。
#[derive(Clone, Default)]
struct Described {
    color: Option<V3>,
    opacity: Option<f32>,
    picture: Option<Texture>,
    /// 单独写了透明贴图；和颜色用同一张时看它的不透明度。
    cut: Option<String>,
}

/// 读 OBJ。`geometry` 为假时只数数，不放顶点。
pub fn read(
    path: &Path,
    geometry: bool,
    edge: Option<u32>,
    deadline: Instant,
) -> Result<Model, String> {
    let bytes = files::read(path, MAX_BYTES)?;
    let mut reader = Reader::new(Folder::of(path), geometry);
    let mut joined = Vec::new();
    for line in bytes.split(|byte| *byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        // 行末的反斜杠表示下一行接着写。
        if let Some(start) = line.strip_suffix(b"\\") {
            joined.extend_from_slice(start);
            joined.push(b' ');
        } else if joined.is_empty() {
            reader.line(line)?;
        } else {
            joined.extend_from_slice(line);
            reader.line(&joined)?;
            joined.clear();
        }
    }
    let mut model = reader.done();
    if let Some(edge) = edge {
        load_pictures(&mut model, edge, deadline);
    }
    if geometry {
        return model.0.finish();
    }
    Ok(model.0)
}

struct Reader {
    folder: Folder,
    geometry: bool,
    model: Model,
    described: HashMap<String, Described>,
    /// 用过的材质名各是第几种；没写材质的面用空名字。
    used: HashMap<String, usize>,
    /// 每种材质对应 MTL 里的哪一条。
    looks: Vec<Described>,
    textures: Vec<Texture>,
    /// 记过的贴图名字，和读过的材质库：同一个可以写很多遍。
    listed: HashSet<(String, Option<PathBuf>)>,
    libraries: HashSet<String>,
    material: Option<usize>,
    positions: Vec<V3>,
    colors: Vec<[u8; 3]>,
    uvs: Vec<V2>,
    normals: Vec<V3>,
    known: QuickMap<(u32, u32, u32, u32), u32>,
    counts: [usize; 3],
    corners: Vec<[Option<u32>; 3]>,
}

impl Reader {
    fn new(folder: Folder, geometry: bool) -> Self {
        let mut model = Model::new(Facts {
            up: Up::Y,
            ..Facts::default()
        });
        model.sides_unknown = true;
        Self {
            folder,
            geometry,
            model,
            described: HashMap::new(),
            used: HashMap::new(),
            looks: Vec::new(),
            textures: Vec::new(),
            listed: HashSet::new(),
            libraries: HashSet::new(),
            material: None,
            positions: Vec::new(),
            colors: Vec::new(),
            uvs: Vec::new(),
            normals: Vec::new(),
            known: QuickMap::default(),
            counts: [0; 3],
            corners: Vec::new(),
        }
    }

    fn line(&mut self, line: &[u8]) -> Result<(), String> {
        let line = line.trim_ascii_start();
        let end = line
            .iter()
            .position(u8::is_ascii_whitespace)
            .unwrap_or(line.len());
        let (word, rest) = line.split_at(end);
        match word {
            b"v" => {
                self.counts[0] += 1;
                if self.geometry {
                    self.model.reserve(1, 0)?;
                    let values = floats::<6>(rest);
                    let [x, y, z, r, g, b] = values.0;
                    // 写坏的坐标留着位置，后面的序号才对得上；用到它的面不画。
                    let whole = values.1 >= 3;
                    self.positions
                        .push(if whole { [x, y, z] } else { [f32::NAN; 3] });
                    if values.1 >= 6 {
                        let most = if r.max(g).max(b) > 1.0 { 1.0 } else { 255.0 };
                        self.colors.resize(self.positions.len() - 1, [255; 3]);
                        self.colors
                            .push([r, g, b].map(|value| (value * most) as u8));
                    }
                }
            }
            b"vt" => {
                self.counts[1] += 1;
                if self.geometry {
                    // OBJ 的贴图坐标从左下角算，glTF 从左上角算。
                    let [u, v] = floats::<2>(rest).0;
                    self.uvs.push([u, 1.0 - v]);
                }
            }
            b"vn" => {
                self.counts[2] += 1;
                if self.geometry {
                    self.normals.push(floats::<3>(rest).0);
                }
            }
            b"f" => self.face(rest)?,
            b"usemtl" => self.material = Some(self.look(&files::decode(rest))),
            b"mtllib" => self.library(&files::decode(rest)),
            _ => {}
        }
        Ok(())
    }

    /// 材质名是第几种，第一次见到时记下。
    fn look(&mut self, name: &str) -> usize {
        let name = name.trim();
        if let Some(at) = self.used.get(name) {
            return *at;
        }
        let described = self.described.get(name).cloned().unwrap_or_default();
        self.looks.push(described);
        self.used.insert(name.to_string(), self.looks.len() - 1);
        self.looks.len() - 1
    }

    fn face(&mut self, rest: &[u8]) -> Result<(), String> {
        self.corners.clear();
        for word in rest
            .split(u8::is_ascii_whitespace)
            .filter(|word| !word.is_empty())
        {
            if word[0] == b'#' || self.corners.len() >= MAX_CORNERS {
                break;
            }
            let mut parts = word.split(|byte| *byte == b'/');
            self.corners
                .push(self.counts.map(|count| place(parts.next()?, count)));
        }
        let count = self.corners.len();
        if count < 3 {
            return Ok(());
        }
        self.model.reserve(0, count - 2)?;
        self.model.facts.triangles += count as u64 - 2;
        let material = match self.material {
            Some(material) => material,
            None => self.look(""),
        };
        if !self.geometry {
            return Ok(());
        }
        let at = |corner: [Option<u32>; 3]| self.positions.get(corner[0]? as usize).copied();
        let points = self
            .corners
            .iter()
            .filter_map(|corner| at(*corner))
            .collect::<Vec<_>>();
        if points.len() != count || !points.iter().all(|point| is_position(*point)) {
            return Ok(());
        }
        let normal = |corner: &[Option<u32>; 3]| self.normals.get(corner[2]? as usize).copied();
        let normals = self.corners.iter().filter_map(normal).collect::<Vec<_>>();
        let smooth = normals.len() == count;
        let colored = !self.colors.is_empty();
        let part = self.model.part(material, smooth, colored);
        let placed = self.corners.iter().enumerate().map(|(at, corner)| {
            let key = corner.map(|index| index.unwrap_or(u32::MAX));
            let look = (material as u32) << 2 | u32::from(smooth) << 1 | u32::from(colored);
            let uv = corner[1].and_then(|uv| self.uvs.get(uv as usize));
            *self
                .known
                .entry((look, key[0], key[1], key[2]))
                .or_insert_with(|| {
                    part.put(Vertex {
                        position: points[at],
                        normal: smooth.then(|| normals[at]),
                        uv: uv.copied().unwrap_or_default(),
                        color: colored.then(|| {
                            self.colors
                                .get(key[0] as usize)
                                .copied()
                                .unwrap_or([255; 3])
                        }),
                    })
                })
        });
        let placed = placed.collect::<Vec<_>>();
        triangulate(&points, |triangle| {
            part.indices.extend(triangle.map(|corner| placed[corner]));
        });
        Ok(())
    }

    /// 读一个 MTL。名字里可以有空格，整行找不到时再当成几个名字。
    fn library(&mut self, names: &str) {
        let names = names.trim();
        if !self.libraries.insert(names.to_string()) {
            return;
        }
        let found = match self.folder.find(names) {
            Some(path) => vec![(names, path)],
            None => {
                let each = names.split_whitespace();
                let found = each
                    .clone()
                    .filter_map(|name| Some((name, self.folder.find(name)?)))
                    .collect::<Vec<_>>();
                self.model.facts.waiting |= found.len() < each.count();
                found
            }
        };
        if found.is_empty() {
            eprintln!("obj material library not found beside the model");
        }
        for (name, path) in found {
            let base = name.replace('\\', "/");
            let base = base
                .rsplit_once('/')
                .map_or("", |(base, _)| base)
                .to_string();
            match files::read(&path, MAX_MTL_BYTES) {
                Ok(bytes) => self.describe(&files::decode(&bytes), &base),
                Err(error) => {
                    self.model.facts.waiting = true;
                    eprintln!("obj material library not read: {error}");
                }
            }
        }
    }

    fn describe(&mut self, text: &str, base: &str) {
        let mut name = None;
        for line in text.lines() {
            let line = line.trim();
            let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            let word = word.to_ascii_lowercase();
            if word == "newmtl" {
                name = Some(rest.trim().to_string());
                self.described.entry(rest.trim().to_string()).or_default();
                continue;
            }
            let Some(name) = &name else {
                continue;
            };
            let is_map = word.starts_with("map_")
                || matches!(word.as_str(), "bump" | "norm" | "disp" | "refl" | "decal");
            let texture = is_map
                .then(|| picture_name(rest))
                .filter(|name| !name.is_empty());
            let texture = texture.map(|written| self.texture(written, base));
            let Some(described) = self.described.get_mut(name) else {
                continue;
            };
            match (word.as_str(), floats::<3>(rest.as_bytes())) {
                ("kd", (color, 3)) => described.color = Some(color),
                ("d", (value, 1..)) => described.opacity = Some(value[0]),
                ("tr", (value, 1..)) => {
                    described.opacity.get_or_insert(1.0 - value[0]);
                }
                ("map_kd", _) => described.picture = texture,
                ("map_d", _) => described.cut = texture.map(|texture| texture.name),
                _ => {}
            }
        }
    }

    /// 记下引用的一张图。先按 MTL 自己的位置找，再按模型的位置找。
    fn texture(&mut self, written: &str, base: &str) -> Texture {
        let beside = self.folder.texture(&format!("{base}/{written}"));
        let texture = if base.is_empty() || beside.path.is_none() {
            self.folder.texture(written)
        } else {
            beside
        };
        let key = (texture.name.clone(), texture.path.clone());
        if self.listed.insert(key) {
            self.textures.push(texture.clone());
        }
        texture
    }

    /// 收尾：材质换成模型的写法，要用的贴图交出去等着解。
    fn done(mut self) -> (Model, Vec<(Texture, Alpha)>) {
        let mut wanted = Vec::new();
        let mut known = HashMap::new();
        for look in &self.looks {
            // 写着全透明的多半是导出软件把意思弄反了，照不透明画。
            let opacity = look
                .opacity
                .filter(|opacity| *opacity > 0.0)
                .unwrap_or(1.0)
                .min(1.0);
            let own_cut = look.cut.is_some()
                && look.cut.as_ref() == look.picture.as_ref().map(|picture| &picture.name);
            let alpha = if own_cut || opacity < 1.0 {
                Alpha::Blended
            } else {
                Alpha::Ignored
            };
            let picture = look
                .picture
                .clone()
                .filter(|picture| picture.path.is_some());
            let picture = picture.map(|picture| {
                let key = (picture.path.clone(), alpha);
                *known.entry(key).or_insert_with(|| {
                    wanted.push((picture, alpha));
                    wanted.len() - 1
                })
            });
            let [r, g, b] = match look.color {
                Some(color) => color.map(|value| to_linear(value.clamp(0.0, 1.0))),
                None if !self.colors.is_empty() => [1.0; 3],
                None => [0, 1, 2].map(|channel| Material::PLAIN[channel]),
            };
            self.model.materials.push(Material {
                color: [r, g, b, opacity],
                picture,
                double_sided: true,
                see_through: alpha != Alpha::Ignored,
            });
        }
        let facts = &mut self.model.facts;
        facts.vertices = self.counts[0] as u64;
        facts.materials = self.used.keys().filter(|name| !name.is_empty()).count();
        facts.textures = self.textures;
        (self.model, wanted)
    }
}

/// 解贴图。解开了的不再乘漫反射色：带着贴图的 MTL 里那个颜色常常是黑的或随便写的。
fn load_pictures(
    (model, wanted): &mut (Model, Vec<(Texture, Alpha)>),
    edge: u32,
    deadline: Instant,
) {
    let jobs = wanted.iter().map(|(texture, alpha)| {
        let path = texture.path.clone().unwrap_or_default();
        Job {
            hint: ImageFormat::from_path(&path).ok(),
            bytes: Box::new(move || files::read(&path, MAX_PICTURE_BYTES).map(Cow::Owned)),
            alpha: *alpha,
        }
    });
    let jobs = jobs.collect::<Vec<_>>();
    model.keep_pictures(picture::load(&jobs, edge, deadline));
    for material in &mut model.materials {
        if material.picture.is_some() {
            material.color[..3].fill(1.0);
        }
    }
}

/// 贴图那行里的文件名：前面可以有 `-s 1 1 1` 这类选项，名字里可以有空格。
fn picture_name(rest: &str) -> &str {
    let mut rest = rest.trim();
    while rest.starts_with('-') {
        let (option, more) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        rest = more.trim_start();
        let (most, numeric) = match option {
            "-o" | "-s" | "-t" => (3, true),
            "-mm" => (2, true),
            _ => (1, false),
        };
        for _ in 0..most {
            let (value, more) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            if numeric && value.parse::<f32>().is_err() {
                break;
            }
            rest = more.trim_start();
        }
    }
    rest
}

/// 面里的一个序号换成从 0 起的位置：负数从已有的最后一个往回数，越界的没有。
fn place(word: &[u8], count: usize) -> Option<u32> {
    let index = std::str::from_utf8(word).ok()?.parse::<i64>().ok()?;
    let at = if index < 0 {
        count as i64 + index
    } else {
        index - 1
    };
    (0..count as i64).contains(&at).then_some(at as u32)
}

/// 一行里开头的几个数，第二项说读到了几个。
fn floats<const N: usize>(rest: &[u8]) -> ([f32; N], usize) {
    let mut out = [0.0; N];
    let mut count = 0;
    let words = rest
        .split(u8::is_ascii_whitespace)
        .filter(|word| !word.is_empty());
    for (slot, word) in out.iter_mut().zip(words) {
        let Some(value) = std::str::from_utf8(word)
            .ok()
            .and_then(|word| word.parse().ok())
        else {
            break;
        };
        *slot = value;
        count += 1;
    }
    (out, count)
}
