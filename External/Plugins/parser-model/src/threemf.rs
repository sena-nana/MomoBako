//! 3MF：一个 ZIP，里面用 XML 写着物体、怎么拼、摆在哪里。
//!
//! 边解压边读，不把 XML 整个放进内存；解压的总量按真正解出来的字节算，不信文件里写的大小。
//! 物体可以套着别的物体，也可以放在另一个文件里（切片软件的工程常这样存）。

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufReader, Read};
use std::path::Path;

use momobako_mutsuki_plugin_sdk::disk::{self, DiskFile};
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;

use crate::math::{to_linear, Affine, V3};
use crate::model::{
    Collector, Facts, Material, Model, Up, Vertex, MAX_TRIANGLES, MAX_VERTICES, TOO_BIG, TOO_MANY,
};

/// 一个压缩包里总共最多解出这么多。
const MAX_UNPACKED: u64 = 1024 * 1024 * 1024;
const MAX_FILES: usize = 4096;
/// 物体最多套这么深、总共摆这么多次。
const MAX_DEPTH: usize = 32;
const MAX_PLACED: usize = 100_000;
/// 物体、颜色组和贴图总共这么多，颜色总共这么多。
const MAX_THINGS: usize = 1_000_000;
const MAX_COLORS: usize = MAX_TRIANGLES;
const MAX_WORDS: usize = 200;
const NO_GROUP: u32 = u32::MAX;

/// 几个文件合起来读到了多少，读的时候就查，超过了不接着往内存里放。
#[derive(Default)]
pub(crate) struct Tally {
    vertices: usize,
    triangles: usize,
    placed: usize,
    colors: usize,
    things: usize,
}

/// 多一个，超过 `most` 就说 `why`。
fn more(count: &mut usize, most: usize, why: &str) -> Result<(), String> {
    *count += 1;
    if *count > most {
        return Err(why.into());
    }
    Ok(())
}

/// 引用的一个物体：在哪个文件、编号、怎么摆。
#[derive(Clone)]
struct Placed {
    file: Option<String>,
    object: u32,
    at: Affine,
}

struct Triangle {
    corners: [u32; 3],
    group: u32,
    picks: [u32; 3],
}

#[derive(Default)]
struct Object {
    vertices: Vec<V3>,
    triangles: Vec<Triangle>,
    parts: Vec<Placed>,
    /// 支撑这类不属于模型本身。
    hidden: bool,
}

/// 一组颜色：基础材质是一种一种的，颜色组每个角各取一种。
struct Group {
    corners: bool,
    colors: Vec<[u8; 4]>,
}

/// 一个 `.model` 文件。
#[derive(Default)]
pub(crate) struct Sheet {
    objects: HashMap<u32, Object>,
    order: Vec<u32>,
    groups: HashMap<u32, Group>,
    build: Vec<Placed>,
    metres: Option<(f64, &'static str)>,
    title: String,
    license: String,
    textures: usize,
}

/// 压缩包，和还能再解多少字节。
pub(crate) struct Package {
    zip: zip::ZipArchive<BufReader<DiskFile>>,
    pub(crate) left: u64,
}

impl Package {
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let file = disk::open(path).map_err(|error| format!("读不出文件（{error}）"))?;
        let zip = zip::ZipArchive::new(BufReader::new(file));
        Ok(Self {
            zip: zip.map_err(|error| format!("不是能认的 3MF（{error}）"))?,
            left: MAX_UNPACKED,
        })
    }

    /// 包里的一个文件一边解一边交给 `each`。
    fn events(
        &mut self,
        name: &str,
        mut each: impl FnMut(&Event) -> Result<(), String>,
    ) -> Result<(), String> {
        let name = name.trim_start_matches('/');
        let entry = self.zip.by_name(name);
        let entry = entry.map_err(|error| format!("缺少 {name}（{error}）"))?;
        let mut left = entry.take(self.left);
        let mut reader = Reader::from_reader(BufReader::new(&mut left));
        reader.config_mut().check_end_names = false;
        let mut buffer = Vec::new();
        loop {
            let event = reader.read_event_into(&mut buffer);
            let event = event.map_err(|error| match error {
                quick_xml::Error::Io(error) => format!("解不开 {name}（{error}）"),
                error => format!("里面的 XML 有错（{error}）"),
            });
            match event? {
                Event::Eof => break,
                event => each(&event)?,
            }
            buffer.clear();
        }
        drop(reader);
        self.left = left.limit();
        if self.left == 0 {
            return Err("解开以后太大".into());
        }
        Ok(())
    }

    /// 主模型在哪个文件里，由包里的关系说；没写的在老地方。
    fn main(&mut self) -> String {
        let mut found = None;
        let read = self.events("_rels/.rels", |event| {
            if let Event::Start(tag) | Event::Empty(tag) = event {
                if value(tag, b"Type").is_some_and(|kind| kind.ends_with("/3dmodel")) {
                    found = found.take().or(value(tag, b"Target"));
                }
            }
            Ok(())
        });
        if let Err(error) = read {
            eprintln!("3mf relationships not read: {error}");
        }
        found.unwrap_or_else(|| "3D/3dmodel.model".into())
    }

    pub(crate) fn sheet(&mut self, name: &str, tally: &mut Tally) -> Result<Sheet, String> {
        let mut sheet = Sheet::default();
        let mut current: Option<(u32, Object)> = None;
        // 物体自己的默认颜色，没单独写颜色的三角形用它。
        let mut paint = (NO_GROUP, 0);
        let mut group = NO_GROUP;
        let mut words: Option<(Words, String)> = None;
        self.events(name, |event| {
            let tag = match event {
                Event::Start(tag) | Event::Empty(tag) => tag,
                Event::Text(text) => {
                    if let Some((_, words)) = &mut words {
                        words.push_str(&String::from_utf8_lossy(text));
                    }
                    return Ok(());
                }
                // `&amp;` 这类单独来一次。
                Event::GeneralRef(name) => {
                    if let Some((_, words)) = &mut words {
                        let written = format!("&{};", String::from_utf8_lossy(name));
                        words.push_str(&quick_xml::escape::unescape(&written).unwrap_or_default());
                    }
                    return Ok(());
                }
                Event::End(tag) => {
                    if let Some((words, text)) = words.take() {
                        let text = text.trim().chars().take(MAX_WORDS).collect();
                        match words {
                            Words::Title => sheet.title = text,
                            Words::License => sheet.license = text,
                        }
                    }
                    if tag.local_name().as_ref() == b"object" {
                        if let Some((id, object)) = current.take() {
                            sheet.order.push(id);
                            sheet.objects.insert(id, object);
                        }
                    }
                    return Ok(());
                }
                _ => return Ok(()),
            };
            words = None;
            match tag.local_name().as_ref() {
                b"vertex" => {
                    if let Some((_, object)) = &mut current {
                        more(&mut tally.vertices, MAX_VERTICES, TOO_BIG)?;
                        let mut position = [f32::NAN; 3];
                        each_value(tag, |key, value| {
                            let axis = match key {
                                b"x" => 0,
                                b"y" => 1,
                                b"z" => 2,
                                _ => return,
                            };
                            position[axis] = value.parse().unwrap_or(f32::NAN);
                        });
                        object.vertices.push(position);
                    }
                }
                b"triangle" => {
                    if let Some((_, object)) = &mut current {
                        more(&mut tally.triangles, MAX_TRIANGLES, TOO_BIG)?;
                        object.triangles.push(triangle(tag, paint));
                    }
                }
                b"object" => {
                    more(&mut tally.things, MAX_THINGS, TOO_MANY)?;
                    let number = |key| value(tag, key).and_then(|value| value.parse().ok());
                    paint = (
                        number(b"pid").unwrap_or(NO_GROUP),
                        number(b"pindex").unwrap_or(0),
                    );
                    let kind = value(tag, b"type").unwrap_or_default();
                    let object = Object {
                        hidden: kind == "support" || kind == "solidsupport",
                        ..Object::default()
                    };
                    current = number(b"id").map(|id| (id, object));
                }
                b"component" => {
                    if let (Some((_, object)), Some(placed)) = (&mut current, placed(tag)) {
                        more(&mut tally.placed, MAX_PLACED, TOO_MANY)?;
                        object.parts.push(placed);
                    }
                }
                b"item" => {
                    more(&mut tally.placed, MAX_PLACED, TOO_MANY)?;
                    sheet.build.extend(placed(tag));
                }
                b"basematerials" | b"colorgroup" => {
                    more(&mut tally.things, MAX_THINGS, TOO_MANY)?;
                    group = value(tag, b"id")
                        .and_then(|id| id.parse().ok())
                        .unwrap_or(NO_GROUP);
                    let corners = tag.local_name().as_ref() == b"colorgroup";
                    let colors = Vec::new();
                    sheet.groups.insert(group, Group { corners, colors });
                }
                name @ (b"base" | b"color") => {
                    let key: &[u8] = if name == b"base" {
                        b"displaycolor"
                    } else {
                        b"color"
                    };
                    let color = value(tag, key).and_then(|text| color(&text));
                    if let Some(group) = sheet.groups.get_mut(&group) {
                        more(&mut tally.colors, MAX_COLORS, TOO_BIG)?;
                        group.colors.push(color.unwrap_or([255; 4]));
                    }
                }
                b"texture2d" => sheet.textures += 1,
                b"model" => {
                    sheet.metres = Some(match value(tag, b"unit").as_deref() {
                        Some("micron") => (1e-6, "微米"),
                        Some("centimeter") => (0.01, "厘米"),
                        Some("inch") => (0.0254, "英寸"),
                        Some("foot") => (0.3048, "英尺"),
                        Some("meter") => (1.0, "米"),
                        // 规范里没写就是毫米。
                        _ => (0.001, "毫米"),
                    });
                }
                b"metadata" => {
                    let kind = match value(tag, b"name").as_deref() {
                        Some("Title") => Some(Words::Title),
                        Some("LicenseTerms" | "License") => Some(Words::License),
                        _ => None,
                    };
                    words = kind.map(|kind| (kind, String::new()));
                }
                _ => {}
            }
            Ok(())
        })?;
        Ok(sheet)
    }
}

enum Words {
    Title,
    License,
}

pub fn read(path: &Path) -> Result<Model, String> {
    let mut package = Package::open(path)?;
    let main = clean(&package.main());
    let mut sheets = HashMap::new();
    let mut waiting = VecDeque::from([main.clone()]);
    let mut asked = HashSet::from([main.clone()]);
    let mut tally = Tally::default();
    while let Some(name) = waiting.pop_front() {
        let sheet = match package.sheet(&name, &mut tally) {
            Ok(sheet) => sheet,
            // 少一个零件还能画其余的；主文件和太大不行。
            Err(error)
                if name != main && package.left > 0 && error != TOO_BIG && error != TOO_MANY =>
            {
                eprintln!("3mf part {name} not read: {error}");
                continue;
            }
            Err(error) => return Err(error),
        };
        let parts = sheet.objects.values().flat_map(|object| &object.parts);
        for file in parts
            .chain(&sheet.build)
            .filter_map(|placed| placed.file.as_ref())
        {
            if asked.len() < MAX_FILES && asked.insert(file.clone()) {
                waiting.push_back(file.clone());
            }
        }
        sheets.insert(name, sheet);
    }
    drop(package);
    let first = sheets.get(&main).ok_or("里面没有模型")?;
    let (metres, unit) = first.metres.unwrap_or((0.001, "毫米"));
    let plain = sheets.values().flat_map(|sheet| sheet.groups.values());
    let materials = plain
        .filter(|group| !group.corners)
        .map(|group| group.colors.len())
        .sum();
    let mut model = Model::new(Facts {
        title: first.title.clone(),
        license: first.license.clone(),
        materials,
        embedded_textures: sheets.values().map(|sheet| sheet.textures).sum(),
        up: Up::Z,
        metres: Some(metres),
        unit,
        ..Facts::default()
    });
    place(&sheets, &main, first, &mut model)?;
    model.finish()
}

/// 从要打印的那几件开始，一层层展开放进模型。没写要打印哪几件的，把没被别人用到的都放进去。
fn place(
    sheets: &HashMap<String, Sheet>,
    main: &str,
    first: &Sheet,
    model: &mut Model,
) -> Result<(), String> {
    let mut stack = Vec::new();
    if first.build.is_empty() {
        let parts = first.objects.values().flat_map(|object| &object.parts);
        let used = parts.map(|part| part.object).collect::<HashSet<_>>();
        for object in first.order.iter().rev().filter(|id| !used.contains(id)) {
            stack.push((main, *object, Affine::IDENTITY, 0));
        }
    }
    for item in first.build.iter().rev() {
        stack.push((
            item.file.as_deref().unwrap_or(main),
            item.object,
            item.at,
            0,
        ));
    }
    let mut painter = Painter::default();
    let mut placed = stack.len();
    while let Some((file, id, at, depth)) = stack.pop() {
        let Some(sheet) = sheets.get(file) else {
            continue;
        };
        let Some(object) = sheet.objects.get(&id).filter(|object| !object.hidden) else {
            continue;
        };
        if depth >= MAX_DEPTH {
            return Err("零件套得太深，或者绕成了圈".into());
        }
        // 放进栈以前就算上，套几层、每层都很多时栈不会先撑爆。
        placed += object.parts.len();
        if placed > MAX_PLACED {
            return Err(TOO_MANY.into());
        }
        for part in object.parts.iter().rev() {
            let file = part.file.as_deref().unwrap_or(file);
            stack.push((file, part.object, at.after(&part.at), depth + 1));
        }
        model.reserve(object.vertices.len(), object.triangles.len())?;
        model.facts.vertices += object.vertices.len() as u64;
        model.facts.triangles += object.triangles.len() as u64;
        painter.put(model, (file, sheet), object, &at);
    }
    Ok(())
}

/// 按颜色把三角形分到材质里，同一种颜色只有一种材质。
#[derive(Default)]
struct Painter {
    /// 没写颜色的记成空的。
    materials: HashMap<Option<[u8; 4]>, usize>,
}

impl Painter {
    fn material(&mut self, model: &mut Model, color: Option<[u8; 4]>) -> usize {
        *self.materials.entry(color).or_insert_with(|| {
            let color = color.map_or(Material::PLAIN, |color| {
                let [r, g, b, a] = color.map(|value| f32::from(value) / 255.0);
                [to_linear(r), to_linear(g), to_linear(b), a]
            });
            model.materials.push(Material {
                color,
                see_through: color[3] < 1.0,
                ..Material::default()
            });
            model.materials.len() - 1
        })
    }

    fn put(&mut self, model: &mut Model, sheet: (&str, &Sheet), object: &Object, at: &Affine) {
        let flipped = at.mirrored();
        let point = |index: u32| Some(at.point(*object.vertices.get(index as usize)?));
        // 一种材质一个收集器：同一个顶点在不同材质里要各放一份。
        let mut collectors = HashMap::new();
        for triangle in &object.triangles {
            let group = sheet.1.groups.get(&triangle.group);
            let color = |pick: u32| group?.colors.get(pick as usize).copied();
            let by_corner = group.is_some_and(|group| group.corners);
            if by_corner {
                let material = self.material(model, Some([255; 4]));
                let part = model.part(material, false, true);
                // 每个角的颜色都可能不同，不共用顶点；位置相同的收尾时会并起来。
                let mut corner = 0;
                Collector::new().triangle(part, triangle.corners, flipped, |index| {
                    let [r, g, b, _] = color(triangle.picks[corner]).unwrap_or([255; 4]);
                    corner += 1;
                    Some(Vertex {
                        position: point(index)?,
                        color: Some([r, g, b]),
                        ..Vertex::default()
                    })
                });
                continue;
            }
            let material = self.material(model, color(triangle.picks[0]));
            let part = model.part(material, false, false);
            let collector = collectors.entry(material).or_insert_with(Collector::new);
            collector.triangle(part, triangle.corners, flipped, |index| {
                Some(Vertex {
                    position: point(index)?,
                    ..Vertex::default()
                })
            });
        }
    }
}

fn triangle(tag: &BytesStart, paint: (u32, u32)) -> Triangle {
    let mut corners = [u32::MAX; 3];
    let (mut group, mut picks) = (None, [None; 3]);
    each_value(tag, |key, value| {
        let value = value.parse().ok();
        match key {
            b"v1" => corners[0] = value.unwrap_or(u32::MAX),
            b"v2" => corners[1] = value.unwrap_or(u32::MAX),
            b"v3" => corners[2] = value.unwrap_or(u32::MAX),
            b"pid" => group = value,
            b"p1" => picks[0] = value,
            b"p2" => picks[1] = value,
            b"p3" => picks[2] = value,
            _ => {}
        }
    });
    let first = picks[0].unwrap_or(paint.1);
    Triangle {
        corners,
        group: group.unwrap_or(paint.0),
        picks: picks.map(|pick| pick.unwrap_or(first)),
    }
}

fn placed(tag: &BytesStart) -> Option<Placed> {
    let object = value(tag, b"objectid")?.parse().ok()?;
    let at = value(tag, b"transform").and_then(|text| {
        let numbers = text.split_whitespace().map(|word| word.parse::<f64>().ok());
        let m: [f64; 12] = numbers.collect::<Option<Vec<_>>>()?.try_into().ok()?;
        let at = Affine {
            axes: [[m[0], m[1], m[2]], [m[3], m[4], m[5]], [m[6], m[7], m[8]]],
            shift: [m[9], m[10], m[11]],
        };
        at.is_finite().then_some(at)
    });
    Some(Placed {
        file: value(tag, b"path").map(|path| clean(&path)),
        object,
        at: at.unwrap_or(Affine::IDENTITY),
    })
}

/// 包里的路径都从根算起，开头有没有斜杠是一回事。
fn clean(path: &str) -> String {
    path.trim_start_matches('/').to_string()
}

/// `#RRGGBB` 或 `#RRGGBBAA`。
fn color(text: &str) -> Option<[u8; 4]> {
    let digits = text.trim().strip_prefix('#')?;
    let value = u32::from_str_radix(digits, 16).ok()?;
    match digits.len() {
        6 => Some((value << 8 | 0xFF).to_be_bytes()),
        8 => Some(value.to_be_bytes()),
        _ => None,
    }
}

/// 逐个看属性，不带命名空间的前缀。不查重名，查重在属性很多时慢成平方。
fn each_value(tag: &BytesStart, mut each: impl FnMut(&[u8], &str)) {
    for attribute in tag.attributes().with_checks(false).flatten() {
        if let Ok(value) = std::str::from_utf8(&attribute.value) {
            each(attribute.key.local_name().as_ref(), value);
        }
    }
}

fn value(tag: &BytesStart, key: &[u8]) -> Option<String> {
    let mut found = None;
    each_value(tag, |name, value| {
        if name == key {
            let value = quick_xml::escape::unescape(value).unwrap_or_default();
            found = Some(value.into_owned());
        }
    });
    found
}
